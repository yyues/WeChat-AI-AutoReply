//! Configuration loading, normalization, and saving.
//! Compatible with the existing `wechat_config_dev.json` format.

use crate::paths;
use crate::prompts;
use crate::skills;
use crate::util::{
    clean_name_list, json_f64, json_str, round_to, safe_float, safe_int, write_json_atomic,
};
use serde_json::{json, Map, Value};
use std::fs;
use std::path::Path;

pub fn default_openai_api() -> Value {
    json!({
        "api_key": "",
        "api_base": "https://api.xiaomimimo.com/v1",
        "model": "mimo-v2.6-flash",
        "temperature": 0.7,
    })
}

pub fn default_knowledge_base() -> Value {
    json!({
        "enabled": true,
        "direct_threshold": 3000,
        "top_k": 3,
        "max_context_chars": 1800,
    })
}

pub fn default_stickers_config() -> Value {
    json!({
        "enabled": true,
        "probability": 0.25,
        "cooldown_seconds": 300,
        "collect_received": true,
        "auto_tag": true,
    })
}

fn normalize_stickers_config(raw: Option<&Value>) -> Value {
    let mut out = default_stickers_config();
    if let Some(obj) = raw.and_then(|v| v.as_object()) {
        for (k, v) in obj {
            out[k] = v.clone();
        }
    }
    out["enabled"] = json!(out.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true));
    out["probability"] = json!(round_to(
        safe_float(out.get("probability"), 0.25, Some(0.0), Some(1.0)),
        2
    ));
    out["cooldown_seconds"] = json!(safe_int(out.get("cooldown_seconds"), 300, Some(0), Some(86400)));
    out["collect_received"] =
        json!(out.get("collect_received").and_then(|v| v.as_bool()).unwrap_or(true));
    out["auto_tag"] = json!(out.get("auto_tag").and_then(|v| v.as_bool()).unwrap_or(true));
    out
}

pub fn stickers_config(cfg: &Value) -> Value {
    normalize_stickers_config(cfg.get("stickers"))
}

pub fn apply_stickers_config(cfg: &mut Value, body: &Value) {
    let mut merged = stickers_config(cfg);
    let mut obj = merged.as_object().cloned().unwrap_or_default();
    if let Some(v) = body.get("enabled").and_then(|v| v.as_bool()) {
        obj.insert("enabled".into(), json!(v));
    }
    if body.get("probability").is_some() {
        obj.insert(
            "probability".into(),
            json!(round_to(safe_float(body.get("probability"), 0.25, Some(0.0), Some(1.0)), 2)),
        );
    }
    if body.get("cooldown_seconds").is_some() {
        obj.insert(
            "cooldown_seconds".into(),
            json!(safe_int(body.get("cooldown_seconds"), 300, Some(0), Some(86400))),
        );
    }
    if let Some(v) = body.get("collect_received").and_then(|v| v.as_bool()) {
        obj.insert("collect_received".into(), json!(v));
    }
    if let Some(v) = body.get("auto_tag").and_then(|v| v.as_bool()) {
        obj.insert("auto_tag".into(), json!(v));
    }
    merged = Value::Object(obj);
    cfg["stickers"] = merged;
}

pub fn default_config() -> Value {
    json!({
        "ai_engine": "openai_api",
        "openai_api": default_openai_api(),
        "system_prompt": prompts::DEFAULT_PROMPTS[0].1,
        "default_persona": "默认",
        "chat_analyze_prompt": prompts::DEFAULT_CHAT_ANALYZE_PROMPT,
        "chat_analyze_time_range": "1y",
        "chat_analyze_chunk_chars": 12000,
        "chat_analyze_max_chunks": 40,
        "chat_analyze_max_messages": 50000,
        "chat_analyze_chunk_prompt": prompts::DEFAULT_CHAT_ANALYZE_CHUNK_PROMPT,
        "chat_analyze_merge_prompt": prompts::DEFAULT_CHAT_ANALYZE_MERGE_PROMPT,
        "reply_prefix": "[AI自动回复] ",
        "include_prefix": false,
        "whitelist_mode": true,
        "whitelist": [],
        "target_configs": {},
        "blacklist": ["微信团队", "文件传输助手", "腾讯新闻", "微信支付", "服务通知", "订阅号消息"],
        "reply_delay_seconds": 0.0,
        "check_interval_seconds": 0.8,
        "reply_debounce_seconds": 0.8,
        "context_history_count": 20,
        "context_history_max_chars": 3000,
        "wechat_data_dir": "",
        "wechat_account": "",
        "wechat_source": {"interval": 1.0, "resolve_refresh_seconds": 30.0},
        "auto_focus_wechat": false,
        "ignored_keywords": ["按住鼠标", "语音输入文字", "按住说话", "按Enter发送", "发送(S)"],
        "knowledge_base": default_knowledge_base(),
        "stickers": default_stickers_config(),
        "enable_image_vision": true,
        "enable_voice_to_text": false,
        "proactive": {
            "enabled": false,
            "check_interval_seconds": 20.0,
            "quiet_hours": ["23:00", "08:00"],
            "contacts": {},
        },
    })
}

fn clean_names(raw: Option<&Value>) -> Vec<String> {
    match raw {
        Some(Value::Array(_)) => clean_name_list(raw.unwrap()),
        _ => Vec::new(),
    }
}

pub fn normalize_target_configs(raw: Option<&Value>) -> Value {
    let mut out = Map::new();
    let Some(obj) = raw.and_then(|v| v.as_object()) else {
        return Value::Object(out);
    };
    for (name, value) in obj {
        let key = name.trim();
        if key.is_empty() || !value.is_object() {
            continue;
        }
        let kind_raw = value.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        let kind = if kind_raw == "friend" || kind_raw == "group" { kind_raw } else { "" };
        let username = value.get("username").and_then(|v| v.as_str()).unwrap_or("").trim();
        let my_persona = value.get("my_persona").and_then(|v| v.as_str()).unwrap_or("").trim();
        let custom_replies = clean_names(value.get("custom_replies"));
        let member_profiles = clean_names(value.get("member_profiles"));
        let skills = clean_names(value.get("skills"));
        let stickers_enabled = value.get("stickers_enabled").and_then(|v| v.as_bool()).unwrap_or(true);
        out.insert(
            key.to_string(),
            json!({
                "kind": kind,
                "username": username,
                "my_persona": my_persona,
                "custom_replies": custom_replies,
                "member_profiles": member_profiles,
                "skills": skills,
                "stickers_enabled": stickers_enabled,
            }),
        );
    }
    Value::Object(out)
}

/// Normalize a loaded config dictionary exactly like `WebService.load_config`.
pub fn normalize_loaded_config(loaded: &Value) -> Value {
    let mut default = default_config();
    let Some(loaded_obj) = loaded.as_object() else {
        return default;
    };
    // default.update(loaded)
    for (k, v) in loaded_obj {
        default[k] = v.clone();
    }
    let mut oa_default = default_openai_api().as_object().cloned().unwrap_or_default();
    if let Some(oa_loaded) = default.get("openai_api").and_then(|v| v.as_object()) {
        for (k, v) in oa_loaded {
            oa_default[k] = v.clone();
        }
    }
    let has_key = oa_default
        .get("api_key")
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if !has_key {
        if let Some(v) = default.get("api_key").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            oa_default["api_key"] = json!(v);
        }
    }
    let has_base = oa_default
        .get("api_base")
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if !has_base {
        if let Some(v) = default.get("api_url").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            oa_default["api_base"] = json!(v);
        }
    }
    let has_model = oa_default
        .get("model")
        .and_then(|v| v.as_str())
        .map(|s| !s.is_empty())
        .unwrap_or(false);
    if !has_model {
        if let Some(v) = default.get("api_model").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            oa_default["model"] = json!(v);
        }
    }
    for legacy in ["api_key", "api_url", "api_model"] {
        default.as_object_mut().map(|m| m.remove(legacy));
    }
    let temp = safe_float(oa_default.get("temperature"), 0.7, Some(0.0), Some(2.0));
    oa_default["temperature"] = json!(temp);
    default["openai_api"] = Value::Object(oa_default);

    let friend_personas = default
        .get("friend_personas")
        .and_then(|v| v.as_object())
        .map(|obj| {
            let mut m = Map::new();
            for (k, v) in obj {
                if !v.is_null() {
                    m.insert(k.clone(), json!(v.to_string()));
                }
            }
            Value::Object(m)
        })
        .unwrap_or(json!({}));
    default["friend_personas"] = friend_personas;
    default["friend_skills"] = skills::sanitize_friend_skills(default.get("friend_skills"));

    prompts::normalize_chat_prompt_config(&mut default);
    default["whitelist"] = json!(clean_names(default.get("whitelist")));
    default["target_configs"] = normalize_target_configs(default.get("target_configs"));
    default["blacklist"] = json!(clean_names(default.get("blacklist")));

    let mut kb_merged = default_knowledge_base();
    if let Some(kb_obj) = default.get("knowledge_base").and_then(|v| v.as_object()) {
        for (k, v) in kb_obj {
            kb_merged[k] = v.clone();
        }
    }
    kb_merged["enabled"] = json!(kb_merged.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true));
    kb_merged["direct_threshold"] = json!(safe_int(kb_merged.get("direct_threshold"), 3000, Some(0), Some(100000)));
    kb_merged["top_k"] = json!(safe_int(kb_merged.get("top_k"), 3, Some(1), Some(8)));
    kb_merged["max_context_chars"] =
        json!(safe_int(kb_merged.get("max_context_chars"), 1800, Some(500), Some(6000)));
    default["knowledge_base"] = kb_merged;
    default["stickers"] = normalize_stickers_config(default.get("stickers"));

    default["wechat_data_dir"] = json!(json_str(&default, "wechat_data_dir").trim());
    default["wechat_account"] = json!(json_str(&default, "wechat_account").trim());

    let mut ws = json!({"interval": 1.0, "resolve_refresh_seconds": 30.0});
    if let Some(ws_obj) = default.get("wechat_source").and_then(|v| v.as_object()) {
        for (k, v) in ws_obj {
            ws[k] = v.clone();
        }
    }
    ws["interval"] = json!(round_to(safe_float(ws.get("interval"), 1.0, Some(0.5), Some(10.0)), 2));
    ws["resolve_refresh_seconds"] =
        json!(round_to(safe_float(ws.get("resolve_refresh_seconds"), 30.0, Some(5.0), Some(600.0)), 1));
    default["wechat_source"] = ws;

    default["reply_debounce_seconds"] = json!(round_to(
        safe_float(default.get("reply_debounce_seconds"), 0.8, Some(0.0), Some(5.0)),
        2
    ));
    default["context_history_count"] =
        json!(safe_int(default.get("context_history_count"), 20, Some(5), Some(100)));
    default["context_history_max_chars"] =
        json!(safe_int(default.get("context_history_max_chars"), 3000, Some(500), Some(10000)));

    let range = json_str(&default, "chat_analyze_time_range");
    if !["1m", "3m", "6m", "1y", "2y", "3y", "4y", "5y"].contains(&range.as_str()) {
        default["chat_analyze_time_range"] = json!("1y");
    }
    default["chat_analyze_chunk_chars"] =
        json!(safe_int(default.get("chat_analyze_chunk_chars"), 12000, Some(2000), Some(60000)));
    default["chat_analyze_max_chunks"] =
        json!(safe_int(default.get("chat_analyze_max_chunks"), 40, Some(1), Some(200)));
    default["chat_analyze_max_messages"] =
        json!(safe_int(default.get("chat_analyze_max_messages"), 50000, Some(100), Some(200000)));
    if json_str(&default, "chat_analyze_chunk_prompt").trim().is_empty() {
        default["chat_analyze_chunk_prompt"] = json!(prompts::DEFAULT_CHAT_ANALYZE_CHUNK_PROMPT);
    }
    if json_str(&default, "chat_analyze_merge_prompt").trim().is_empty() {
        default["chat_analyze_merge_prompt"] = json!(prompts::DEFAULT_CHAT_ANALYZE_MERGE_PROMPT);
    }
    default["proactive"] = crate::proactive::normalize_proactive_config_value(default.get("proactive"));
    default
}

/// Load the config file. Returns `(config, config_error)`.
pub fn load_config_from(path: &Path) -> (Value, Option<String>) {
    if !path.exists() {
        return (normalize_loaded_config(&json!({})), None);
    }
    let parse = (|| -> Result<Value, String> {
        let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
        serde_json::from_str::<Value>(&text).map_err(|e| e.to_string())
    })();
    match parse {
        Ok(v) if v.is_object() => (normalize_loaded_config(&v), None),
        Ok(_) => (normalize_loaded_config(&json!({})), None),
        Err(err) => {
            let mut backup_note = String::new();
            let stamp = chrono::Local::now().format("%Y%m%d_%H%M%S");
            let bak = path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(format!("wechat_config_dev.corrupt_{}.bak", stamp));
            if fs::copy(path, &bak).is_ok() {
                backup_note = format!("\n\n原文件已自动备份至：\n{}", bak.display());
            }
            let msg = format!(
                "读取配置文件 wechat_config_dev.json 失败（可能是手动编辑导致 JSON 语法错误）：\n{}{}\n\n当前已临时加载默认配置，请核对并恢复您的 API Key 与好友白名单后再保存。",
                err, backup_note
            );
            (normalize_loaded_config(&json!({})), Some(msg))
        }
    }
}

pub fn load_config() -> (Value, Option<String>) {
    load_config_from(&paths::config_file())
}

pub fn save_config_to(path: &Path, cfg: &Value) -> Result<(), String> {
    write_json_atomic(path, cfg)
}

pub fn public_api(cfg: &Value) -> (String, String, String, f64) {
    let oa = cfg.get("openai_api");
    let key = oa.and_then(|v| v.get("api_key")).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let base = oa.and_then(|v| v.get("api_base")).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let base = if base.is_empty() { json_str(cfg, "api_url") } else { base };
    let base = if base.is_empty() { "https://api.xiaomimimo.com/v1".to_string() } else { base };
    let model = oa.and_then(|v| v.get("model")).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let model = if model.is_empty() { json_str(cfg, "api_model") } else { model };
    let model = if model.is_empty() { "mimo-v2.6-flash".to_string() } else { model };
    let temperature = oa.and_then(|v| v.get("temperature")).and_then(|v| v.as_f64()).unwrap_or(0.7);
    (key, base, model, temperature.clamp(0.0, 2.0))
}

pub fn engine_payload(cfg: &Value) -> Value {
    let (key, base, model, temperature) = public_api(cfg);
    let include_prefix = cfg.get("include_prefix").and_then(|v| v.as_bool()).unwrap_or(false);
    let reply_prefix = {
        let p = json_str(cfg, "reply_prefix");
        if p.is_empty() { "[AI自动回复] ".to_string() } else { p }
    };
    json!({
        "api_base": base,
        "api_key": key,
        "model": model,
        "temperature": temperature,
        "include_prefix": include_prefix,
        "reply_prefix": reply_prefix,
        "reply_delay_seconds": crate::util::round_to(crate::util::safe_float(cfg.get("reply_delay_seconds"), 0.0, Some(0.0), Some(10.0)), 1),
        "check_interval_seconds": crate::util::round_to(crate::util::safe_float(cfg.get("check_interval_seconds"), 0.8, Some(0.3), Some(5.0)), 1),
        "enable_image_vision": cfg.get("enable_image_vision").and_then(|v| v.as_bool()).unwrap_or(true),
        "enable_voice_to_text": cfg.get("enable_voice_to_text").and_then(|v| v.as_bool()).unwrap_or(false),
    })
}

/// Apply `PUT /api/engine` onto config. Returns the success message.
pub fn apply_engine_update(cfg: &mut Value, body: &Value) -> String {
    let mut oa = cfg.get("openai_api").cloned().filter(|v| v.is_object()).unwrap_or_else(default_openai_api);
    if let Some(v) = body.get("api_base").and_then(|v| v.as_str()) {
        oa["api_base"] = json!(v.trim());
    }
    if let Some(v) = body.get("api_key").and_then(|v| v.as_str()) {
        oa["api_key"] = json!(v.trim());
    }
    if let Some(v) = body.get("model").and_then(|v| v.as_str()) {
        oa["model"] = json!(v.trim());
    }
    if let Some(v) = body.get("temperature") {
        oa["temperature"] = json!(crate::util::safe_float(Some(v), 0.7, Some(0.0), Some(2.0)));
    }
    cfg["ai_engine"] = json!("openai_api");
    cfg["openai_api"] = oa;
    if let Some(obj) = cfg.as_object_mut() {
        for k in ["api_key", "api_url", "api_model"] {
            obj.remove(k);
        }
    }
    if let Some(v) = body.get("include_prefix").and_then(|v| v.as_bool()) {
        cfg["include_prefix"] = json!(v);
    }
    if let Some(v) = body.get("reply_prefix").and_then(|v| v.as_str()) {
        cfg["reply_prefix"] = json!(v.trim());
    }
    if let Some(v) = body.get("reply_delay_seconds") {
        cfg["reply_delay_seconds"] = json!(round_to(safe_float(Some(v), 0.0, Some(0.0), Some(10.0)), 1));
    }
    if let Some(v) = body.get("check_interval_seconds") {
        cfg["check_interval_seconds"] =
            json!(round_to(safe_float(Some(v), 0.8, Some(0.3), Some(5.0)), 1));
    }
    if let Some(v) = body.get("enable_image_vision").and_then(|v| v.as_bool()) {
        cfg["enable_image_vision"] = json!(v);
    }
    if let Some(v) = body.get("enable_voice_to_text").and_then(|v| v.as_bool()) {
        cfg["enable_voice_to_text"] = json!(v);
    }
    if let Some(v) = body.get("system_prompt").and_then(|v| v.as_str()) {
        let trimmed = v.trim();
        cfg["system_prompt"] = json!(if trimmed.is_empty() { prompts::DEFAULT_PROMPTS[0].1 } else { trimmed });
    }
    if cfg.get("default_persona").is_none() {
        cfg["default_persona"] = json!("默认");
    }
    "配置已成功写入，后台 AI 守护进程将自动应用最新设置。".to_string()
}

pub fn get_str<'a>(cfg: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut cur = cfg;
    for p in path {
        cur = cur.get(*p)?;
    }
    cur.as_str()
}

pub fn get_f64(cfg: &Value, key: &str, default: f64) -> f64 {
    json_f64(cfg, key, default)
}

pub fn get_str_field(cfg: &Value, key: &str) -> String {
    json_str(cfg, key)
}
