use base64::Engine as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use syncboard_core::ai::{self, AiRequest, AiResult};

const SCHEMA: u32 = 1;

#[derive(Default, Clone, Serialize, Deserialize)]
struct AiConfig {
    #[serde(default)]
    provider: String,
    #[serde(default)]
    base_url: String,
    #[serde(default)]
    model: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    encrypted_key: Option<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct AiFile {
    #[serde(default)]
    schema: u32,
    #[serde(default)]
    config: AiConfig,
}

pub struct AiHost {
    path: PathBuf,
    config: Mutex<AiConfig>,
}

impl AiHost {
    pub fn open(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir).map_err(|error| error.to_string())?;
        let path = dir.join("ai.json");
        let config = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<AiFile>(&bytes).ok())
            .filter(|file| file.schema == SCHEMA)
            .map(|file| file.config)
            .unwrap_or_default();
        Ok(Self {
            path,
            config: Mutex::new(config),
        })
    }

    pub fn status(&self) -> Value {
        let config = self.config.lock().unwrap();
        let provider = if config.provider.is_empty() {
            "deepseek"
        } else {
            config.provider.as_str()
        };
        let key_set = config.encrypted_key.is_some();
        json!({
            "provider": provider,
            "baseUrl": config.base_url,
            "model": config.model,
            "keySet": key_set,
            "configured": key_set || provider == "ollama",
        })
    }

    pub fn save(
        &self,
        provider: String,
        base_url: String,
        model: String,
        api_key: Option<String>,
    ) -> Result<Value, String> {
        let provider = provider.trim().to_ascii_lowercase();
        if !matches!(provider.as_str(), "deepseek" | "openai" | "ollama") {
            return Err("AI 供应商只能是 DeepSeek、OpenAI 兼容或 Ollama".into());
        }
        let mut config = self.config.lock().unwrap();
        config.provider = provider;
        config.base_url = base_url.trim().to_string();
        config.model = model.trim().to_string();
        if let Some(key) = api_key {
            let key = key.trim();
            config.encrypted_key = if key.is_empty() {
                None
            } else {
                Some(protect(key.as_bytes()).map_err(|error| error.to_string())?)
            };
        }
        self.persist(&config)?;
        drop(config);
        Ok(self.status())
    }

    pub fn run(
        &self,
        action: String,
        input: String,
        instruction: String,
        language: String,
    ) -> Result<AiResult, String> {
        let config = self.config.lock().unwrap().clone();
        let provider = if config.provider.is_empty() {
            "deepseek".to_string()
        } else {
            config.provider
        };
        let api_key = match config.encrypted_key.as_deref() {
            Some(value) => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(value)
                    .map_err(|_| "AI Key 数据损坏，请重新填写".to_string())?;
                String::from_utf8(unprotect(&bytes).map_err(|error| error.to_string())?)
                    .map_err(|_| "AI Key 解密失败，请重新填写".to_string())?
            }
            None => String::new(),
        };
        if provider != "ollama" && api_key.is_empty() {
            return Err("请先在设置中填写 AI API Key".into());
        }
        ai::complete(&AiRequest {
            provider,
            base_url: config.base_url,
            model: config.model,
            api_key,
            action,
            input,
            instruction,
            language,
        })
        .map_err(|error| format!("{error:#}"))
    }

    fn persist(&self, config: &AiConfig) -> Result<(), String> {
        let bytes = serde_json::to_vec_pretty(&AiFile {
            schema: SCHEMA,
            config: config.clone(),
        })
        .map_err(|error| error.to_string())?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, bytes).map_err(|error| error.to_string())?;
        if std::fs::rename(&tmp, &self.path).is_err() {
            std::fs::copy(&tmp, &self.path).map_err(|error| error.to_string())?;
            let _ = std::fs::remove_file(tmp);
        }
        Ok(())
    }
}

#[cfg(windows)]
fn protect(bytes: &[u8]) -> windows::core::Result<String> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };
    use windows::core::PCWSTR;
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
    }
    let encrypted =
        unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
    }
    Ok(base64::engine::general_purpose::STANDARD.encode(encrypted))
}

#[cfg(windows)]
fn unprotect(bytes: &[u8]) -> windows::core::Result<Vec<u8>> {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )?;
    }
    let plain = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe {
        let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
    }
    Ok(plain)
}

#[cfg(not(windows))]
fn protect(bytes: &[u8]) -> Result<String, String> {
    Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
}

#[cfg(not(windows))]
fn unprotect(bytes: &[u8]) -> Result<Vec<u8>, String> {
    Ok(bytes.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn api_key_round_trips_through_local_protection() {
        let key = b"sk-test-secret";
        let encrypted = protect(key).unwrap();
        assert!(!encrypted.contains("sk-test-secret"));
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encrypted)
            .unwrap();
        assert_eq!(unprotect(&bytes).unwrap(), key);
    }
}
