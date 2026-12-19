//! OpenAI-compatible Chat Completions client (async).

use crate::config;
use once_cell::sync::Lazy;
use serde_json::{json, Value};
use std::time::Duration;

static CLIENT: Lazy<reqwest::Client> = Lazy::new(|| {
    reqwest::Client::builder()
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
});

#[derive(Debug, Clone)]
pub struct AiError {
    pub status: Option<u16>,
    pub message: String,
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for AiError {}

pub fn chat_endpoint(api_base: &str) -> String {
    let base = api_base.trim().trim_end_matches('/');
    if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{}/chat/completions", base)
    }
}

/// Send messages using config's `openai_api` settings. Returns assistant content.
pub async fn chat_completion_with(
    api_base: &str,
    api_key: &str,
    model: &str,
    temperature: f64,
    messages: Vec<Value>,
    timeout_secs: u64,
) -> Result<String, AiError> {
    if api_key.trim().is_empty() {
        return Err(AiError { status: None, message: "未配置 API Key".into() });
    }
    let url = chat_endpoint(api_base);
    let payload = json!({
        "model": model,
        "messages": messages,
        "temperature": temperature.clamp(0.0, 2.0),
    });
    let resp = CLIENT
        .post(&url)
        .header("Authorization", format!("Bearer {}", api_key.trim()))
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(timeout_secs))
        .json(&payload)
        .send()
        .await
        .map_err(|e| AiError { status: None, message: format!("请求 AI 接口失败: {}", e) })?;
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(AiError {
            status: Some(status.as_u16()),
            message: format!("AI 接口返回 HTTP {}：{}", status.as_u16(), body.chars().take(500).collect::<String>()),
        });
    }
    let value: Value = serde_json::from_str(&body)
        .map_err(|e| AiError { status: Some(status.as_u16()), message: format!("AI 返回内容不是合法 JSON: {}", e) })?;
    let content = value
        .get("choices")
        .and_then(|v| v.get(0))
        .and_then(|v| v.get("message"))
        .and_then(|v| v.get("content"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_string();
    Ok(content)
}

/// Send system + user prompt using the config's OpenAI settings.
pub async fn chat_with_config(
    cfg: &Value,
    system_prompt: &str,
    user_content: Value,
    timeout_secs: u64,
) -> Result<String, AiError> {
    let (key, base, model, temperature) = config::public_api(cfg);
    let messages = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_content}),
    ];
    chat_completion_with(&base, &key, &model, temperature, messages, timeout_secs).await
}

pub async fn chat_text_with_config(
    cfg: &Value,
    system_prompt: &str,
    user_text: &str,
    timeout_secs: u64,
) -> Result<String, AiError> {
    chat_with_config(cfg, system_prompt, json!(user_text), timeout_secs).await
}

/// Simple chat helper for proactive engine and analysis tasks.
pub async fn simple_chat(
    cfg: &Value,
    system_prompt: &str,
    user_text: &str,
    temperature: f64,
    timeout_secs: u64,
) -> Result<String, String> {
    let (key, base, model, _) = config::public_api(cfg);
    if key.trim().is_empty() {
        return Err("未配置 API Key".into());
    }
    let messages = vec![
        json!({"role": "system", "content": system_prompt}),
        json!({"role": "user", "content": user_text}),
    ];
    chat_completion_with(&base, &key, &model, temperature, messages, timeout_secs)
        .await
        .map_err(|e| e.message)
}
