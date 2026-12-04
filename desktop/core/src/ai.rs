//! Provider-neutral desktop AI requests for DeepSeek, OpenAI-compatible APIs and Ollama.

use anyhow::{anyhow, bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const MAX_INPUT_CHARS: usize = 20_000;
const MAX_OUTPUT_CHARS: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiRequest {
    pub provider: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    pub action: String,
    pub input: String,
    #[serde(default)]
    pub instruction: String,
    #[serde(default)]
    pub language: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AiResult {
    pub text: String,
    pub provider: String,
    pub model: String,
}

pub fn complete(request: &AiRequest) -> Result<AiResult> {
    let provider = request.provider.trim().to_ascii_lowercase();
    let endpoint = endpoint(&provider, &request.base_url)?;
    let model = model(&provider, &request.model)?;
    let (system, prompt) = build_prompt(
        &request.action,
        &request.input,
        &request.instruction,
        &request.language,
    )?;
    let body = json!({
        "model": model,
        "messages": [
            {"role": "system", "content": system},
            {"role": "user", "content": prompt}
        ],
        "temperature": 0.2,
        "max_tokens": 1600,
        "stream": false
    });
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(8))
        .timeout(std::time::Duration::from_secs(90))
        .try_proxy_from_env(!endpoint.contains("://127.0.0.1") && !endpoint.contains("://localhost"))
        .build();
    let mut call = agent
        .post(&endpoint)
        .set("Content-Type", "application/json")
        .set("User-Agent", "YSync desktop AI");
    if !request.api_key.trim().is_empty() {
        call = call.set("Authorization", &format!("Bearer {}", request.api_key.trim()));
    }
    let response = call.send_json(body).map_err(map_error).context("AI 请求失败")?;
    let value: Value = response.into_json().context("AI 返回了非 JSON 数据")?;
    let text = value["choices"]
        .as_array()
        .and_then(|choices| choices.first())
        .and_then(|choice| choice["message"]["content"].as_str())
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .ok_or_else(|| anyhow!("AI 没有返回文本结果"))?;
    let text = text.chars().take(MAX_OUTPUT_CHARS).collect::<String>();
    Ok(AiResult { text, provider, model })
}

pub fn build_prompt(
    action: &str,
    input: &str,
    instruction: &str,
    language: &str,
) -> Result<(String, String)> {
    let input = input.trim();
    if input.is_empty() {
        bail!("没有可交给 AI 的文本");
    }
    if input.chars().count() > MAX_INPUT_CHARS {
        bail!("文本超过 {MAX_INPUT_CHARS} 个字符，请缩短后再试");
    }
    let (system, prompt) = match action.trim().to_ascii_lowercase().as_str() {
        "summary" => (
            "你是剪贴板内容整理助手。只输出简洁、准确的中文摘要，不解释过程，不使用 Markdown 标题。",
            format!("请总结下面的内容：\n\n{input}"),
        ),
        "translate" => {
            let target = if language.trim().is_empty() { "中文" } else { language.trim() };
            (
                "你是专业翻译。只输出译文，保留原文结构、代码、链接和专有名词，不添加解释。",
                format!("请翻译成{target}：\n\n{input}"),
            )
        }
        "rewrite" => {
            let instruction = if instruction.trim().is_empty() {
                "表达更清晰、简洁，保持原意"
            } else {
                instruction.trim()
            };
            (
                "你是文字编辑。只输出改写后的内容，不添加前言或解释。",
                format!("要求：{instruction}\n\n原文：\n{input}"),
            )
        }
        "ask" => {
            let question = if instruction.trim().is_empty() {
                "请解释这段内容"
            } else {
                instruction.trim()
            };
            (
                "你是严谨的阅读助手。优先依据用户提供的文本回答；文本不足时明确说明。",
                format!("问题：{question}\n\n文本：\n{input}"),
            )
        }
        other => bail!("不支持的 AI 操作：{other}"),
    };
    Ok((system.to_string(), prompt))
}

fn endpoint(provider: &str, configured: &str) -> Result<String> {
    let base = match provider {
        "deepseek" => {
            if configured.trim().is_empty() {
                "https://api.deepseek.com/v1".to_string()
            } else {
                configured.trim().trim_end_matches('/').to_string()
            }
        }
        "openai" => {
            let value = configured.trim().trim_end_matches('/');
            if value.is_empty() {
                bail!("OpenAI 兼容接口需要填写 Base URL");
            }
            value.to_string()
        }
        "ollama" => {
            if configured.trim().is_empty() {
                "http://127.0.0.1:11434/v1".to_string()
            } else {
                configured.trim().trim_end_matches('/').to_string()
            }
        }
        _ => bail!("不支持的 AI 供应商：{provider}"),
    };
    let base = if base.ends_with("/chat/completions") {
        base
    } else {
        format!("{base}/chat/completions")
    };
    Ok(base)
}

fn model(provider: &str, configured: &str) -> Result<String> {
    if !configured.trim().is_empty() {
        return Ok(configured.trim().to_string());
    }
    match provider {
        "deepseek" => Ok("deepseek-chat".into()),
        "ollama" => Ok("qwen2.5:7b".into()),
        "openai" => bail!("OpenAI 兼容接口需要填写模型名"),
        _ => bail!("不支持的 AI 供应商：{provider}"),
    }
}

fn map_error(error: ureq::Error) -> anyhow::Error {
    match error {
        ureq::Error::Status(code, response) => {
            let body = response.into_string().unwrap_or_default();
            let detail = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|value| {
                    value["error"]["message"]
                        .as_str()
                        .or_else(|| value["message"].as_str())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| body.chars().take(240).collect());
            anyhow!("HTTP {code}：{detail}")
        }
        ureq::Error::Transport(error) => anyhow!("网络错误：{}", error.kind()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_actions_are_bounded_and_explicit() {
        let (_, summary) = build_prompt("summary", " abc ", "", "").unwrap();
        assert!(summary.contains("abc"));
        let (_, translated) = build_prompt("translate", "hello", "", "英文").unwrap();
        assert!(translated.contains("英文"));
        let (_, asked) = build_prompt("ask", "context", "这是什么？", "").unwrap();
        assert!(asked.contains("问题：这是什么？"));
        assert!(build_prompt("summary", "", "", "").is_err());
        assert!(build_prompt("unknown", "text", "", "").is_err());
    }

    #[test]
    fn provider_endpoints_and_models_are_normalized() {
        assert_eq!(
            endpoint("deepseek", "").unwrap(),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            endpoint("ollama", "http://localhost:11434/v1/").unwrap(),
            "http://localhost:11434/v1/chat/completions"
        );
        assert_eq!(
            endpoint("openai", "https://example.test/v1/chat/completions").unwrap(),
            "https://example.test/v1/chat/completions"
        );
        assert!(endpoint("openai", "").is_err());
        assert_eq!(model("deepseek", "").unwrap(), "deepseek-chat");
        assert_eq!(model("ollama", "").unwrap(), "qwen2.5:7b");
        assert!(model("openai", "").is_err());
    }

    #[test]
    fn openai_compatible_http_response_is_parsed() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 8192];
            let _ = stream.read(&mut request).unwrap();
            let body = r#"{"choices":[{"message":{"content":"mock result"}}]}"#;
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(response.as_bytes()).unwrap();
        });
        let result = complete(&AiRequest {
            provider: "openai".into(),
            base_url: format!("http://{addr}/v1"),
            model: "test-model".into(),
            api_key: "test-key".into(),
            action: "summary".into(),
            input: "hello".into(),
            instruction: String::new(),
            language: String::new(),
        })
        .unwrap();
        server.join().unwrap();
        assert_eq!(result.text, "mock result");
        assert_eq!(result.model, "test-model");
    }
}
