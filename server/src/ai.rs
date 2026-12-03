use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::config::Config;
use crate::store::{now_ms, Store};

const DEEPSEEK_URL: &str = "https://api.deepseek.com/v1/chat/completions";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    pub category: String,
    pub summary: String,
    pub code: Option<String>,
}

/// Runs the server-side summariser: ai_cache -> DeepSeek -> local fallback.
/// Never logs the notification text itself.
pub async fn summarize(
    cfg: &Config,
    store: &Store,
    ai_enabled: bool,
    app: &str,
    title: &str,
    text: &str,
) -> Summary {
    let hash = crate::auth::sha256_hex(text.as_bytes());
    if let Ok(Some(cached)) = store.ai_cache_get(&hash) {
        if let Ok(summary) = serde_json::from_str::<Summary>(&cached) {
            return summary;
        }
    }

    let mut summary = None;
    if ai_enabled {
        let key = store
            .setting("deepseek_key")
            .ok()
            .flatten()
            .filter(|k| !k.trim().is_empty())
            .or_else(|| cfg.deepseek_key.clone());
        if let Some(key) = key {
            let prompt = cfg.prompt().unwrap_or_default();
            let input = format!("应用：{app}\n标题：{title}\n正文：{text}");
            let result = tokio::task::spawn_blocking(move || call_deepseek(&key, &prompt, &input))
                .await
                .ok()
                .flatten();
            summary = result;
        }
    }

    let from_ai = summary.is_some();
    let summary = summary.unwrap_or_else(|| fallback(app, title, text));
    let summary = normalize(summary);
    // Only cache real model output: a fallback computed without a key must not
    // shadow the AI answer for the next 7 days.
    if from_ai {
        if let Ok(raw) = serde_json::to_string(&summary) {
            let _ = store.ai_cache_put(&hash, &raw, now_ms());
        }
    }
    summary
}

fn call_deepseek(key: &str, prompt: &str, input: &str) -> Option<Summary> {
    for attempt in 0..2 {
        match request_once(key, prompt, input) {
            Some(summary) => return Some(summary),
            None => {
                if attempt == 0 {
                    std::thread::sleep(Duration::from_millis(400));
                }
            }
        }
    }
    None
}

fn request_once(key: &str, prompt: &str, input: &str) -> Option<Summary> {
    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(8))
        .build();
    let body = json!({
        "model": "deepseek-chat",
        "temperature": 0.1,
        "max_tokens": 200,
        "messages": [
            {"role": "system", "content": prompt},
            {"role": "user", "content": input}
        ]
    });
    let resp = agent
        .post(DEEPSEEK_URL)
        .set("Authorization", &format!("Bearer {key}"))
        .set("Content-Type", "application/json")
        .send_json(body)
        .ok()?;
    let value: Value = resp.into_json().ok()?;
    let content = value["choices"][0]["message"]["content"].as_str()?;
    parse_json_object(content)
}

fn parse_json_object(content: &str) -> Option<Summary> {
    let trimmed = content.trim();
    let start = trimmed.find('{')?;
    let end = trimmed.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Summary>(&trimmed[start..=end]).ok()
}

fn normalize(mut summary: Summary) -> Summary {
    const CATEGORIES: [&str; 8] = [
        "verification",
        "promotion",
        "ad",
        "notification",
        "social",
        "update",
        "spam",
        "other",
    ];
    if !CATEGORIES.contains(&summary.category.as_str()) {
        summary.category = "other".into();
    }
    summary.summary = summary.summary.trim().chars().take(60).collect();
    if summary.summary.is_empty() {
        summary.summary = "新通知".into();
    }
    if let Some(code) = &summary.code {
        if !(4..=8).contains(&code.len()) || !code.chars().all(|c| c.is_ascii_digit()) {
            summary.code = None;
        }
    }
    summary
}

/// Cheap local fallback used when DeepSeek is unavailable or disabled.
fn fallback(app: &str, title: &str, text: &str) -> Summary {
    let code = find_code(text);
    let category = if code.is_some() {
        "verification"
    } else if has_any(text, &["促销", "优惠", "限时", "折扣", "红包"]) {
        "promotion"
    } else if has_any(text, &["广告", "推广", "赞助"]) {
        "ad"
    } else if has_any(text, &["更新", "升级", "新版本"]) {
        "update"
    } else {
        "notification"
    };

    let source = if !title.trim().is_empty() { title } else { text };
    let mut summary: String = format!("{app}：{}", source.trim())
        .chars()
        .take(40)
        .collect();
    summary = summary.replace('\n', " ");
    Summary {
        category: category.into(),
        summary,
        code,
    }
}

fn has_any(text: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| text.contains(n))
}

/// 4-8 standalone ASCII digits whose neighbourhood mentions 验证码/code.
fn find_code(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let len = i - start;
        if (4..=8).contains(&len) {
            let digits = &text[start..i];
            let before = &text[..start];
            let after = &text[i..];
            let before_chars: Vec<char> = before.chars().collect();
            let context_before: String = before_chars[before_chars.len().saturating_sub(12)..]
                .iter()
                .collect();
            let context_after: String = after.chars().take(12).collect();
            let context = format!("{context_before}{context_after}").to_lowercase();
            if context.contains("验证码")
                || context.contains("校验码")
                || context.contains("动态码")
                || context.contains("code")
                || context.contains("otp")
            {
                return Some(digits.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_code_near_keyword() {
        assert_eq!(
            find_code("您的验证码是 123456，5 分钟内有效"),
            Some("123456".into())
        );
        assert_eq!(find_code("订单号 123456789012"), None);
        assert_eq!(find_code("时间 12:34:56"), None);
    }

    #[test]
    fn normalises_categories() {
        let s = normalize(Summary {
            category: "weird".into(),
            summary: "".into(),
            code: Some("12ab".into()),
        });
        assert_eq!(s.category, "other");
        assert_eq!(s.code, None);
        assert!(!s.summary.is_empty());
    }
}
