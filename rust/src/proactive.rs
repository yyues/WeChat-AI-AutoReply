//! Proactive chat engine helpers: config normalization, hard gates, draft risk
//! control, prompt building, and runtime state/draft/command files.

use crate::paths;
use crate::util::{
    json_str, read_json_file, round_to, safe_float, safe_int, truncate_chars, write_json_atomic,
    write_text_atomic,
};
use chrono::{Datelike, Local, TimeZone, Timelike};
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub const STAGES: [&str; 4] = ["初识破冰", "熟悉升温", "暧昧试探", "冷却观察"];
pub const DEFAULT_AVOID_WORDS: [&str; 6] = ["在吗", "在干嘛", "在么", "吃了吗", "睡了吗", "想你了"];
pub const DRAFT_TTL_SECONDS: f64 = 24.0 * 3600.0;
pub const DRAFT_KEEP_LIMIT: usize = 60;
pub const MAX_DRAFT_CHARS: usize = 100;
pub const MAX_RISK_CHARS: usize = 110;

pub fn stage_goals() -> Value {
    json!({
        "初识破冰": "轻松建立熟悉感，围绕对方刚提过的兴趣或小事，一次只聊一个点，不急于拉近关系",
        "熟悉升温": "自然延续共同话题，适度分享自己的日常和感受，让对话有来有回",
        "暧昧试探": "语气可以轻松亲密一点，带一点「想起你」的细节，但不越界、不油腻",
        "冷却观察": "对方最近回应偏冷，只做随手的小分享，不追问近况、不索取回复",
    })
}

pub fn default_contact_plan() -> Value {
    json!({
        "enabled": true,
        "stage": "初识破冰",
        "daily_max": 1,
        "min_gap_hours": 20.0,
        "recontact_hours": 72.0,
        "max_unanswered": 2,
        "cooldown_hours": 72.0,
        "active_window": ["09:30", "21:30"],
        "cautions": "",
        "goal": "",
        "avoid_words": [],
    })
}

pub fn default_proactive_config() -> Value {
    json!({
        "enabled": false,
        "check_interval_seconds": 20.0,
        "quiet_hours": ["23:00", "08:00"],
        "contacts": {},
    })
}

fn norm_hhmm(value: Option<&Value>, default: &str) -> String {
    let text = match value {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(v) => v.to_string().trim().to_string(),
        None => String::new(),
    };
    let re = Regex::new(r"^(\d{1,2})[:：](\d{2})$").unwrap();
    if let Some(caps) = re.captures(&text) {
        let hour: u32 = caps.get(1).unwrap().as_str().parse().unwrap_or(99);
        let minute: u32 = caps.get(2).unwrap().as_str().parse().unwrap_or(99);
        if hour <= 23 && minute <= 59 {
            return format!("{:02}:{:02}", hour, minute);
        }
    }
    default.to_string()
}

fn norm_window(raw: Option<&Value>, default: [&str; 2]) -> Value {
    if let Some(Value::Array(arr)) = raw {
        if arr.len() >= 2 {
            let start = norm_hhmm(arr.first(), default[0]);
            let end = norm_hhmm(arr.get(1), default[1]);
            return json!([start, end]);
        }
    }
    json!([default[0], default[1]])
}

pub fn normalize_contact_plan(raw: Option<&Value>) -> Value {
    let mut out = default_contact_plan();
    if let Some(obj) = raw.and_then(|v| v.as_object()) {
        for (k, v) in obj {
            if out.get(k).is_some() && !v.is_null() {
                out[k] = v.clone();
            }
        }
    }
    out["enabled"] = json!(out.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true));
    let stage = out.get("stage").and_then(|v| v.as_str()).unwrap_or("");
    out["stage"] = json!(if STAGES.contains(&stage) { stage } else { STAGES[0] });
    out["daily_max"] = json!(safe_int(out.get("daily_max"), 1, Some(1), Some(3)));
    out["min_gap_hours"] = json!(round_to(safe_float(out.get("min_gap_hours"), 20.0, Some(1.0), Some(240.0)), 1));
    out["recontact_hours"] = json!(round_to(safe_float(out.get("recontact_hours"), 72.0, Some(12.0), Some(720.0)), 1));
    out["max_unanswered"] = json!(safe_int(out.get("max_unanswered"), 2, Some(1), Some(5)));
    out["cooldown_hours"] = json!(round_to(safe_float(out.get("cooldown_hours"), 72.0, Some(12.0), Some(720.0)), 1));
    out["active_window"] = norm_window(out.get("active_window"), ["09:30", "21:30"]);
    let cautions = out.get("cautions").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    out["cautions"] = json!(truncate_chars(&cautions, 300));
    let goal = out.get("goal").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    out["goal"] = json!(truncate_chars(&goal, 120));
    let mut words = Vec::new();
    if let Some(Value::Array(arr)) = out.get("avoid_words") {
        for item in arr {
            if let Some(s) = item.as_str() {
                let w = s.trim();
                if !w.is_empty() {
                    words.push(w.to_string());
                    if words.len() >= 30 {
                        break;
                    }
                }
            }
        }
    }
    out["avoid_words"] = json!(words);
    out
}

fn normalize_legacy_proactive_config_value(raw: Option<&Value>) -> Value {
    let mut out = default_proactive_config();
    if let Some(obj) = raw.and_then(|v| v.as_object()) {
        if let Some(v) = obj.get("enabled").filter(|v| !v.is_null()) {
            out["enabled"] = json!(v.as_bool().unwrap_or(false));
        }
        if let Some(v) = obj.get("check_interval_seconds").filter(|v| !v.is_null()) {
            out["check_interval_seconds"] =
                json!(round_to(safe_float(Some(v), 20.0, Some(5.0), Some(300.0)), 1));
        }
        if let Some(v) = obj.get("quiet_hours").filter(|v| !v.is_null()) {
            out["quiet_hours"] = norm_window(Some(v), ["23:00", "08:00"]);
        }
        let mut contacts = Map::new();
        if let Some(map) = obj.get("contacts").and_then(|v| v.as_object()) {
            for (k, v) in map {
                let key = k.trim();
                if !key.is_empty() {
                    contacts.insert(key.to_string(), normalize_contact_plan(Some(v)));
                }
            }
        }
        out["contacts"] = Value::Object(contacts);
    }
    out
}

// ---------------------------------------------------------------------------
// Markdown configuration (`proactive/settings.md` + `proactive/contacts/*.md`)
// ---------------------------------------------------------------------------

fn normalize_md_key(key: &str) -> String {
    key.chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '*' | '`' | '"' | '\'' | '#' | '：' | ':'))
        .collect::<String>()
        .to_lowercase()
}

fn contact_field_for_key(key: &str) -> Option<&'static str> {
    match normalize_md_key(key).as_str() {
        "联系人" | "备注名" | "姓名" | "微信备注名" | "联系人备注名" | "name" | "contact" => Some("name"),
        "启用" | "是否启用" | "开关" | "主动开关" | "enabled" => Some("enabled"),
        "关系阶段" | "阶段" | "stage" => Some("stage"),
        "每日最多主动" | "每日最多" | "每日上限" | "每天最多" | "每天最多主动" | "日上限" | "dailymax" => {
            Some("daily_max")
        }
        "最短间隔小时" | "最短间隔" | "最小间隔小时" | "最小间隔" | "mingaphours" => Some("min_gap_hours"),
        "等待回复重开小时" | "等待回复重开" | "超时重开小时" | "重开间隔小时" | "recontacthours" => {
            Some("recontact_hours")
        }
        "连续未回上限" | "连续未回" | "未回上限" | "maxunanswered" => Some("max_unanswered"),
        "冷却时长小时" | "冷却时长" | "冷却小时" | "cooldownhours" => Some("cooldown_hours"),
        "活跃时段" | "活跃时间" | "允许时段" | "activewindow" => Some("active_window"),
        "回避词" | "禁用词" | "避免词" | "忌讳词" | "avoidwords" => Some("avoid_words"),
        "目标" | "这次的目标" | "本轮目标" | "聊天目标" | "goal" => Some("goal"),
        "注意事项" | "注意" | "提醒" | "禁忌" | "雷区" | "cautions" => Some("cautions"),
        _ => None,
    }
}

fn settings_field_for_key(key: &str) -> Option<&'static str> {
    match normalize_md_key(key).as_str() {
        "总开关" | "启用" | "开关" | "enabled" => Some("enabled"),
        "检查间隔秒" | "检查间隔" | "轮询间隔秒" | "轮询间隔" | "checkintervalseconds" => {
            Some("check_interval_seconds")
        }
        "免打扰时段" | "免打扰" | "免打扰时间" | "quiet_hours" | "quiethours" => Some("quiet_hours"),
        _ => None,
    }
}

fn strip_md_list_marker(line: &str) -> &str {
    let mut s = line.trim();
    loop {
        if let Some(rest) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = rest.trim_start();
            continue;
        }
        let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let rest = &s[digits.len()..];
            if let Some(r) = rest
                .strip_prefix('.')
                .or_else(|| rest.strip_prefix('、'))
                .or_else(|| rest.strip_prefix(')'))
                .or_else(|| rest.strip_prefix('）'))
            {
                s = r.trim_start();
                continue;
            }
        }
        break;
    }
    s
}

fn parse_bool_text(value: &str) -> Option<bool> {
    match value.trim().trim_matches(|c| c == '"' || c == '`' || c == '“' || c == '”').to_lowercase().as_str() {
        "true" | "yes" | "on" | "1" | "是" | "开" | "开启" | "启用" | "√" | "✅" => Some(true),
        "false" | "no" | "off" | "0" | "否" | "关" | "关闭" | "停用" | "禁用" | "×" | "❌" => Some(false),
        _ => None,
    }
}

fn first_number(text: &str) -> Option<f64> {
    let mut buf = String::new();
    let mut started = false;
    for ch in text.chars() {
        if ch.is_ascii_digit() || (ch == '.' && started) {
            buf.push(ch);
            started = true;
        } else if started {
            break;
        }
    }
    if buf.is_empty() {
        None
    } else {
        buf.parse::<f64>().ok()
    }
}

fn parse_window_text(text: &str) -> Option<Vec<String>> {
    let re = Regex::new(r"(\d{1,2})[:：](\d{2})").unwrap();
    let times: Vec<String> = re
        .captures_iter(text)
        .filter_map(|caps| {
            let h: u32 = caps.get(1).unwrap().as_str().parse().ok()?;
            let m: u32 = caps.get(2).unwrap().as_str().parse().ok()?;
            if h <= 23 && m <= 59 {
                Some(format!("{:02}:{:02}", h, m))
            } else {
                None
            }
        })
        .collect();
    if times.len() >= 2 {
        Some(vec![times[0].clone(), times[1].clone()])
    } else {
        None
    }
}

fn parse_words_text(text: &str) -> Vec<String> {
    let clean = text.replace("**", "").replace("__", "").replace('`', "");
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for part in clean.split(|c: char| {
        c == '、' || c == ',' || c == '，' || c == ';' || c == '；' || c == '|' || c == '\n' || c.is_whitespace()
    }) {
        let w = part
            .trim()
            .trim_matches(|c| c == '"' || c == '\'' || c == '“' || c == '”' || c == '「' || c == '」')
            .trim();
        if !w.is_empty() && seen.insert(w.to_string()) {
            out.push(w.to_string());
        }
    }
    out
}

fn apply_contact_kv(
    raw_line: &str,
    fields: &mut Map<String, Value>,
    explicit_name: &mut String,
    target: &mut Option<&'static str>,
) -> bool {
    let clean = raw_line.trim().replace("**", "").replace("__", "");
    let Some((key, value)) = clean.split_once(':').or_else(|| clean.split_once('：')) else {
        return false;
    };
    let key = strip_md_list_marker(key).trim();
    let Some(field) = contact_field_for_key(key) else {
        return false;
    };
    let value = value
        .trim()
        .trim_matches(|c| c == '"' || c == '`' || c == '“' || c == '”' || c == '\'')
        .trim();
    if field == "name" {
        if !value.is_empty() {
            *explicit_name = value.to_string();
        }
        return true;
    }
    if value.is_empty() {
        if matches!(field, "goal" | "cautions" | "avoid_words" | "stage" | "active_window") {
            *target = Some(field);
        }
        return true;
    }
    match field {
        "enabled" => {
            if let Some(b) = parse_bool_text(value) {
                fields.insert(field.to_string(), json!(b));
            }
        }
        "active_window" => {
            if let Some(win) = parse_window_text(value) {
                fields.insert(field.to_string(), json!(win));
            }
        }
        "avoid_words" => {
            fields.insert(field.to_string(), json!(parse_words_text(value)));
        }
        "daily_max" | "max_unanswered" => {
            if let Some(n) = first_number(value) {
                fields.insert(field.to_string(), json!(n as i64));
            }
        }
        "min_gap_hours" | "recontact_hours" | "cooldown_hours" => {
            if let Some(n) = first_number(value) {
                fields.insert(field.to_string(), json!(n));
            }
        }
        _ => {
            fields.insert(field.to_string(), json!(value));
        }
    }
    *target = None;
    true
}

/// Parse one contact markdown document into `(name, raw_plan_fields)`.
/// The filename stem is used as the contact name unless the file declares `联系人`/`备注名`.
pub fn parse_contact_markdown(fallback_name: &str, text: &str) -> (String, Value) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    let mut fields: Map<String, Value> = Map::new();
    let mut sections: HashMap<&'static str, Vec<String>> = HashMap::new();
    let mut explicit_name = String::new();
    let mut target: Option<&'static str> = None;

    let mut frontmatter_end: Option<usize> = None;
    if let Some(first) = lines.iter().position(|l| !l.trim().is_empty()) {
        if lines[first].trim() == "---" {
            if let Some(rel) = lines[first + 1..]
                .iter()
                .position(|l| matches!(l.trim(), "---" | "..."))
            {
                let end = first + 1 + rel;
                for line in &lines[first + 1..end] {
                    apply_contact_kv(line, &mut fields, &mut explicit_name, &mut target);
                }
                frontmatter_end = Some(end);
            }
        }
    }

    let body_start = frontmatter_end.map(|e| e + 1).unwrap_or(0);
    for line in &lines[body_start.min(lines.len())..] {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('#') {
            let level = trimmed.chars().take_while(|c| *c == '#').count();
            let title = trimmed[level..].trim();
            target = if level >= 2 { contact_field_for_key(title) } else { None };
            continue;
        }
        if apply_contact_kv(trimmed, &mut fields, &mut explicit_name, &mut target) {
            continue;
        }
        if let Some(field) = target {
            let content = strip_md_list_marker(trimmed).trim();
            if !content.is_empty() {
                sections.entry(field).or_default().push(content.to_string());
            }
        }
    }

    for (field, lines) in sections {
        let text = lines.join("\n").trim().to_string();
        if text.is_empty() {
            continue;
        }
        match field {
            "avoid_words" => {
                let mut words: Vec<String> = fields
                    .get("avoid_words")
                    .and_then(|v| v.as_array())
                    .map(|a| a.iter().filter_map(|v| v.as_str().map(|s| s.to_string())).collect())
                    .unwrap_or_default();
                words.extend(parse_words_text(&text));
                let mut seen = HashSet::new();
                words.retain(|w| seen.insert(w.clone()));
                fields.insert("avoid_words".into(), json!(words));
            }
            "enabled" => {
                if let Some(b) = parse_bool_text(&text) {
                    fields.insert("enabled".into(), json!(b));
                }
            }
            _ => {
                let empty = fields
                    .get(field)
                    .map(|v| match v {
                        Value::String(s) => s.trim().is_empty(),
                        Value::Null => true,
                        _ => false,
                    })
                    .unwrap_or(true);
                if empty {
                    fields.insert(field.to_string(), json!(text));
                }
            }
        }
    }

    let name = if explicit_name.trim().is_empty() {
        fallback_name.trim().to_string()
    } else {
        explicit_name.trim().to_string()
    };
    (name, Value::Object(fields))
}

fn format_num(value: f64) -> String {
    if (value.fract()).abs() < 1e-9 {
        format!("{}", value as i64)
    } else {
        format!("{:.1}", value)
    }
}

/// Render one contact plan as a human/AI-friendly markdown file.
pub fn render_contact_markdown(name: &str, plan: &Value) -> String {
    let p = normalize_contact_plan(Some(plan));
    let enabled = p.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true);
    let stage = p.get("stage").and_then(|v| v.as_str()).unwrap_or(STAGES[0]);
    let daily_max = p.get("daily_max").and_then(|v| v.as_i64()).unwrap_or(1);
    let min_gap = p.get("min_gap_hours").and_then(|v| v.as_f64()).unwrap_or(20.0);
    let recontact = p.get("recontact_hours").and_then(|v| v.as_f64()).unwrap_or(72.0);
    let max_unanswered = p.get("max_unanswered").and_then(|v| v.as_i64()).unwrap_or(2);
    let cooldown = p.get("cooldown_hours").and_then(|v| v.as_f64()).unwrap_or(72.0);
    let window = p
        .get("active_window")
        .and_then(|v| v.as_array())
        .map(|a| {
            format!(
                "{}-{}",
                a.first().and_then(|v| v.as_str()).unwrap_or("09:30"),
                a.get(1).and_then(|v| v.as_str()).unwrap_or("21:30")
            )
        })
        .unwrap_or_else(|| "09:30-21:30".to_string());
    let words = p
        .get("avoid_words")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join("、"))
        .unwrap_or_default();
    let goal = p.get("goal").and_then(|v| v.as_str()).unwrap_or("").trim();
    let cautions = p.get("cautions").and_then(|v| v.as_str()).unwrap_or("").trim();
    format!(
        "# {name}\n\n- 联系人: {name}\n- 启用: {enabled}\n- 关系阶段: {stage}\n- 每日最多主动: {daily_max}\n- 最短间隔小时: {min_gap}\n- 等待回复重开小时: {recontact}\n- 连续未回上限: {max_unanswered}\n- 冷却时长小时: {cooldown}\n- 活跃时段: {window}\n- 回避词: {words}\n\n## 目标\n{goal}\n\n## 注意事项\n{cautions}\n",
        name = name.trim(),
        enabled = enabled,
        stage = stage,
        daily_max = daily_max,
        min_gap = format_num(min_gap),
        recontact = format_num(recontact),
        max_unanswered = max_unanswered,
        cooldown = format_num(cooldown),
        window = window,
        words = words,
        goal = goal,
        cautions = cautions,
    )
}

/// Parse `proactive/settings.md` into normalized-key values.
pub fn parse_settings_markdown(text: &str) -> Map<String, Value> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = Map::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || matches!(trimmed, "---" | "...") {
            continue;
        }
        let clean = trimmed.replace("**", "").replace("__", "");
        let Some((key, value)) = clean.split_once(':').or_else(|| clean.split_once('：')) else {
            continue;
        };
        let key = strip_md_list_marker(key).trim();
        let Some(field) = settings_field_for_key(key) else {
            continue;
        };
        let value = value
            .trim()
            .trim_matches(|c| c == '"' || c == '`' || c == '“' || c == '”' || c == '\'')
            .trim();
        if value.is_empty() {
            continue;
        }
        match field {
            "enabled" => {
                if let Some(b) = parse_bool_text(value) {
                    out.insert("enabled".into(), json!(b));
                }
            }
            "check_interval_seconds" => {
                if let Some(n) = first_number(value) {
                    out.insert("check_interval_seconds".into(), json!(n));
                }
            }
            "quiet_hours" => {
                if let Some(win) = parse_window_text(value) {
                    out.insert("quiet_hours".into(), json!(win));
                }
            }
            _ => {}
        }
    }
    out
}

pub fn render_settings_markdown(pro: &Value) -> String {
    let enabled = pro.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    let interval = pro.get("check_interval_seconds").and_then(|v| v.as_f64()).unwrap_or(20.0);
    let quiet = pro.get("quiet_hours").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let start = quiet.first().and_then(|v| v.as_str()).unwrap_or("23:00");
    let end = quiet.get(1).and_then(|v| v.as_str()).unwrap_or("08:00");
    format!(
        "# 主动聊天设置\n\n- 总开关: {enabled}\n- 检查间隔秒: {interval}\n- 免打扰时段: {start}-{end}\n",
        enabled = enabled,
        interval = format_num(interval),
        start = start,
        end = end,
    )
}

fn load_md_contacts() -> Option<Map<String, Value>> {
    let dir = paths::proactive_contacts_dir();
    if !dir.is_dir() {
        return None;
    }
    let rd = fs::read_dir(&dir).ok()?;
    let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    files.sort();
    let mut out = Map::new();
    for path in files {
        if !path.is_file() {
            continue;
        }
        let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if fname.starts_with('.') {
            continue;
        }
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        if ext != "md" && ext != "markdown" {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        let (name, raw_plan) = parse_contact_markdown(stem, &text);
        if name.is_empty() {
            continue;
        }
        out.insert(name, normalize_contact_plan(Some(&raw_plan)));
    }
    Some(out)
}

fn sanitize_contact_file_stem(name: &str) -> String {
    let mut out: String = name
        .trim()
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    out = out.trim().trim_end_matches('.').trim().to_string();
    if out.is_empty() {
        out = "contact".to_string();
    }
    if out.chars().count() > 60 {
        out = out.chars().take(60).collect();
    }
    out
}

fn contact_file_path(name: &str) -> PathBuf {
    paths::proactive_contacts_dir().join(format!("{}.md", sanitize_contact_file_stem(name)))
}

fn find_contact_files_by_name(name: &str) -> Vec<PathBuf> {
    let dir = paths::proactive_contacts_dir();
    let Ok(rd) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in rd.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let ext = p.extension().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
        if ext != "md" && ext != "markdown" {
            continue;
        }
        let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("");
        if stem == name {
            out.push(p.clone());
            continue;
        }
        if let Ok(text) = fs::read_to_string(&p) {
            let (parsed_name, _) = parse_contact_markdown(stem, &text);
            if parsed_name == name {
                out.push(p);
            }
        }
    }
    out
}

pub fn materialize_contacts_from(legacy: Option<&Value>) -> Result<(), String> {
    let dir = paths::proactive_contacts_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let legacy_eff = normalize_legacy_proactive_config_value(legacy);
    if let Some(contacts) = legacy_eff.get("contacts").and_then(|v| v.as_object()) {
        for (name, plan) in contacts {
            let path = contact_file_path(name);
            if !path.exists() {
                let md = render_contact_markdown(name, plan);
                write_text_atomic(&path, &md)?;
            }
        }
    }
    Ok(())
}

pub fn save_contact_md(name: &str, plan: &Value, legacy: Option<&Value>) -> Result<(), String> {
    let dir = paths::proactive_contacts_dir();
    if !dir.is_dir() {
        materialize_contacts_from(legacy)?;
    }
    let normalized = normalize_contact_plan(Some(plan));    let md = render_contact_markdown(name, &normalized);
    let new_path = contact_file_path(name);
    for old in find_contact_files_by_name(name) {
        if old != new_path {
            let _ = fs::remove_file(old);
        }
    }
    write_text_atomic(&new_path, &md)
}

pub fn delete_contact_md(name: &str, legacy: Option<&Value>) -> Result<(), String> {
    let dir = paths::proactive_contacts_dir();
    if !dir.is_dir() {
        materialize_contacts_from(legacy)?;
    }
    for path in find_contact_files_by_name(name) {
        fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn save_settings_md(
    legacy: Option<&Value>,
    enabled: Option<bool>,
    quiet_hours: Option<Vec<String>>,
) -> Result<(), String> {
    let mut next = normalize_proactive_config_value(legacy);
    if let Some(e) = enabled {
        next["enabled"] = json!(e);
    }
    if let Some(qh) = quiet_hours {
        next["quiet_hours"] = json!(qh);
    }
    let normalized = normalize_legacy_proactive_config_value(Some(&next));
    let md = render_settings_markdown(&normalized);
    write_text_atomic(&paths::proactive_settings_file(), &md)
}

/// Load the effective proactive config: markdown files are the source of truth,
/// falling back to the legacy `wechat_config_dev.json` `proactive` field when absent.
pub fn normalize_proactive_config_value(raw: Option<&Value>) -> Value {
    let legacy = normalize_legacy_proactive_config_value(raw);
    let mut merged = default_proactive_config();
    match fs::read_to_string(paths::proactive_settings_file()) {
        Ok(text) => {
            for (k, v) in parse_settings_markdown(&text) {
                merged[k] = v;
            }
        }
        Err(_) => {
            for k in ["enabled", "check_interval_seconds", "quiet_hours"] {
                if let Some(v) = legacy.get(k) {
                    merged[k] = v.clone();
                }
            }
        }
    }
    if let Some(contacts) = load_md_contacts() {
        merged["contacts"] = Value::Object(contacts);
    } else if let Some(v) = legacy.get("contacts") {
        merged["contacts"] = v.clone();
    }
    normalize_legacy_proactive_config_value(Some(&merged))
}

fn hhmm_to_min(text: &str, default_min: u32) -> u32 {
    let re = Regex::new(r"^(\d{1,2}):(\d{2})$").unwrap();
    if let Some(caps) = re.captures(text.trim()) {
        let h: u32 = caps.get(1).unwrap().as_str().parse().unwrap_or(99);
        let m: u32 = caps.get(2).unwrap().as_str().parse().unwrap_or(99);
        if h <= 23 && m <= 59 {
            return h * 60 + m;
        }
    }
    default_min
}

pub fn in_time_window(now_min: u32, start_hhmm: &str, end_hhmm: &str) -> bool {
    let start = hhmm_to_min(start_hhmm, 0);
    let end = hhmm_to_min(end_hhmm, 0);
    if start == end {
        return false;
    }
    if start < end {
        now_min >= start && now_min < end
    } else {
        now_min >= start || now_min < end
    }
}

pub struct GateResult {
    pub allowed: bool,
    pub reason: String,
    pub cooldown_until: f64,
}

pub fn evaluate_gate(now_ts: f64, plan: &Value, state: &Value, quiet_hours: &Value) -> GateResult {
    let fail = |reason: &str, cooldown: f64| GateResult {
        allowed: false,
        reason: reason.to_string(),
        cooldown_until: cooldown,
    };
    if !plan.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true) {
        return fail("未启用", 0.0);
    }
    let dt = Local.timestamp_opt(now_ts as i64, 0).single().unwrap_or_else(Local::now);
    let now_min = dt.hour() * 60 + dt.minute();
    let default_quiet = json!(["23:00", "08:00"]);
    let quiet = if quiet_hours.is_array() { quiet_hours } else { &default_quiet };
    let q_start = quiet.get(0).and_then(|v| v.as_str()).unwrap_or("23:00");
    let q_end = quiet.get(1).and_then(|v| v.as_str()).unwrap_or("08:00");
    if in_time_window(now_min, q_start, q_end) {
        return fail("免打扰时段", 0.0);
    }
    let window_default = json!(["09:30", "21:30"]);
    let window = if plan.get("active_window").map(|v| v.is_array()).unwrap_or(false) {
        plan.get("active_window").unwrap()
    } else {
        &window_default
    };
    let w_start = window.get(0).and_then(|v| v.as_str()).unwrap_or("09:30");
    let w_end = window.get(1).and_then(|v| v.as_str()).unwrap_or("21:30");
    if !in_time_window(now_min, w_start, w_end) {
        return fail("不在活跃时段", 0.0);
    }
    let cooldown_until = state.get("cooldown_until").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if cooldown_until > now_ts {
        return GateResult { allowed: false, reason: "冷却中".into(), cooldown_until };
    }
    if state.get("backed_off").and_then(|v| v.as_bool()).unwrap_or(false) {
        return fail("已退让，等待对方回复", 0.0);
    }
    let last_init = state.get("last_initiated_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let unanswered = state.get("unanswered").and_then(|v| v.as_i64()).unwrap_or(0);
    let recontact_hours = plan.get("recontact_hours").and_then(|v| v.as_f64()).unwrap_or(72.0);
    if state.get("awaiting_reply").and_then(|v| v.as_bool()).unwrap_or(false) {
        let max_unanswered = plan.get("max_unanswered").and_then(|v| v.as_i64()).unwrap_or(2);
        if unanswered >= max_unanswered {
            let cooldown_hours = plan.get("cooldown_hours").and_then(|v| v.as_f64()).unwrap_or(72.0);
            return fail("连续未回已达上限", now_ts + cooldown_hours * 3600.0);
        }
        if last_init > 0.0 && (now_ts - last_init) < recontact_hours * 3600.0 {
            return fail("等待对方回复", 0.0);
        }
        return GateResult {
            allowed: true,
            reason: "超时未回后的低压力重新开场".into(),
            cooldown_until: 0.0,
        };
    }
    let today = dt.format("%Y-%m-%d").to_string();
    let sent_today = state
        .get("sent")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|s| s.get("date").and_then(|v| v.as_str()) == Some(today.as_str()))
                .count()
        })
        .unwrap_or(0);
    let daily_max = plan.get("daily_max").and_then(|v| v.as_i64()).unwrap_or(1) as usize;
    if sent_today >= daily_max {
        return fail("今日主动配额已用完", 0.0);
    }
    let min_gap_hours = plan.get("min_gap_hours").and_then(|v| v.as_f64()).unwrap_or(20.0);
    if last_init > 0.0 && (now_ts - last_init) < min_gap_hours * 3600.0 {
        return fail("距上次主动不足最短间隔", 0.0);
    }
    GateResult { allowed: true, reason: "ok".into(), cooldown_until: 0.0 }
}

static THINK_CLOSED: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<think>.*?</think>").unwrap());
static THINK_OPEN: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?is)<think>.*$").unwrap());

pub fn clean_draft_message(text: &str) -> String {
    let mut t = THINK_CLOSED.replace_all(text, "").to_string();
    t = THINK_OPEN.replace_all(&t, "").to_string();
    t = t.trim().to_string();
    t = Regex::new(r"^```[a-zA-Z]*\s*").unwrap().replace(&t, "").to_string();
    t = Regex::new(r"\s*```$").unwrap().replace(&t, "").trim().to_string();
    t = Regex::new(r"^\s*\d+[.、)]\s*").unwrap().replace(&t, "").to_string();
    t = t.replace("**", "").replace("__", "").replace('`', "");
    t = Regex::new(r#"^[“"']+|[”"']+$"#).unwrap().replace_all(&t, "").trim().to_string();
    t = Regex::new(r"\s*\n+\s*").unwrap().replace_all(&t, " ").trim().to_string();
    if t.chars().count() > MAX_DRAFT_CHARS {
        t = format!("{}…", t.chars().take(MAX_DRAFT_CHARS).collect::<String>().trim_end());
    }
    t
}

pub fn check_draft_risk(text: &str, plan: &Value, recent_texts: &[String]) -> String {
    let t = text.trim();
    if t.is_empty() {
        return "草稿为空".into();
    }
    if t.chars().count() > MAX_RISK_CHARS {
        return "草稿过长".into();
    }
    if recent_texts.iter().any(|x| x.trim() == t) {
        return "与最近主动发过的内容重复".into();
    }
    let mut words: Vec<String> = DEFAULT_AVOID_WORDS.iter().map(|s| s.to_string()).collect();
    if let Some(arr) = plan.get("avoid_words").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(w) = item.as_str().filter(|w| !w.is_empty()) {
                words.push(w.to_string());
            }
        }
    }
    let mut hits = Vec::new();
    let mut seen = HashSet::new();
    for w in words {
        if t.contains(&w) && seen.insert(w.clone()) {
            hits.push(w);
        }
    }
    if !hits.is_empty() {
        return format!("命中回避词：{}", hits.join("、"));
    }
    String::new()
}

pub fn parse_draft_decision(raw: &str) -> Option<Value> {
    let mut s = THINK_CLOSED.replace_all(raw, "").to_string();
    s = THINK_OPEN.replace_all(&s, "").to_string();
    s = s.replace("```json", "").replace("```JSON", "").replace("```", "");
    let start = s.find('{')?;
    let end = s.rfind('}')?;
    if end <= start {
        return None;
    }
    let data: Value = serde_json::from_str(&s[start..=end]).ok()?;
    let obj = data.as_object()?;
    let mut should = match obj.get("should_send") {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.trim().to_lowercase().as_str(), "true" | "yes" | "1" | "是" | "发"),
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) != 0,
        _ => false,
    };
    let confidence = round_to(
        safe_float(obj.get("confidence"), 0.0, Some(0.0), Some(1.0)),
        2,
    );
    let reason = truncate_chars(
        obj.get("reason").map(|v| v.as_str().unwrap_or("").trim()).unwrap_or(""),
        80,
    );
    let message_raw = obj.get("message").map(|v| v.as_str().unwrap_or("")).unwrap_or("");
    let message = clean_draft_message(message_raw);
    let hook = truncate_chars(
        obj.get("hook").map(|v| v.as_str().unwrap_or("").trim()).unwrap_or(""),
        40,
    );
    if should && message.is_empty() {
        should = false;
        let reason = if reason.is_empty() { "模型未给出可发送内容".to_string() } else { reason };
        return Some(json!({
            "should_send": false,
            "confidence": confidence,
            "reason": reason,
            "message": message,
            "hook": hook,
        }));
    }
    let reason = if !should && reason.is_empty() { String::new() } else { reason };
    Some(json!({
        "should_send": should,
        "confidence": confidence,
        "reason": reason,
        "message": message,
        "hook": hook,
    }))
}

pub fn format_elapsed(seconds: f64) -> String {
    let sec = if seconds.is_finite() { seconds.max(0.0) } else { 0.0 };
    if sec < 300.0 {
        "刚刚".to_string()
    } else if sec < 3600.0 {
        format!("{} 分钟", (sec / 60.0) as i64)
    } else if sec < 86400.0 {
        format!("{} 小时", (sec / 3600.0) as i64)
    } else {
        format!("{} 天", (sec / 86400.0) as i64)
    }
}

pub fn build_timeline_notes(state: &Value, now_ts: f64) -> String {
    let mut lines = Vec::new();
    let last_peer = state.get("last_peer_msg_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let last_init = state.get("last_initiated_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
    if last_peer > 0.0 {
        lines.push(format!("- 对方上一条消息距今：{}", format_elapsed(now_ts - last_peer)));
    } else {
        lines.push("- 对方上一条消息：暂无记录".to_string());
    }
    if last_init > 0.0 {
        lines.push(format!("- 你上次主动发起距今：{}", format_elapsed(now_ts - last_init)));
    } else {
        lines.push("- 你上次主动发起：还没有主动发起过".to_string());
    }
    if state.get("awaiting_reply").and_then(|v| v.as_bool()).unwrap_or(false) {
        let unanswered = state.get("unanswered").and_then(|v| v.as_i64()).unwrap_or(1);
        lines.push(format!("- 当前状态：等待对方回复（连续未回 {} 次）", unanswered));
    } else {
        lines.push("- 当前状态：对方最后一条已接，可以发起".to_string());
    }
    lines.join("\n")
}

pub fn format_recent_initiations(sent: &[Value]) -> String {
    let start = sent.len().saturating_sub(3);
    let mut lines = Vec::new();
    for item in &sent[start..] {
        let at = item.get("at").and_then(|v| v.as_f64()).unwrap_or(0.0) as i64;
        let when = Local
            .timestamp_opt(at, 0)
            .single()
            .map(|d| d.format("%m-%d %H:%M").to_string())
            .unwrap_or_default();
        let text = item.get("text").and_then(|v| v.as_str()).unwrap_or("").trim();
        let hook = item.get("hook").and_then(|v| v.as_str()).unwrap_or("").trim();
        let mut line = format!("- [{}] {}", when, text);
        if !hook.is_empty() {
            line.push_str(&format!("（等对方接：{}）", hook));
        }
        lines.push(line);
    }
    lines.join("\n")
}

pub fn build_proactive_prompt(
    contact: &str,
    plan: &Value,
    base_prompt: &str,
    context_text: &str,
    recent_initiations: &str,
    timeline: &str,
    now_ts: f64,
) -> (String, String) {
    const WEEKDAYS: [&str; 7] = ["周一", "周二", "周三", "周四", "周五", "周六", "周日"];
    let dt = Local.timestamp_opt(now_ts as i64, 0).single().unwrap_or_else(Local::now);
    let weekday = WEEKDAYS[dt.weekday().num_days_from_monday() as usize];
    let now_str = format!("{} {}", dt.format("%Y-%m-%d %H:%M"), weekday);
    let stage = plan.get("stage").and_then(|v| v.as_str()).unwrap_or(STAGES[0]);
    let goals = stage_goals();
    let stage_goal = goals.get(stage).and_then(|v| v.as_str()).unwrap_or(STAGES[0]);
    let mut task = vec![
        "【本轮任务：主动发起一次聊天（不是回复对方）】".to_string(),
        format!("现在是 {}，对方此刻没有给你发新消息。你要先判断此刻适不适合由你主动开口，再决定说什么。", now_str),
        "判断该不该发（should_send）：".to_string(),
        "- 对方最近回应冷淡、你上一条还没被回复、对方说过在忙/要休息/在赶路、或刚结束一个话题又没有自然由头时，should_send=false。".to_string(),
        "- 有具体由头才发：对方提过的事到了该跟进的时间点（面试、体检、考试、出差、生病、搬家）、之前没聊完的话题、与对方相关的小事分享。".to_string(),
        "怎么发（message）：".to_string(),
        "- 只写一条消息，1~2 句、不超过 40 字，像本人随手发的微信，口语自然。".to_string(),
        "- 要具体、低压力、好接话：一个小分享、一个轻问题或一句带细节的惦记；不要空泛问候（禁止以「在吗/在干嘛/吃了吗/睡了吗/想你了」开场）。".to_string(),
        "- 不查户口、不连续追问、不说教、不索取情绪价值、不油腻；严禁编造你不知道的事实或共同经历。".to_string(),
        format!("- 当前关系阶段【{}】，本阶段目标：{}", stage, stage_goal),
    ];
    let goal = plan.get("goal").and_then(|v| v.as_str()).unwrap_or("").trim();
    if !goal.is_empty() {
        task.push(format!("- 你的目标：{}", goal));
    }
    let cautions = plan.get("cautions").and_then(|v| v.as_str()).unwrap_or("").trim();
    if !cautions.is_empty() {
        task.push(format!("- 特别注意（来自联系人档案）：{}", cautions));
    }
    task.push("输出要求：只输出一个 JSON 对象，不要 Markdown 代码围栏或任何解释：".to_string());
    task.push("{\"should_send\": true 或 false, \"confidence\": 0.0~1.0, \"reason\": \"为什么现在发或不发（30字内）\", \"message\": \"要发送的话，不发则为空字符串\", \"hook\": \"发出后等待对方接话的关键话题（15字内）\"}".to_string());
    let mut blocks = Vec::new();
    let timeline = timeline.trim();
    if !timeline.is_empty() {
        blocks.push(format!("【时间线（事实依据，别把旧消息当成刚发生）】\n{}", timeline));
    }
    if !recent_initiations.is_empty() {
        blocks.push(format!("【你最近主动发起过的记录（避免重复同一由头）】\n{}", recent_initiations));
    }
    if !context_text.is_empty() {
        blocks.push(context_text.trim().to_string());
    }
    blocks.push(format!("联系人备注名：{}", contact));
    let system_prompt = format!("{}\n\n{}", base_prompt.trim(), task.join("\n")).trim().to_string();
    (system_prompt, blocks.join("\n\n"))
}

// ---------------------------------------------------------------------------
// Runtime files
// ---------------------------------------------------------------------------

pub fn state_file() -> std::path::PathBuf {
    paths::proactive_state_file()
}

pub fn drafts_file() -> std::path::PathBuf {
    paths::proactive_drafts_file()
}

pub fn commands_dir() -> std::path::PathBuf {
    paths::proactive_commands_dir()
}

pub fn load_state() -> Value {
    read_json_file(&state_file()).unwrap_or_else(|| json!({}))
}

pub fn load_drafts() -> Vec<Value> {
    read_json_file(&drafts_file())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

pub fn save_state(state: &Value) -> Result<(), String> {
    write_json_atomic(&state_file(), state)
}

pub fn save_drafts(drafts: &[Value]) -> Result<(), String> {
    write_json_atomic(&drafts_file(), &json!(drafts))
}

pub fn write_command(payload: Value) -> Result<String, String> {
    let dir = commands_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    let mut obj = payload.as_object().cloned().unwrap_or_default();
    obj.insert("id".into(), json!(id));
    obj.insert("at".into(), json!(crate::util::now_unix()));
    let path = dir.join(format!("{}.json", uuid::Uuid::new_v4().simple()));
    write_json_atomic(&path, &Value::Object(obj))?;
    Ok(id)
}

pub fn pop_commands() -> Vec<Value> {
    let dir = commands_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut commands: Vec<Value> = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|s| s.to_str()) != Some("json") {
            continue;
        }
        if let Some(v) = read_json_file(&p) {
            commands.push(v);
        }
        let _ = fs::remove_file(&p);
    }
    commands.sort_by(|a, b| {
        a.get("at")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .partial_cmp(&b.get("at").and_then(|v| v.as_f64()).unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    commands
}

pub fn snapshot() -> Value {
    json!({"drafts": load_drafts(), "states": load_state()})
}

/// Build the payload returned by `GET /api/proactive`.
pub fn proactive_payload(cfg: &Value) -> Value {
    let pro = normalize_proactive_config_value(cfg.get("proactive"));
    let contacts_map = pro.get("contacts").and_then(|v| v.as_object()).cloned().unwrap_or_default();
    let mut contacts = Vec::new();
    for (name, plan) in &contacts_map {
        let mut item = plan.clone();
        item["name"] = json!(name);
        contacts.push(item);
    }
    let mut drafts = load_drafts();
    drafts.sort_by(|a, b| {
        b.get("created_at")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .partial_cmp(&a.get("created_at").and_then(|v| v.as_f64()).unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    drafts.truncate(30);
    let states = load_state();
    let whitelist: Vec<String> = cfg
        .get("whitelist")
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
        .unwrap_or_default();
    json!({
        "enabled": pro.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false),
        "check_interval_seconds": pro.get("check_interval_seconds").and_then(|v| v.as_f64()).unwrap_or(20.0),
        "quiet_hours": pro.get("quiet_hours").cloned().unwrap_or(json!(["23:00", "08:00"])),
        "contacts": contacts,
        "drafts": drafts,
        "states": states,
        "whitelist": whitelist,
        "stages": STAGES,
        "stage_goals": stage_goals(),
        "defaults": default_contact_plan(),
    })
}

pub fn pending_draft_for(drafts: &[Value], contact: &str, now_ts: f64) -> Option<Value> {
    drafts
        .iter()
        .rev()
        .find(|d| {
            d.get("contact").and_then(|v| v.as_str()) == Some(contact)
                && d.get("status").and_then(|v| v.as_str()) == Some("pending")
                && now_ts - d.get("created_at").and_then(|v| v.as_f64()).unwrap_or(0.0) < DRAFT_TTL_SECONDS
        })
        .cloned()
}

pub fn _unused(_: &Path) -> String {
    json_str(&Value::Null, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contact_markdown_roundtrip() {
        let plan = json!({
            "enabled": false,
            "stage": "熟悉升温",
            "daily_max": 2,
            "min_gap_hours": 18.5,
            "recontact_hours": 48.0,
            "max_unanswered": 3,
            "cooldown_hours": 96.0,
            "active_window": ["10:00", "22:00"],
            "cautions": "不要催回复",
            "goal": "自然约周末喝咖啡",
            "avoid_words": ["在吗", "吃了吗"],
        });
        let md = render_contact_markdown("姚曳", &plan);
        let (name, parsed) = parse_contact_markdown("ignored", &md);
        assert_eq!(name, "姚曳");
        let normalized = normalize_contact_plan(Some(&parsed));
        assert_eq!(normalized, normalize_contact_plan(Some(&plan)));
    }

    #[test]
    fn contact_markdown_accepts_ai_style() {
        let md = "---\n备注名: 小姚\n启用: 开\n---\n\n# 小姚的主动计划\n\n- **关系阶段**：暧昧试探\n- 每日最多主动：2 条\n- 最短间隔：16 小时\n- 活跃时段：09:30 至 21:30\n- 回避词：在吗，吃了吗；想你了\n\n## 目标\n周末随口分享一家咖啡店\n\n## 注意事项\n- 最近在准备面试\n- 不要问工资\n";
        let (name, parsed) = parse_contact_markdown("whatever", md);
        assert_eq!(name, "小姚");
        let p = normalize_contact_plan(Some(&parsed));
        assert_eq!(p["enabled"], json!(true));
        assert_eq!(p["stage"], json!("暧昧试探"));
        assert_eq!(p["daily_max"], json!(2));
        assert_eq!(p["min_gap_hours"], json!(16.0));
        assert_eq!(p["active_window"], json!(["09:30", "21:30"]));
        assert_eq!(p["avoid_words"], json!(["在吗", "吃了吗", "想你了"]));
        assert_eq!(p["goal"], json!("周末随口分享一家咖啡店"));
        assert_eq!(p["cautions"], json!("最近在准备面试\n不要问工资"));
    }

    #[test]
    fn settings_markdown_parses() {
        let md = "# 主动聊天设置\n\n- 总开关: 开\n- 检查间隔秒: 30\n- 免打扰时段: 22:30-07:30\n";
        let parsed = parse_settings_markdown(md);
        assert_eq!(parsed.get("enabled"), Some(&json!(true)));
        assert_eq!(parsed.get("check_interval_seconds"), Some(&json!(30.0)));
        assert_eq!(parsed.get("quiet_hours"), Some(&json!(["22:30", "07:30"])));
    }
}
