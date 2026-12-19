//! Sticker (表情包) library: local index, auto-collection from received messages,
//! AI tagging, prompt catalog, marker parsing, and send-time cooldown state.

use crate::ai;
use crate::config;
use crate::media;
use crate::paths;
use crate::util::{now_unix, read_json_file, truncate_chars, write_json_atomic};
use md5::{Digest, Md5};
use once_cell::sync::Lazy;
use parking_lot::Mutex;
use rand::Rng;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::fs;
use std::path::PathBuf;

const MAX_STICKERS: usize = 300;
const MAX_FILE_BYTES: usize = 6 * 1024 * 1024;
const CATALOG_LIMIT: usize = 40;

static IO_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
static MARKER_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\[{1,2}\s*表情\s*[:：]\s*([^\[\]【】\r\n]{1,24})\s*\]{1,2}").unwrap());

fn detect_ext(bytes: &[u8]) -> Option<&'static str> {
    let fmt = image::guess_format(bytes).ok()?;
    match fmt {
        image::ImageFormat::Png => Some("png"),
        image::ImageFormat::Jpeg => Some("jpg"),
        image::ImageFormat::Gif => Some("gif"),
        image::ImageFormat::WebP => Some("webp"),
        _ => None,
    }
}

fn content_type_for(path: &std::path::Path) -> &'static str {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        _ => "application/octet-stream",
    }
}

pub fn content_type_of(path: &std::path::Path) -> &'static str {
    content_type_for(path)
}

fn read_index() -> Vec<Value> {
    let raw = read_json_file(&paths::stickers_index_file()).unwrap_or_else(|| json!([]));
    let arr = raw
        .as_array()
        .cloned()
        .or_else(|| raw.get("items").and_then(|v| v.as_array()).cloned())
        .unwrap_or_default();
    arr.into_iter().filter(|v| v.is_object()).collect()
}

fn write_index(items: &[Value]) -> Result<(), String> {
    write_json_atomic(&paths::stickers_index_file(), &json!({ "items": items }))
}

fn clean_tags(raw: Option<&Value>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::new();
    if let Some(arr) = raw.and_then(|v| v.as_array()) {
        for item in arr {
            let tag = item
                .as_str()
                .unwrap_or("")
                .trim()
                .trim_start_matches('#')
                .trim()
                .to_string();
            let tag: String = tag.chars().take(12).collect();
            if tag.is_empty() {
                continue;
            }
            let key = tag.to_lowercase();
            if seen.insert(key) {
                out.push(tag);
            }
            if out.len() >= 6 {
                break;
            }
        }
    }
    out
}

fn public_entry(entry: &Value) -> Value {
    let mut obj = entry.as_object().cloned().unwrap_or_default();
    let id = obj.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
    obj.insert("url".into(), json!(format!("/api/stickers/file/{}", id)));
    Value::Object(obj)
}

pub fn list_stickers() -> Vec<Value> {
    let mut items: Vec<Value> = read_index().iter().map(public_entry).collect();
    items.sort_by(|a, b| {
        let ta = a.get("created_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let tb = b.get("created_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
        tb.partial_cmp(&ta).unwrap_or(std::cmp::Ordering::Equal)
    });
    items
}

pub fn stats() -> Value {
    let items = read_index();
    let total = items.len();
    let enabled = items
        .iter()
        .filter(|e| e.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true))
        .count();
    let tagged = items
        .iter()
        .filter(|e| !clean_tags(e.get("tags")).is_empty())
        .count();
    json!({"total": total, "enabled": enabled, "tagged": tagged})
}

fn find_index(items: &[Value], id: &str) -> Option<usize> {
    items
        .iter()
        .position(|e| e.get("id").and_then(|v| v.as_str()) == Some(id))
}

pub fn get_entry(id: &str) -> Option<Value> {
    let items = read_index();
    let idx = find_index(&items, id)?;
    Some(items[idx].clone())
}

pub fn entry_file_path(entry: &Value) -> PathBuf {
    let file = entry.get("file").and_then(|v| v.as_str()).unwrap_or("");
    let name = std::path::Path::new(file)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    paths::stickers_files_dir().join(name)
}

pub fn get_entry_file(id: &str) -> Option<PathBuf> {
    let entry = get_entry(id)?;
    let path = entry_file_path(&entry);
    if path.is_file() {
        Some(path)
    } else {
        None
    }
}

/// Add sticker bytes to the library. Returns `(entry, is_new)`; duplicates (same md5)
/// return the existing entry.
pub fn ingest_bytes(
    bytes: &[u8],
    name: Option<&str>,
    source: &str,
    tags: Vec<String>,
    description: &str,
) -> Result<(Value, bool), String> {
    if bytes.is_empty() {
        return Err("图片内容为空".into());
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Err("图片文件过大（上限 6MB）".into());
    }
    let ext = detect_ext(bytes).ok_or_else(|| "不支持的图片格式（仅支持 PNG/JPG/GIF/WEBP）".to_string())?;
    image::load_from_memory(bytes).map_err(|e| format!("图片解码失败: {}", e))?;
    let md5 = hex::encode(Md5::digest(bytes));
    let _guard = IO_LOCK.lock();
    let mut items = read_index();
    if let Some(existing) = items
        .iter()
        .find(|e| e.get("md5").and_then(|v| v.as_str()) == Some(md5.as_str()))
        .cloned()
    {
        return Ok((existing, false));
    }
    if items.len() >= MAX_STICKERS {
        return Err(format!("表情库已满（上限 {} 个）", MAX_STICKERS));
    }
    let files_dir = paths::stickers_files_dir();
    fs::create_dir_all(&files_dir).map_err(|e| e.to_string())?;
    let file_name = format!("{}.{}", md5, ext);
    fs::write(files_dir.join(&file_name), bytes).map_err(|e| format!("保存表情文件失败: {}", e))?;
    let now = now_unix();
    let id: String = md5.chars().take(12).collect();
    let clean_name = name
        .unwrap_or("")
        .trim()
        .trim_end_matches(|c: char| c == '.' )
        .to_string();
    let entry = json!({
        "id": id,
        "name": if clean_name.is_empty() { "表情包".to_string() } else { truncate_chars(&clean_name, 30) },
        "file": file_name,
        "md5": md5,
        "tags": clean_tags(Some(&json!(tags))),
        "description": truncate_chars(description.trim(), 60),
        "source": if source.trim().is_empty() { "upload" } else { source.trim() },
        "enabled": true,
        "created_at": now,
        "updated_at": now,
    });
    items.push(entry.clone());
    write_index(&items)?;
    Ok((entry, true))
}

pub fn update_entry(id: &str, patch: &Value) -> Result<Value, String> {
    let _guard = IO_LOCK.lock();
    let mut items = read_index();
    let Some(idx) = find_index(&items, id) else {
        return Err("未找到该表情包".into());
    };
    let obj = items[idx].as_object_mut().ok_or_else(|| "表情包数据异常".to_string())?;
    if let Some(name) = patch.get("name").and_then(|v| v.as_str()) {
        let name = name.trim();
        if !name.is_empty() {
            obj.insert("name".into(), json!(truncate_chars(name, 30)));
        }
    }
    if patch.get("tags").is_some() {
        obj.insert("tags".into(), json!(clean_tags(patch.get("tags"))));
    }
    if let Some(desc) = patch.get("description").and_then(|v| v.as_str()) {
        obj.insert("description".into(), json!(truncate_chars(desc.trim(), 60)));
    }
    if let Some(enabled) = patch.get("enabled").and_then(|v| v.as_bool()) {
        obj.insert("enabled".into(), json!(enabled));
    }
    obj.insert("updated_at".into(), json!(now_unix()));
    let updated = items[idx].clone();
    write_index(&items)?;
    Ok(updated)
}

pub fn delete_entry(id: &str) -> Result<(), String> {
    let _guard = IO_LOCK.lock();
    let mut items = read_index();
    let Some(idx) = find_index(&items, id) else {
        return Err("未找到该表情包".into());
    };
    let removed = items.remove(idx);
    let path = entry_file_path(&removed);
    let _ = fs::remove_file(path);
    write_index(&items)?;
    Ok(())
}

fn enabled_entries() -> Vec<Value> {
    read_index()
        .into_iter()
        .filter(|e| e.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true))
        .collect()
}

/// Read-only count of enabled stickers (used by sandbox diagnostics).
pub fn enabled_count() -> usize {
    enabled_entries().len()
}

fn entry_tags(entry: &Value) -> Vec<String> {
    clean_tags(entry.get("tags"))
}

fn norm_tag(s: &str) -> String {
    s.trim()
        .trim_start_matches('#')
        .trim_start_matches("表情包")
        .trim_start_matches("表情")
        .trim_matches(|c: char| c.is_whitespace() || "「」『』【】[]()（）\"'“”".contains(c))
        .to_lowercase()
}

fn catalog_line(entry: &Value) -> Option<String> {
    let tags = entry_tags(entry);
    if tags.is_empty() {
        return None;
    }
    let desc = entry
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let name = entry.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    let label = if !desc.is_empty() {
        truncate_chars(&desc, 36)
    } else if !name.is_empty() && name != "表情包" {
        truncate_chars(&name, 36)
    } else {
        String::new()
    };
    let tag_text = tags.join("、");
    if label.is_empty() {
        Some(format!("- 标签：{}", tag_text))
    } else {
        Some(format!("- 标签：{}｜画面：{}", tag_text, label))
    }
}

/// Prompt block injected into the system prompt when stickers are enabled and available.
pub fn build_prompt_block(cfg: &Value) -> String {
    let st = config::stickers_config(cfg);
    if !st.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
        return String::new();
    }
    let lines: Vec<String> = enabled_entries()
        .iter()
        .take(CATALOG_LIMIT)
        .filter_map(catalog_line)
        .collect();
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "【表情包使用】\n你可以在情绪合适时（如开心、无语、点赞、撒娇、安慰、道别等）在文字回复的最后附带最多 1 个表情包；不是每条都要发，不合适就不发，纯文字也很自然。\n若要发表情包，请严格在文字回复末尾追加标记 `[[表情:标签]]`，标签必须从下方清单中选择一个（可填该行任意一个标签），禁止编造清单外的标签，也不要在正文里解释这个标记。\n【可用表情包清单】\n{}",
        lines.join("\n")
    )
}

/// Split a cleaned AI reply into `(text, optional sticker tag)` and strip the marker.
pub fn parse_reply_marker(text: &str) -> (String, Option<String>) {
    let tag = MARKER_RE.captures(text).and_then(|caps| {
        caps.get(1)
            .map(|m| m.as_str().trim().to_string())
            .filter(|s| !s.is_empty())
    });
    let cleaned = MARKER_RE.replace_all(text, "").to_string();
    let cleaned = cleaned.trim().to_string();
    (cleaned, tag)
}

/// Pick an enabled sticker matching the tag (or id/name/description), random among matches.
pub fn match_entry(tag: &str) -> Option<Value> {
    let raw = tag.trim();
    if raw.is_empty() {
        return None;
    }
    let wanted = norm_tag(raw);
    let entries = enabled_entries();
    if wanted.is_empty() {
        // Raw value may be an id; check ids first.
        return entries
            .into_iter()
            .find(|e| e.get("id").and_then(|v| v.as_str()) == Some(raw));
    }
    let mut exact: Vec<Value> = Vec::new();
    let mut fuzzy: Vec<Value> = Vec::new();
    for entry in entries {
        let id = entry.get("id").and_then(|v| v.as_str()).unwrap_or("");
        if id == raw {
            return Some(entry);
        }
        let tags = entry_tags(&entry);
        let name_n = norm_tag(entry.get("name").and_then(|v| v.as_str()).unwrap_or(""));
        let desc_n = norm_tag(entry.get("description").and_then(|v| v.as_str()).unwrap_or(""));
        let tag_hit = tags.iter().any(|t| {
            let tn = norm_tag(t);
            tn == wanted
        });
        if tag_hit {
            exact.push(entry.clone());
            continue;
        }
        let fuzzy_hit = tags.iter().any(|t| {
            let tn = norm_tag(t);
            !tn.is_empty() && (tn.contains(&wanted) || wanted.contains(&tn))
        }) || (!name_n.is_empty() && (name_n.contains(&wanted) || wanted.contains(&name_n)))
            || (!desc_n.is_empty() && (desc_n.contains(&wanted) || wanted.contains(&desc_n)));
        if fuzzy_hit {
            fuzzy.push(entry);
        }
    }
    let pool = if !exact.is_empty() { exact } else { fuzzy };
    if pool.is_empty() {
        return None;
    }
    let idx = rand::thread_rng().gen_range(0..pool.len());
    Some(pool[idx].clone())
}

// ---------------------------------------------------------------------------
// Cooldown / probability state shared across reply workers (persisted).
// ---------------------------------------------------------------------------

fn read_state() -> Map<String, Value> {
    read_json_file(&paths::stickers_state_file())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn last_sent_at(target_key: &str) -> f64 {
    read_state()
        .get("last_sent")
        .and_then(|v| v.as_object())
        .and_then(|m| m.get(target_key))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
}

pub fn mark_sent(target_key: &str) {
    let _guard = IO_LOCK.lock();
    let mut state = read_state();
    let mut map = state
        .get("last_sent")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    map.insert(target_key.to_string(), json!(now_unix()));
    state.insert("last_sent".into(), Value::Object(map));
    let _ = write_json_atomic(&paths::stickers_state_file(), &Value::Object(state));
}

/// Decide whether to send a sticker for `tag` to `target_key`.
/// Applies global switch, probability roll and cooldown; returns the chosen entry.
pub fn pick_for_send(cfg: &Value, target_key: &str, tag: &str, respect_probability: bool) -> Option<Value> {
    let st = config::stickers_config(cfg);
    if !st.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
        return None;
    }
    let cooldown = st.get("cooldown_seconds").and_then(|v| v.as_f64()).unwrap_or(300.0);
    if cooldown > 0.0 {
        let last = last_sent_at(target_key);
        if last > 0.0 && now_unix() - last < cooldown {
            return None;
        }
    }
    if respect_probability {
        let prob = st.get("probability").and_then(|v| v.as_f64()).unwrap_or(0.25).clamp(0.0, 1.0);
        if prob < 1.0 && rand::thread_rng().gen::<f64>() > prob {
            return None;
        }
    }
    match_entry(tag)
}

// ---------------------------------------------------------------------------
// AI auto tagging for collected stickers.
// ---------------------------------------------------------------------------

fn extract_json_object(raw: &str) -> Option<Value> {
    let closed = Regex::new(r"(?is)<think>.*?</think>").ok()?;
    let open = Regex::new(r"(?is)<think>.*$").ok()?;
    let mut text = closed.replace_all(raw, "").to_string();
    text = open.replace_all(&text, "").to_string();
    let fence = Regex::new(r"(?s)```[a-zA-Z0-9_-]*\s*(.*?)```").ok()?;
    if let Some(caps) = fence.captures(&text) {
        if let Some(inner) = caps.get(1) {
            text = inner.as_str().to_string();
        }
    }
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end <= start {
        return None;
    }
    serde_json::from_str::<Value>(&text[start..=end]).ok()
}

/// Ask the configured multimodal model to tag a sticker and update the entry.
pub async fn auto_tag_entry(cfg: &Value, id: &str, bytes: &[u8]) -> Result<(), String> {
    let (data_url, _) = media::encode_image_bytes_to_data_url(bytes, 512, 80)?;
    let system = "你是微信表情包整理助手。请观察表情包画面（人物表情、文字、动作、氛围），输出 1~4 个最贴切的中文情绪/场景标签，并写一句不超过 30 字的画面描述。\n只输出一个 JSON 对象，不要 Markdown 代码围栏或任何解释，格式：{\"tags\":[\"开心\"],\"description\":\"描述\"}";
    let user_content = json!([
        {"type": "text", "text": "请为这张表情包打标签并描述画面。"},
        {"type": "image_url", "image_url": {"url": data_url}}
    ]);
    let raw = ai::chat_with_config(cfg, system, user_content, 20)
        .await
        .map_err(|e| e.message)?;
    let parsed = extract_json_object(&raw).ok_or_else(|| "模型输出无法解析为 JSON".to_string())?;
    let tags = clean_tags(parsed.get("tags"));
    if tags.is_empty() {
        return Err("模型未返回有效标签".into());
    }
    let desc = parsed
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    update_entry(id, &json!({"tags": tags, "description": desc}))?;
    Ok(())
}

#[allow(dead_code)]
fn _unused(map: Map<String, Value>) -> Map<String, Value> {
    map
}
