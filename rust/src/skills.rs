//! Built-in skill loading (`skills/<name>/SKILL.md` + `~/.agents/skills`).

use crate::paths;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const MAX_SKILL_CHARS: usize = 12000;

#[derive(Clone)]
struct CacheEntry {
    mtime: u128,
    size: u64,
    skill: Value,
}

static CACHE: Lazy<Mutex<HashMap<PathBuf, CacheEntry>>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn valid_skill_name(name: &str) -> bool {
    let re = Regex::new(r"^[A-Za-z0-9_\-. \u{4e00}-\u{9fff}]+$").unwrap();
    let n = name.trim();
    !n.is_empty() && n != "." && n != ".." && re.is_match(n)
}

fn skill_file(name: &str) -> Option<PathBuf> {
    let n = name.trim();
    if !valid_skill_name(n) {
        return None;
    }
    for base in paths::skills_dirs() {
        let base_real = fs::canonicalize(&base).unwrap_or(base.clone());
        let candidate = base.join(n).join("SKILL.md");
        if !candidate.is_file() {
            continue;
        }
        let cand_real = fs::canonicalize(&candidate).unwrap_or(candidate.clone());
        if cand_real.starts_with(&base_real) {
            return Some(cand_real);
        }
    }
    None
}

fn split_frontmatter(text: &str) -> (String, String) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines: Vec<&str> = text.lines().collect();
    if lines.first().map(|l| l.trim()) != Some("---") {
        return (text.to_string(), String::new());
    }
    let mut end = None;
    for (i, line) in lines.iter().enumerate().skip(1).take(200) {
        if line.trim() == "---" {
            end = Some(i);
            break;
        }
    }
    let Some(end) = end else {
        return (text.to_string(), String::new());
    };
    let mut description = String::new();
    let mut i = 1;
    while i < end {
        let line = lines[i];
        if let Some(rest) = line.trim_start().strip_prefix("description:") {
            let mut value = rest.trim().to_string();
            let is_block = matches!(value.as_str(), ">" | "|" | ">-" | "|-");
            if is_block {
                let mut parts = Vec::new();
                i += 1;
                while i < end {
                    let next = lines[i];
                    if next.starts_with(' ') || next.starts_with('\t') {
                        parts.push(next.trim().to_string());
                        i += 1;
                    } else {
                        break;
                    }
                }
                if matches!(value.as_str(), ">" | ">-") {
                    description = parts.join(" ");
                } else {
                    description = parts.join("\n");
                }
                continue;
            }
            value = value
                .trim_matches(|c| c == '"' || c == '\'')
                .to_string();
            description = value;
        }
        i += 1;
    }
    let body = lines[end + 1..].join("\n");
    (body, description)
}

pub fn load_skill(name: &str) -> Option<Value> {
    let path = skill_file(name)?;
    let meta = fs::metadata(&path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let size = meta.len();
    if let Ok(cache) = CACHE.lock() {
        if let Some(entry) = cache.get(&path) {
            if entry.mtime == mtime && entry.size == size {
                return Some(entry.skill.clone());
            }
        }
    }
    let raw = fs::read(&path).ok()?;
    let text = String::from_utf8_lossy(&raw).to_string();
    let (mut body, description) = split_frontmatter(&text);
    if body.chars().count() > MAX_SKILL_CHARS {
        body = format!(
            "{}\n...(技能内容过长，已截断)",
            body.chars().take(MAX_SKILL_CHARS).collect::<String>()
        );
    }
    let skill = json!({
        "name": name.trim(),
        "description": description,
        "body": body.trim().to_string(),
    });
    if let Ok(mut cache) = CACHE.lock() {
        cache.insert(
            path,
            CacheEntry { mtime, size, skill: skill.clone() },
        );
    }
    Some(skill)
}

pub fn list_builtin_skills() -> Vec<String> {
    let mut names = Vec::new();
    let mut seen = HashSet::new();
    for base in paths::skills_dirs() {
        let Ok(entries) = fs::read_dir(&base) else { continue };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() && p.join("SKILL.md").is_file() {
                if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                    if seen.insert(name.to_string()) {
                        names.push(name.to_string());
                    }
                }
            }
        }
    }
    names.sort();
    names
}

fn split_skill_names(raw: &Value) -> Vec<String> {
    match raw {
        Value::Array(arr) => {
            let mut out = Vec::new();
            for item in arr {
                if let Some(s) = item.as_str() {
                    out.extend(split_skill_names_str(s));
                }
            }
            out
        }
        Value::String(s) => split_skill_names_str(s),
        _ => Vec::new(),
    }
}

fn split_skill_names_str(s: &str) -> Vec<String> {
    let re = Regex::new(r"[,，、;；\s]+").unwrap();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for part in re.split(s) {
        let p = part.trim();
        if !p.is_empty() && seen.insert(p.to_string()) {
            out.push(p.to_string());
        }
    }
    out
}

pub fn sanitize_friend_skills(raw: Option<&Value>) -> Value {
    let Some(obj) = raw.and_then(|v| v.as_object()) else {
        return json!({});
    };
    let mut out = Map::new();
    for (k, v) in obj {
        let names = split_skill_names(v);
        if !names.is_empty() {
            out.insert(k.clone(), json!(names));
        }
    }
    Value::Object(out)
}

pub fn resolve_friend_skills(cfg: &Value, sender: &str) -> Vec<String> {
    let Some(obj) = cfg.get("friend_skills").and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let target = sender.trim();
    let mut found = None;
    if let Some(v) = obj.get(target) {
        found = Some(v);
    } else if let Some((_, v)) = obj.iter().find(|(k, _)| k.trim() == target) {
        found = Some(v);
    } else if let Some((_, v)) = obj
        .iter()
        .find(|(k, _)| k.trim().to_lowercase() == target.to_lowercase())
    {
        found = Some(v);
    } else if let Some(v) = obj.get("默认") {
        found = Some(v);
    }
    found.map(split_skill_names).unwrap_or_default()
}

pub fn build_skills_prompt_for_names(
    _cfg: &Value,
    sender: &str,
    names: &[String],
) -> (String, Vec<String>, Vec<String>) {
    let mut loaded = Vec::new();
    let mut missing = Vec::new();
    let mut blocks = Vec::new();
    for name in names {
        for n in split_skill_names_str(name) {
            match load_skill(&n) {
                Some(skill) => {
                    let body = skill.get("body").and_then(|v| v.as_str()).unwrap_or("");
                    let desc = skill.get("description").and_then(|v| v.as_str()).unwrap_or("");
                    let mut block = format!("──── 技能：{} ────", n);
                    if !desc.is_empty() {
                        block.push_str(&format!("\n技能说明：{}", desc));
                    }
                    if !body.is_empty() {
                        block.push('\n');
                        block.push_str(body);
                    }
                    blocks.push(block);
                    loaded.push(n);
                }
                None => missing.push(n),
            }
        }
    }
    if blocks.is_empty() {
        return (String::new(), loaded, missing);
    }
    let prompt = format!(
        "【当前好友专属内置技能】\n以下技能指令专门绑定给好友【{}】，仅用于你内部推理与话术设计：若与通用人设冲突，以专属技能为准；但最终仍只输出一段可直接发送的自然微信口语，禁止输出分析过程、标题、分点或 Markdown。\n\n{}",
        sender,
        blocks.join("\n\n")
    );
    (prompt, loaded, missing)
}

pub fn build_skills_prompt(cfg: &Value, sender: &str) -> (String, Vec<String>, Vec<String>) {
    let names = resolve_friend_skills(cfg, sender);
    build_skills_prompt_for_names(cfg, sender, &names)
}

pub fn _unused(_: &Path) {}
