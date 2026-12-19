//! Shared chat helpers: contact resolution, context/transcript building, prompt
//! preparation, custom reply injection, and AI reply generation.

use crate::ai;
use crate::config;
use crate::db::{MessageRow, WeChatDb};
use crate::knowledge;
use crate::media;
use crate::prompts::{self, CustomReplyMeta, PromptMeta};
use crate::skills;
use crate::util::json_string_list;
use chrono::{Datelike, Local, TimeZone, Timelike};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub const VOICE_PROMPT_TEXT: &str = "（好友发来一段语音，当前无法识别语音内容，请用主人自然口语礼貌告诉对方刚那条语音没听清、让对方打字说一下）";

#[derive(Clone, Debug)]
pub struct TargetInfo {
    pub username: String,
    pub canonical: String,
    pub display_name: String,
    pub send_name: String,
    pub is_group: bool,
}

pub fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&nbsp;", " ")
}

pub fn extract_xml_title(text: &str) -> String {
    if !text.contains("<title>") {
        return String::new();
    }
    let re = Regex::new(r"(?is)<title>(.*?)</title>").unwrap();
    let Some(caps) = re.captures(text) else {
        return String::new();
    };
    let raw = caps.get(1).map(|m| m.as_str()).unwrap_or("");
    let raw = Regex::new(r"(?s)<!\[CDATA\[(.*?)\]\]>")
        .unwrap()
        .replace_all(raw, "$1")
        .to_string();
    let raw = Regex::new(r"<[^>]+>").unwrap().replace_all(&raw, "").to_string();
    html_unescape(&raw).trim().to_string()
}

pub fn clean_group_content(content: &str, sender_username: &str) -> String {
    let mut text = content.to_string();
    if !sender_username.is_empty() {
        let prefix = format!("{}:", sender_username);
        if text.starts_with(&prefix) {
            text = text[prefix.len()..].trim_start_matches(['\n', ' ']).to_string();
        }
    }
    let re = Regex::new(r"^wxid_[A-Za-z0-9_-]+:\s*").unwrap();
    re.replace(&text, "").trim().to_string()
}

fn strip_member_count(name: &str) -> String {
    let re = Regex::new(r"\s*[\(（]\d+[\)）]\s*$").unwrap();
    re.replace(name, "").to_string()
}

fn norm_name(name: &str) -> String {
    name.trim()
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !"^_~-., '\"`*#@!:;|/\\".contains(*c))
        .collect()
}

pub fn resolve_contact_candidates(db: &WeChatDb, entry: &str) -> HashMap<String, Value> {
    let target_norm = norm_name(entry);
    let target_base = norm_name(&strip_member_count(entry));
    let mut found: HashMap<String, Value> = HashMap::new();

    fn add_hit(found: &mut HashMap<String, Value>, username: &str, display: &str, nick: &str, remark: &str, target_norm: &str, target_base: &str) {
        let u = username.trim();
        if u.is_empty() {
            return;
        }
        let mut names = vec![norm_name(display), norm_name(&strip_member_count(display))];
        if !nick.is_empty() {
            names.push(norm_name(nick));
        }
        if !remark.is_empty() {
            names.push(norm_name(remark));
        }
        if names.iter().any(|n| !n.is_empty() && (n == target_norm || n == target_base)) {
            let disp = if !display.is_empty() {
                display.to_string()
            } else if !nick.is_empty() {
                nick.to_string()
            } else if !remark.is_empty() {
                remark.to_string()
            } else {
                u.to_string()
            };
            found.insert(
                u.to_string(),
                json!({"username": u, "display": disp, "nick_name": nick, "remark": remark}),
            );
        }
    }

    for h in db.search_contact(entry) {
        let username = h.get("username").and_then(|v| v.as_str()).unwrap_or("").trim();
        let nick = h.get("nick_name").and_then(|v| v.as_str()).unwrap_or("");
        let remark = h.get("remark").and_then(|v| v.as_str()).unwrap_or("");
        let display = if !remark.trim().is_empty() { remark.trim() } else { nick.trim() };
        add_hit(&mut found, username, display, nick.trim(), remark.trim(), &target_norm, &target_base);
    }
    if found.is_empty() {
        for s in db.get_sessions(500) {
            let u = s.get("username").and_then(|v| v.as_str()).unwrap_or("").trim();
            if u.is_empty() {
                continue;
            }
            let disp = db.get_nickname(u);
            add_hit(&mut found, u, &disp, "", "", &target_norm, &target_base);
        }
    }
    found
}

pub fn resolve_contact_target(db: &WeChatDb, entry: &str) -> Result<TargetInfo, String> {
    let name = entry.trim();
    if name.is_empty() {
        return Err("好友备注名不能为空".into());
    }
    let mut cands = resolve_contact_candidates(db, name);
    if cands.is_empty() {
        return Err(format!("未在微信数据库中找到【{}】，请确认备注名/群名是否正确", name));
    }
    if cands.len() > 1 {
        return Err(format!("【{}】匹配到 {} 个会话，请填写更精确的备注名", name, cands.len()));
    }
    let (username, cand) = cands.drain().next().unwrap();
    let display = cand.get("display").and_then(|v| v.as_str()).unwrap_or(name).to_string();
    let mut send_name = db.get_nickname(&username);
    if send_name.is_empty() || send_name.starts_with("wxid_") || send_name.ends_with("@chatroom") {
        send_name = display.clone();
    }
    let is_group = username.ends_with("@chatroom");
    Ok(TargetInfo {
        username,
        canonical: name.to_string(),
        display_name: display,
        send_name,
        is_group,
    })
}

pub fn blacklist_hit(cfg: &Value, username: &str, names: &[&str]) -> Option<String> {
    let blacklist = json_string_list(cfg, "blacklist");
    if let Some(hit) = blacklist.iter().find(|b| b.as_str() == username) {
        return Some(hit.clone());
    }
    let blacklist_norm: Vec<(String, String)> = blacklist
        .iter()
        .map(|b| (norm_name(b), b.clone()))
        .filter(|(n, _)| !n.is_empty())
        .collect();
    for n in names {
        let nn = norm_name(n);
        if nn.is_empty() {
            continue;
        }
        if let Some((_, raw)) = blacklist_norm.iter().find(|(b, _)| nn.contains(b.as_str())) {
            return Some(raw.clone());
        }
    }
    None
}

pub fn blacklist_match(cfg: &Value, username: &str, names: &[&str]) -> bool {
    blacklist_hit(cfg, username, names).is_some()
}

pub fn resolve_whitelist_entry(db: &WeChatDb, cfg: &Value, entry: &str) -> Result<TargetInfo, String> {
    let entry = entry.trim();
    let bound_username = cfg
        .get("target_configs")
        .and_then(|v| v.get(entry))
        .and_then(|v| v.get("username"))
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if !bound_username.is_empty() {
        let display = db.get_nickname(&bound_username);
        let display = if display.is_empty() || display == bound_username { entry.to_string() } else { display };
        let mut send_name = db.get_nickname(&bound_username);
        if send_name.is_empty() || send_name.starts_with("wxid_") || send_name.ends_with("@chatroom") {
            send_name = display.clone();
        }
        return Ok(TargetInfo {
            username: bound_username.clone(),
            canonical: entry.to_string(),
            display_name: display,
            send_name,
            is_group: bound_username.ends_with("@chatroom"),
        });
    }
    let cands = resolve_contact_candidates(db, entry);
    if cands.len() > 1 {
        return Err(format!("【{}】匹配到多个会话，请绑定 username", entry));
    }
    let Some((username, cand)) = cands.into_iter().next() else {
        return Err(format!("未找到【{}】", entry));
    };
    let display = cand.get("display").and_then(|v| v.as_str()).unwrap_or(entry).to_string();
    let mut send_name = db.get_nickname(&username);
    if send_name.is_empty() || send_name.starts_with("wxid_") || send_name.ends_with("@chatroom") {
        send_name = display.clone();
    }
    Ok(TargetInfo {
        username: username.clone(),
        canonical: entry.to_string(),
        display_name: display,
        send_name,
        is_group: username.ends_with("@chatroom"),
    })
}

pub fn load_group_member_names(db: &WeChatDb, target: &TargetInfo) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if !target.is_group {
        return out;
    }
    for m in db.get_group_members(&target.username) {
        let u = m.get("username").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        if u.is_empty() {
            continue;
        }
        let remark = m.get("remark").and_then(|v| v.as_str()).unwrap_or("").trim();
        let nick = m.get("nick_name").and_then(|v| v.as_str()).unwrap_or("").trim();
        let name = if !remark.is_empty() { remark } else { nick };
        if !name.is_empty() {
            out.insert(u, name.to_string());
        }
    }
    out
}

pub fn message_display_text(m: &MessageRow) -> String {
    match m.msg_type.as_str() {
        "文本" => clean_group_content(&m.content, &m.sender_username),
        "图片" => "[图片]".into(),
        "动画表情" => "[动画表情]".into(),
        "语音" => "[语音]".into(),
        "视频" => "[视频]".into(),
        "位置" => "[位置]".into(),
        "文件/链接/卡片" => {
            let title = extract_xml_title(&m.content);
            if title.is_empty() { "[文件/链接/卡片]".into() } else { format!("[分享] {}", title) }
        }
        "红包" => "[红包]".into(),
        "" => String::new(),
        other => format!("[{}]", other),
    }
}

fn local_dt(ts: i64) -> chrono::DateTime<Local> {
    Local.timestamp_opt(ts, 0).single().unwrap_or_else(Local::now)
}

fn sender_display(
    db: &WeChatDb,
    m: &MessageRow,
    target: Option<&TargetInfo>,
    member_names: &HashMap<String, String>,
    nicks: &HashMap<String, String>,
    self_wxid: &str,
    self_display: &str,
) -> String {
    let su = m.sender_username.trim();
    if su.is_empty() {
        return "群成员".into();
    }
    if !self_wxid.is_empty() && su == self_wxid {
        return if self_display.is_empty() { "我".into() } else { self_display.to_string() };
    }
    if let Some(t) = target {
        if t.is_group {
            if let Some(name) = member_names.get(su) {
                return name.clone();
            }
        }
    }
    if let Some(n) = nicks.get(su) {
        if !n.is_empty() {
            return n.clone();
        }
    }
    let name = db.get_nickname(su);
    if !name.is_empty() && !name.starts_with("wxid_") {
        return name;
    }
    su.to_string()
}

fn format_messages_lines(
    db: &WeChatDb,
    target: &TargetInfo,
    msgs: Vec<MessageRow>,
    self_wxid: &str,
    member_names: &HashMap<String, String>,
    with_date: bool,
    max_line_chars: usize,
) -> Vec<String> {
    let mut msgs = msgs;
    msgs.retain(|m| m.msg_type != "系统消息" && m.msg_type != "音视频通话");
    msgs.sort_by(|a, b| a.sort_seq.cmp(&b.sort_seq).then(a.local_id.cmp(&b.local_id)));
    let nicks = db.nickname_map();
    let self_display = if self_wxid.is_empty() { "" } else { "" };
    let mut lines = Vec::new();
    for m in msgs {
        let text = message_display_text(&m);
        let one_line = Regex::new(r"\s+").unwrap().replace_all(&text, " ").trim().to_string();
        if one_line.is_empty() {
            continue;
        }
        let is_self = !self_wxid.is_empty() && m.sender_username == self_wxid;
        let speaker = if is_self {
            "我".to_string()
        } else if target.is_group {
            sender_display(db, &m, Some(target), member_names, &nicks, self_wxid, self_display)
        } else {
            "对方".to_string()
        };
        let dt = local_dt(m.create_time);
        let ts = if with_date {
            if dt.year() == Local::now().year() {
                dt.format("%m-%d %H:%M").to_string()
            } else {
                dt.format("%Y-%m-%d %H:%M").to_string()
            }
        } else {
            dt.format("%H:%M").to_string()
        };
        let one_line = if one_line.chars().count() > max_line_chars {
            format!("{}…", one_line.chars().take(max_line_chars).collect::<String>())
        } else {
            one_line
        };
        lines.push(format!("[{}] {}: {}", ts, speaker, one_line));
    }
    lines
}

fn clip_lines_tail(lines: &[String], max_chars: usize) -> Vec<String> {
    let max_chars = max_chars.max(1);
    let mut kept: Vec<String> = Vec::new();
    let mut total = 0usize;
    for line in lines.iter().rev() {
        let add = line.chars().count() + 1;
        if total + add > max_chars {
            if kept.is_empty() {
                let chars: Vec<char> = line.chars().collect();
                let start = chars.len().saturating_sub(max_chars);
                kept.push(chars[start..].iter().collect());
            }
            break;
        }
        kept.push(line.clone());
        total += add;
    }
    kept.reverse();
    kept
}

pub fn build_chat_context(
    db: &WeChatDb,
    username: &str,
    target: Option<&TargetInfo>,
    before_sort_seq: i64,
    max_count: usize,
    max_chars: usize,
    with_date: bool,
) -> String {
    if db.db_files.is_empty() || username.is_empty() {
        return String::new();
    }
    let mut raw = match db.get_messages(username, max_count + 20, 0) {
        Ok(v) => v,
        Err(_) => return String::new(),
    };
    if before_sort_seq > 0 {
        raw.retain(|m| m.sort_seq < before_sort_seq);
    }
    raw.sort_by_key(|m| m.sort_seq);
    if raw.len() > max_count {
        raw = raw[raw.len() - max_count..].to_vec();
    }
    let is_group = username.ends_with("@chatroom")
        || target.map(|t| t.is_group).unwrap_or(false);
    let target_info = target.cloned().unwrap_or(TargetInfo {
        username: username.to_string(),
        canonical: username.to_string(),
        display_name: username.to_string(),
        send_name: username.to_string(),
        is_group,
    });
    let self_wxid = db.wxid.clone();
    let member_names = if target_info.is_group {
        load_group_member_names(db, &target_info)
    } else {
        HashMap::new()
    };
    let lines = format_messages_lines(db, &target_info, raw, &self_wxid, &member_names, with_date, 200);
    let kept = clip_lines_tail(&lines, max_chars);
    if kept.is_empty() {
        return String::new();
    }
    format!(
        "【最近真实聊天记录（按时间从旧到新，仅供理解上下文，不要逐条复述）】\n{}",
        kept.join("\n")
    )
}

pub fn build_context_from_config(
    db: &WeChatDb,
    cfg: &Value,
    username: &str,
    target: Option<&TargetInfo>,
    before_sort_seq: i64,
) -> String {
    let count = crate::util::safe_int(cfg.get("context_history_count"), 20, Some(5), Some(100)) as usize;
    let chars = crate::util::safe_int(cfg.get("context_history_max_chars"), 3000, Some(500), Some(10000)) as usize;
    build_chat_context(db, username, target, before_sort_seq, count, chars, false)
}

const RANGE_DAYS: &[(&str, &str, i64)] = &[
    ("1m", "近1个月", 30),
    ("3m", "近3个月", 90),
    ("6m", "近半年", 180),
    ("1y", "近1年", 365),
    ("2y", "近2年", 730),
    ("3y", "近3年", 1095),
    ("4y", "近4年", 1460),
    ("5y", "近5年", 1825),
];

pub fn normalize_chat_analyze_range(value: &str) -> String {
    let raw = value.trim();
    for (k, label, _) in RANGE_DAYS {
        if raw == *k || raw == *label {
            return (*k).to_string();
        }
    }
    "1y".to_string()
}

pub fn collect_chat_lines_by_range(
    db: &WeChatDb,
    target: &TargetInfo,
    range_key: &str,
    max_messages: usize,
) -> Vec<String> {
    let key = normalize_chat_analyze_range(range_key);
    let days = RANGE_DAYS.iter().find(|(k, _, _)| *k == key).map(|(_, _, d)| *d).unwrap_or(365);
    let now = crate::util::now_unix_i64();
    let since_ts = now - days * 86400;
    let raw = db.get_messages(&target.username, max_messages, 0).unwrap_or_default();
    let kept: Vec<MessageRow> = raw
        .into_iter()
        .filter(|m| m.create_time == 0 || m.create_time >= since_ts)
        .collect();
    let self_wxid = db.wxid.clone();
    let member_names = load_group_member_names(db, target);
    format_messages_lines(db, target, kept, &self_wxid, &member_names, true, 100000)
}

pub fn build_chat_transcript(db: &WeChatDb, target: &TargetInfo, limit: usize, max_chars: usize) -> String {
    let raw = db.get_messages(&target.username, limit, 0).unwrap_or_default();
    let self_wxid = db.wxid.clone();
    let member_names = load_group_member_names(db, target);
    let lines = format_messages_lines(db, target, raw, &self_wxid, &member_names, true, 100000);
    clip_lines_tail(&lines, max_chars).join("\n")
}

// ---------------------------------------------------------------------------
// Prompt assembly & AI reply
// ---------------------------------------------------------------------------

pub struct PreparedPrompt {
    pub system_prompt: String,
    pub meta: PromptMeta,
    pub skills_block: String,
    pub loaded_skills: Vec<String>,
    pub missing_skills: Vec<String>,
    pub kb_result: Option<Value>,
    pub kb_block: String,
    pub custom_block: String,
    pub custom_meta: CustomReplyMeta,
}

pub fn load_chat_profiles(cfg: &Value) -> (Map<String, Value>, Map<String, Value>) {
    let kb = knowledge::manager();
    let mut contact_map = kb.list_contact_profiles();
    let self_map = kb.list_self_profiles();

    if let Some(fp) = cfg.get("friend_personas").and_then(|v| v.as_object()) {
        for (name, persona) in fp {
            let p = persona.as_str().unwrap_or("").trim();
            if p.is_empty() {
                continue;
            }
            let entry = contact_map.entry(name.clone()).or_insert_with(|| json!({}));
            if entry.get("persona").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
                entry["persona"] = json!(p);
                if entry.get("content").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
                    entry["content"] = json!(p);
                }
            }
        }
    }
    if let Some(fs) = cfg.get("friend_skills").and_then(|v| v.as_object()) {
        for (name, names) in fs {
            let entry = contact_map.entry(name.clone()).or_insert_with(|| json!({}));
            let has_skills = entry
                .get("skills")
                .and_then(|v| v.as_array())
                .map(|a| !a.is_empty())
                .unwrap_or(false);
            if !has_skills {
                entry["skills"] = names.clone();
            }
        }
    }
    for (_, prof) in contact_map.iter_mut() {
        *prof = prompts::sanitize_contact_profile(Some(prof));
    }
    (contact_map, self_map)
}

pub fn custom_rules_from_kb() -> Value {
    let map = knowledge::manager().list_custom_replies();
    Value::Object(map)
}

pub fn lookup_target(cfg: &Value, sender: &str) -> Value {
    prompts::lookup_target_config(cfg, sender)
}

pub fn prepare_prompt(
    cfg: &Value,
    sender: &str,
    message: &str,
    history_text: &str,
) -> PreparedPrompt {
    let now_time = Local::now().format("%H:%M").to_string();
    let (contact_map, self_map) = load_chat_profiles(cfg);
    let target_config = lookup_target(cfg, sender);
    let (mut system_prompt, meta) = prompts::build_chat_prompt(
        cfg,
        sender,
        &now_time,
        &contact_map,
        &self_map,
        Some(&target_config),
    );
    let (skills_block, loaded_skills, missing_skills) =
        skills::build_skills_prompt_for_names(cfg, sender, &meta.skills);
    if !skills_block.is_empty() {
        system_prompt.push('\n');
        system_prompt.push_str(&skills_block);
    }
    let kb_cfg = cfg
        .get("knowledge_base")
        .cloned()
        .unwrap_or_else(config::default_knowledge_base);
    let kb_enabled = kb_cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let (kb_result, kb_block) = if kb_enabled {
        let res = knowledge::retrieve_for_query(message, &kb_cfg, sender);
        let block = knowledge::build_kb_prompt_block(&res);
        (Some(res), block)
    } else {
        (None, String::new())
    };
    if !kb_block.is_empty() {
        system_prompt.push_str(&kb_block);
    }
    if !history_text.trim().is_empty() {
        system_prompt.push('\n');
        system_prompt.push_str(history_text.trim());
    }
    let rules = custom_rules_from_kb();
    let (custom_block, custom_meta) = prompts::build_custom_reply_prompt(
        &rules,
        message,
        sender,
        history_text,
        Some(&target_config),
    );
    if !custom_block.is_empty() {
        system_prompt.push('\n');
        system_prompt.push_str(&custom_block);
    }
    let stickers_block = crate::stickers::build_prompt_block(cfg);
    if !stickers_block.is_empty() {
        system_prompt.push('\n');
        system_prompt.push_str(&stickers_block);
    }
    PreparedPrompt {
        system_prompt,
        meta,
        skills_block,
        loaded_skills,
        missing_skills,
        kb_result,
        kb_block,
        custom_block,
        custom_meta,
    }
}

/// Parsed AI reply: visible text plus an optional sticker tag requested by the model.
#[derive(Clone, Debug)]
pub struct AiReply {
    pub text: String,
    pub sticker_tag: Option<String>,
}

pub const MAX_REPLY_SEGMENTS: usize = 3;

/// Split an AI reply into multiple short WeChat messages by line breaks.
/// The model decides per turn whether to reply in one line or several lines;
/// list markers and wrapping quotes are stripped defensively.
pub fn split_reply_segments(text: &str, max_segments: usize) -> Vec<String> {
    let marker = Regex::new(r"^\s*(?:[-*•·]+|\d+\s*[.、)）]|[（(]\d+[)）])\s*").unwrap();
    let mut parts: Vec<String> = Vec::new();
    for raw in text.replace("\r\n", "\n").replace('\r', "\n").split('\n') {
        let mut line = raw.trim().to_string();
        if line.is_empty() {
            continue;
        }
        line = marker.replace(&line, "").to_string();
        line = line
            .trim()
            .trim_matches(|c| c == '"' || c == '“' || c == '”' || c == '\'')
            .trim()
            .to_string();
        if line.is_empty() {
            continue;
        }
        parts.push(line);
    }
    if parts.is_empty() {
        return parts;
    }
    let max = max_segments.max(1);
    if parts.len() > max {
        let keep = max - 1;
        let tail = parts[keep..].join(" ");
        parts.truncate(keep);
        parts.push(tail);
    }
    parts
}

/// Generate an AI reply using an already prepared prompt. Images are data URLs.
pub async fn generate_ai_reply_with_prepared(
    cfg: &Value,
    prepared: &PreparedPrompt,
    message: &str,
    images: &[(String, String)],
) -> Result<AiReply, ai::AiError> {
    let has_images = images.iter().any(|(url, _)| !url.is_empty());
    let user_content = if has_images {
        media::build_multimodal_user_content(message, images)
    } else {
        json!(message)
    };
    let timeout = if has_images { 25 } else { 12 };
    let to_reply = |content: String| -> AiReply {
        let cleaned = prompts::clean_ai_reply(&content);
        let (text, sticker_tag) = crate::stickers::parse_reply_marker(&cleaned);
        AiReply { text, sticker_tag }
    };
    match ai::chat_with_config(cfg, &prepared.system_prompt, user_content.clone(), timeout).await {
        Ok(content) => Ok(to_reply(content)),
        Err(err) => {
            // Retry once as plain text when the model rejects images (400/422).
            if has_images && matches!(err.status, Some(400) | Some(422)) && !message.trim().is_empty() {
                match ai::chat_text_with_config(cfg, &prepared.system_prompt, message, 12).await {
                    Ok(content) => Ok(to_reply(content)),
                    Err(e2) => Err(e2),
                }
            } else {
                Err(err)
            }
        }
    }
}

/// Generate an AI reply using full prompt assembly. Images are data URLs.
pub async fn generate_ai_reply(
    cfg: &Value,
    sender: &str,
    message: &str,
    images: &[(String, String)],
    history_text: &str,
) -> Result<AiReply, ai::AiError> {
    let prepared = prepare_prompt(cfg, sender, message, history_text);
    generate_ai_reply_with_prepared(cfg, &prepared, message, images).await
}

/// Base prompt without skills/KB/custom replies (used by proactive generation).
pub fn build_base_prompt_for(cfg: &Value, sender: &str) -> String {
    let now_time = Local::now().format("%H:%M").to_string();
    let (contact_map, self_map) = load_chat_profiles(cfg);
    let (system_prompt, _) = prompts::build_chat_prompt(
        cfg,
        sender,
        &now_time,
        &contact_map,
        &self_map,
        None,
    );
    system_prompt
}

#[allow(dead_code)]
fn _unused(_: &Value) -> Vec<String> {
    json_string_list(&Value::Null, "")
}

#[allow(dead_code)]
fn _time_parts() -> (u32, u32) {
    let now = Local::now();
    (now.hour(), now.minute())
}
