//! Sandbox simulation: real friend/whitelist gating, chat history and prompt diagnostics.

use crate::chat::{self, PreparedPrompt, TargetInfo};
use crate::config;
use crate::db::WeChatDb;
use crate::knowledge;
use crate::media;
use crate::prompts;
use crate::skills;
use crate::stickers;
use crate::util::{clean_name_list, json_string_list, round_to, truncate_chars};
use chrono::Local;
use serde_json::{json, Value};
use std::path::Path;
use std::time::Instant;

const MAX_SANDBOX_TURNS: usize = 30;
const MAX_TURN_CHARS: usize = 2000;
const MAX_HISTORY_PREVIEW_CHARS: usize = 6000;
const SPECIAL_ACCOUNTS: &[&str] = &[
    "filehelper", "weixin", "newsapp", "fmessage", "floatbottle", "medianote", "qmessage",
    "qqmail", "tmessage", "weibo", "brandservicesessionholder", "brandsessionholder", "notifymessage",
];

#[derive(Clone, Debug)]
pub struct SandboxTurn {
    pub role: String,
    pub text: String,
    pub has_image: bool,
}

#[derive(Clone, Debug)]
pub struct SandboxRequest {
    pub name: String,
    pub username: String,
    pub kind_hint: String,
    pub message: String,
    pub group_speaker: String,
    pub turns: Vec<SandboxTurn>,
    pub use_db_history: bool,
    pub force: bool,
}

impl SandboxRequest {
    pub fn from_json(payload: &Value) -> Self {
        let mut turns: Vec<SandboxTurn> = Vec::new();
        if let Some(arr) = payload.get("turns").and_then(|v| v.as_array()) {
            for item in arr {
                let role = item.get("role").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                if role != "user" && role != "assistant" {
                    continue;
                }
                let has_image = item.get("has_image").and_then(|v| v.as_bool()).unwrap_or(false);
                let mut text = item.get("text").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
                if text.is_empty() && has_image {
                    text = "[图片]".to_string();
                }
                if text.is_empty() {
                    continue;
                }
                turns.push(SandboxTurn {
                    role,
                    text: truncate_chars(&text, MAX_TURN_CHARS),
                    has_image,
                });
            }
        }
        if turns.len() > MAX_SANDBOX_TURNS {
            turns = turns[turns.len() - MAX_SANDBOX_TURNS..].to_vec();
        }
        Self {
            name: payload.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
            username: payload.get("username").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
            kind_hint: payload.get("kindHint").and_then(|v| v.as_str()).unwrap_or("").trim().to_string(),
            message: payload.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string(),
            group_speaker: payload
                .get("groupSpeaker")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim()
                .to_string(),
            turns,
            use_db_history: payload.get("useDbHistory").and_then(|v| v.as_bool()).unwrap_or(true),
            force: payload.get("force").and_then(|v| v.as_bool()).unwrap_or(false),
        }
    }

    /// Legacy `/api/sandbox` form fields (`sender` / `message`): keep old behavior.
    pub fn legacy(sender: &str, message: &str) -> Self {
        let name = sender.trim();
        let name = if name.is_empty() { "测试好友" } else { name };
        Self {
            name: name.to_string(),
            username: String::new(),
            kind_hint: String::new(),
            message: message.to_string(),
            group_speaker: String::new(),
            turns: Vec::new(),
            use_db_history: false,
            force: true,
        }
    }

    /// Request used by `/api/sandbox/inspect` (no message / turns needed).
    pub fn inspect_request(body: &Value) -> Self {
        let mut req = Self::from_json(body);
        req.message.clear();
        req.turns.clear();
        req
    }
}

struct Ctx {
    target: TargetInfo,
    prompt_sender: String,
    target_json: Value,
    gate_json: Value,
    history_json: Value,
    history_text: String,
    db_count: usize,
    db_chars: usize,
    warnings: Vec<String>,
    whitelist_only: bool,
}

pub struct PreparedRun {
    target_json: Value,
    gate_json: Value,
    config_json: Value,
    history_db_count: usize,
    history_db_chars: usize,
    sandbox_turns: usize,
    prompt_sender: String,
    user_text: String,
    prepared: Option<PreparedPrompt>,
    images: Vec<(String, String)>,
    has_image: bool,
    blocked: bool,
    blocked_reason: String,
    started: Instant,
}

fn history_stats(text: &str) -> (usize, usize) {
    if text.trim().is_empty() {
        return (0, 0);
    }
    let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let count = if lines
        .first()
        .map(|l| l.starts_with("【最近真实聊天记录"))
        .unwrap_or(false)
    {
        lines.len().saturating_sub(1)
    } else {
        lines.len()
    };
    (count, text.chars().count())
}

fn build_target(
    name: &str,
    username: &str,
    group_hint: bool,
    db: Option<&WeChatDb>,
    canonical_is_entry: bool,
) -> TargetInfo {
    let username = username.trim().to_string();
    let db_nick = if !username.is_empty() {
        db.map(|d| d.get_nickname(&username)).unwrap_or_default()
    } else {
        String::new()
    };
    let display = if !db_nick.is_empty() && db_nick != username {
        db_nick.clone()
    } else {
        name.to_string()
    };
    let mut send_name = db_nick;
    if send_name.is_empty() || send_name.starts_with("wxid_") || send_name.ends_with("@chatroom") {
        send_name = display.clone();
    }
    let is_group = group_hint || username.ends_with("@chatroom") || username.contains("@chatroom");
    let canonical = if canonical_is_entry || display.is_empty() {
        name.to_string()
    } else {
        display.clone()
    };
    TargetInfo {
        username,
        canonical,
        display_name: display,
        send_name,
        is_group,
    }
}

fn resolve_ctx(cfg: &Value, req: &SandboxRequest) -> Ctx {
    let name = req.name.trim();
    let name = if name.is_empty() { "测试好友" } else { name };
    let whitelist_mode = cfg.get("whitelist_mode").and_then(|v| v.as_bool()).unwrap_or(true);
    let whitelist = json_string_list(cfg, "whitelist");
    let in_whitelist = whitelist.iter().any(|w| w.trim() == name);
    if !in_whitelist {
        // Only whitelisted objects may be inspected or tested. Never scan the full WeChat contact list.
        let reason = "仅支持调试白名单中的对象（请先手动将该对象加入白名单）".to_string();
        let target = TargetInfo {
            username: String::new(),
            canonical: name.to_string(),
            display_name: name.to_string(),
            send_name: name.to_string(),
            is_group: req.kind_hint == "group",
        };
        let warnings = vec!["仅支持调试白名单中的对象，未查询微信联系人列表与聊天记录".to_string()];
        let target_json = json!({
            "canonical": target.canonical,
            "username": "",
            "display_name": target.display_name,
            "send_name": target.send_name,
            "remark": "",
            "nick_name": "",
            "is_group": target.is_group,
            "resolution": "not_in_whitelist",
            "error": "仅支持调试白名单中的对象",
        });
        let gate_json = json!({
            "whitelist_mode": whitelist_mode,
            "in_whitelist": false,
            "in_blacklist": false,
            "blacklisted_by": "",
            "would_reply": false,
            "reason": reason,
            "warnings": warnings.clone(),
        });
        let history_json = json!({
            "available": false,
            "error": "仅支持调试白名单中的对象，未读取聊天记录",
            "db_count": 0,
            "db_chars": 0,
            "text": "",
        });
        return Ctx {
            target,
            prompt_sender: name.to_string(),
            target_json,
            gate_json,
            history_json,
            history_text: String::new(),
            db_count: 0,
            db_chars: 0,
            warnings,
            whitelist_only: false,
        };
    }
    let target_cfg = chat::lookup_target(cfg, name);
    let bound_username = target_cfg
        .get("username")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let db_result = WeChatDb::open(cfg);
    let db_err = db_result.as_ref().err().cloned().unwrap_or_default();
    let db_ref = db_result.as_ref().ok();

    let mut warnings: Vec<String> = Vec::new();
    if !db_err.is_empty() {
        warnings.push(format!(
            "微信数据库不可用：{}（无法读取真实聊天记录）",
            truncate_chars(&db_err, 160)
        ));
    }
    if whitelist_mode && in_whitelist && bound_username.is_empty() {
        warnings.push("该白名单条目未绑定 username，依赖微信数据库自动解析会话".to_string());
    }

    let target: TargetInfo;
    let mut resolution = "unresolved".to_string();
    let mut target_error = String::new();
    let mut would_reply = true;
    let mut reason = String::new();

    if whitelist_mode {
        match &db_result {
            Ok(db) => match chat::resolve_whitelist_entry(db, cfg, name) {
                Ok(t) => {
                    resolution = if bound_username.is_empty() {
                        "whitelist_db".to_string()
                    } else {
                        "whitelist_bound".to_string()
                    };
                    target = t;
                }
                Err(e) => {
                    target_error = e.clone();
                    would_reply = false;
                    reason = e;
                    let uname = if !req.username.trim().is_empty() {
                        req.username.trim()
                    } else {
                        bound_username.as_str()
                    };
                    target = build_target(name, uname, req.kind_hint == "group", Some(db), true);
                }
            },
            Err(e) => {
                let err_text = format!("微信数据库不可用：{}", truncate_chars(e, 160));
                if !bound_username.is_empty() {
                    resolution = "whitelist_bound".to_string();
                    target = build_target(name, &bound_username, req.kind_hint == "group", None, true);
                    would_reply = false;
                    reason = err_text;
                } else {
                    target_error = err_text.clone();
                    would_reply = false;
                    reason = format!("白名单条目未绑定 username，且{}", err_text);
                    target = build_target(name, req.username.trim(), req.kind_hint == "group", None, true);
                }
            }
        }
    } else {
        let mut uname = req.username.trim().to_string();
        if uname.is_empty() && !bound_username.is_empty() {
            uname = bound_username.clone();
        }
        if uname.is_empty() {
            match db_ref {
                Some(db) => {
                    let cands = chat::resolve_contact_candidates(db, name);
                    if cands.len() == 1 {
                        uname = cands.keys().next().cloned().unwrap_or_default();
                    } else if cands.len() > 1 {
                        target_error = format!("【{}】匹配到多个会话，请指定 username", name);
                    } else {
                        target_error = format!("未找到【{}】对应会话", name);
                    }
                }
                None => {
                    target_error = format!("微信数据库不可用：{}", truncate_chars(&db_err, 160));
                }
            }
        }
        target = build_target(name, &uname, req.kind_hint == "group", db_ref, false);
        if !target.username.is_empty() {
            resolution = "non_whitelist".to_string();
            if target.is_group {
                would_reply = false;
                reason = "白名单模式关闭时仅监听私聊，不监听群聊".to_string();
            } else if target.username.starts_with("gh_") || SPECIAL_ACCOUNTS.contains(&target.username.as_str()) {
                would_reply = false;
                reason = "特殊账号或公众号不会被监听".to_string();
            } else if !db_err.is_empty() {
                would_reply = false;
                reason = format!("微信数据库不可用：{}", truncate_chars(&db_err, 160));
            }
        } else {
            would_reply = false;
            reason = if target_error.is_empty() {
                "未解析到真实会话".to_string()
            } else {
                target_error.clone()
            };
        }
    }

    let hit = chat::blacklist_hit(
        cfg,
        &target.username,
        &[target.display_name.as_str(), target.canonical.as_str()],
    );
    if let Some(hit_item) = &hit {
        would_reply = false;
        reason = format!("命中黑名单：{}", hit_item);
    }

    let (remark, nick_name) = if !target.username.is_empty() {
        if let Some(db) = db_ref {
            db.search_contact(&target.username)
                .into_iter()
                .find(|c| c.get("username").and_then(|v| v.as_str()) == Some(target.username.as_str()))
                .map(|c| {
                    (
                        c.get("remark").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        c.get("nick_name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                    )
                })
                .unwrap_or_default()
        } else {
            (String::new(), String::new())
        }
    } else {
        (String::new(), String::new())
    };

    let mut history_available = false;
    let mut history_error = String::new();
    let mut history_text = String::new();
    if req.use_db_history {
        match &db_result {
            Ok(db) if !target.username.is_empty() => {
                let hist = chat::build_context_from_config(db, cfg, &target.username, Some(&target), 0);
                if hist.trim().is_empty() {
                    history_error = "该会话暂无聊天记录".to_string();
                } else {
                    history_available = true;
                    history_text = hist;
                }
            }
            Ok(_) => history_error = "未解析到真实会话 username，无法读取聊天记录".to_string(),
            Err(e) => history_error = format!("微信数据库不可用：{}", truncate_chars(e, 160)),
        }
    } else {
        history_error = "未启用真实聊天记录注入".to_string();
    }
    let (db_count, db_chars) = history_stats(&history_text);
    let preview = if history_text.chars().count() > MAX_HISTORY_PREVIEW_CHARS {
        format!("{}…（已截断预览）", truncate_chars(&history_text, MAX_HISTORY_PREVIEW_CHARS))
    } else {
        history_text.clone()
    };

    let prompt_sender = target.canonical.clone();
    let target_json = json!({
        "canonical": target.canonical,
        "username": target.username,
        "display_name": target.display_name,
        "send_name": target.send_name,
        "remark": remark,
        "nick_name": nick_name,
        "is_group": target.is_group,
        "resolution": resolution,
        "error": target_error,
    });
    let gate_json = json!({
        "whitelist_mode": whitelist_mode,
        "in_whitelist": in_whitelist,
        "in_blacklist": hit.is_some(),
        "blacklisted_by": hit.clone().unwrap_or_default(),
        "would_reply": would_reply,
        "reason": reason,
        "warnings": warnings.clone(),
    });
    let history_json = json!({
        "available": history_available,
        "error": history_error,
        "db_count": db_count,
        "db_chars": db_chars,
        "text": preview,
    });

    Ctx {
        target,
        prompt_sender,
        target_json,
        gate_json,
        history_json,
        history_text,
        db_count,
        db_chars,
        warnings,
        whitelist_only: true,
    }
}

fn empty_config_summary() -> Value {
    json!({
        "my_persona": { "name": "", "bound": "", "fallback": true, "missing_binding": "" },
        "contact_profile": { "found": false, "name": "", "is_default": false, "event_count": 0, "section_chars": 0 },
        "skills": { "configured": [], "loaded": [], "missing": [], "available_total": 0 },
        "custom_replies": { "bound_only": false, "bound_names": [], "enabled_total": 0, "matched": [] },
        "member_profiles": { "configured": [], "included": [] },
        "stickers": { "global_enabled": false, "target_enabled": false, "available_total": 0 },
        "knowledge_base": { "enabled": false, "mode": "", "enabled_docs": 0, "hits": 0 },
    })
}

fn build_config_summary(cfg: &Value, prompt_sender: &str, prepared: &PreparedPrompt) -> Value {
    let target_cfg = chat::lookup_target(cfg, prompt_sender);
    let st_cfg = config::stickers_config(cfg);
    let global_enabled = st_cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    let target_enabled = target_cfg
        .get("stickers_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let kb_enabled = cfg
        .get("knowledge_base")
        .and_then(|v| v.get("enabled"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let kb_res = prepared.kb_result.clone().unwrap_or_else(|| json!({}));
    let kb_mode = kb_res.get("mode").and_then(|v| v.as_str()).unwrap_or("");
    let kb_docs = kb_res.get("total_enabled_docs").and_then(|v| v.as_u64()).unwrap_or(0);
    let kb_hits = kb_res.get("hits").and_then(|v| v.as_array()).map(|a| a.len()).unwrap_or(0);
    let (contact_map, _) = chat::load_chat_profiles(cfg);
    let (contact_profile, _) = prompts::resolve_contact_profile(&contact_map, prompt_sender);
    let section_chars = contact_profile
        .get("content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .chars()
        .count();
    let custom_enabled = knowledge::manager()
        .list_custom_replies()
        .values()
        .filter(|v| v.get("enabled").and_then(|x| x.as_bool()).unwrap_or(true))
        .count();
    let member_configured = match target_cfg.get("member_profiles") {
        Some(v) => clean_name_list(v),
        None => Vec::new(),
    };
    let matched_rules: Vec<String> = prepared
        .custom_meta
        .matched
        .iter()
        .filter_map(|m| m.get("name").and_then(|v| v.as_str()).map(|s| s.to_string()))
        .collect();
    json!({
        "my_persona": {
            "name": prepared.meta.self_profile_name.clone(),
            "bound": prepared.meta.bound_persona.clone(),
            "fallback": prepared.meta.self_fallback,
            "missing_binding": prepared.meta.missing_binding.clone(),
        },
        "contact_profile": {
            "found": prepared.meta.has_profile,
            "name": prepared.meta.matched_key.clone().unwrap_or_default(),
            "is_default": prepared.meta.is_default_profile,
            "event_count": prepared.meta.event_count,
            "section_chars": section_chars,
        },
        "skills": {
            "configured": prepared.meta.skills.clone(),
            "loaded": prepared.loaded_skills.clone(),
            "missing": prepared.missing_skills.clone(),
            "available_total": skills::list_builtin_skills().len(),
        },
        "custom_replies": {
            "bound_only": prepared.custom_meta.bound_only,
            "bound_names": prepared.custom_meta.bound_names.clone(),
            "enabled_total": custom_enabled,
            "matched": matched_rules,
        },
        "member_profiles": {
            "configured": member_configured,
            "included": prepared.meta.member_profiles.clone(),
        },
        "stickers": {
            "global_enabled": global_enabled,
            "target_enabled": target_enabled,
            "available_total": stickers::enabled_count(),
        },
        "knowledge_base": {
            "enabled": kb_enabled,
            "mode": kb_mode,
            "enabled_docs": kb_docs,
            "hits": kb_hits,
        }
    })
}

fn append_config_warnings(prepared: &PreparedPrompt, warnings: &mut Vec<String>) {
    if !prepared.missing_skills.is_empty() {
        warnings.push(format!("以下专属技能未找到：{}", prepared.missing_skills.join("、")));
    }
    if !prepared.meta.missing_binding.is_empty() {
        warnings.push(format!(
            "绑定的我的档案「{}」不存在，已回退使用「{}」",
            prepared.meta.missing_binding, prepared.meta.self_profile_name
        ));
    }
    if !prepared.meta.has_profile {
        warnings.push("未找到联系人档案，将使用默认人设".to_string());
    } else if prepared.meta.is_default_profile {
        warnings.push(format!(
            "该好友暂无专属联系人档案，沿用联系人档案「{}」",
            prepared.meta.matched_key.clone().unwrap_or_default()
        ));
    }
}

fn format_sandbox_turns(turns: &[SandboxTurn], target: &TargetInfo) -> String {
    if turns.is_empty() {
        return String::new();
    }
    let peer = if target.is_group { "群成员" } else { "对方" };
    let ts = Local::now().format("%H:%M").to_string();
    let mut lines: Vec<String> = Vec::new();
    for turn in turns {
        let raw = turn.text.trim();
        if raw.is_empty() && !turn.has_image {
            continue;
        }
        let body = if raw.is_empty() {
            "[图片]".to_string()
        } else {
            raw.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let speaker = if turn.role == "assistant" { "我" } else { peer };
        lines.push(format!("[{}] {}: {}", ts, speaker, truncate_chars(&body, MAX_TURN_CHARS)));
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut out = vec!["【本次沙盒模拟对话（本次测试注入的临时上下文，按时间从旧到新）】".to_string()];
    out.extend(lines);
    out.join("\n")
}

pub fn inspect(cfg: &Value, req: &SandboxRequest) -> Value {
    let mut ctx = resolve_ctx(cfg, req);
    if !ctx.whitelist_only {
        return json!({
            "target": ctx.target_json,
            "gate": ctx.gate_json,
            "config": empty_config_summary(),
            "history": ctx.history_json,
        });
    }
    let prepared = chat::prepare_prompt(cfg, &ctx.prompt_sender, "", &ctx.history_text);
    let config_json = build_config_summary(cfg, &ctx.prompt_sender, &prepared);
    append_config_warnings(&prepared, &mut ctx.warnings);
    if let Some(obj) = ctx.gate_json.as_object_mut() {
        obj.insert("warnings".into(), json!(ctx.warnings));
    }
    json!({
        "target": ctx.target_json,
        "gate": ctx.gate_json,
        "config": config_json,
        "history": ctx.history_json,
    })
}

pub fn prepare_run(cfg: &Value, req: &SandboxRequest, image_path: Option<&Path>) -> Result<PreparedRun, String> {
    let started = Instant::now();
    let mut ctx = resolve_ctx(cfg, req);
    let whitelist_ok = ctx.whitelist_only;
    let msg_trimmed = req.message.trim();
    let has_image_file = image_path.is_some();
    let empty_input = msg_trimmed.is_empty() && !has_image_file;
    let ignored: Vec<String> = cfg
        .get("ignored_keywords")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
                .collect()
        })
        .unwrap_or_default();
    let ignored_hit = !msg_trimmed.is_empty() && ignored.iter().any(|k| k == msg_trimmed);
    let gate_would_reply = ctx.gate_json.get("would_reply").and_then(|v| v.as_bool()).unwrap_or(false);
    let gate_reason = ctx.gate_json.get("reason").and_then(|v| v.as_str()).unwrap_or("").to_string();

    let mut block_reason = String::new();
    if !whitelist_ok {
        block_reason = if gate_reason.is_empty() {
            "仅支持调试白名单中的对象".to_string()
        } else {
            gate_reason
        };
    } else if empty_input {
        block_reason = "请输入测试消息或上传一张图片！".to_string();
    } else if ignored_hit {
        block_reason = "消息命中忽略关键词，真实机器人会忽略该消息".to_string();
    } else if !gate_would_reply {
        block_reason = if gate_reason.is_empty() {
            "不满足真实回复门禁".to_string()
        } else {
            gate_reason
        };
    }
    // Non-whitelisted objects can never bypass the gate, regardless of `force`.
    let blocked = !block_reason.is_empty() && (empty_input || !whitelist_ok || !req.force);

    let user_text = if blocked {
        String::new()
    } else if ctx.target.is_group {
        if msg_trimmed.is_empty() {
            String::new()
        } else {
            let speaker = if req.group_speaker.trim().is_empty() {
                "群成员"
            } else {
                req.group_speaker.trim()
            };
            format!("{}: {}", speaker, msg_trimmed)
        }
    } else {
        msg_trimmed.to_string()
    };

    let mut history_text = if req.use_db_history {
        ctx.history_text.clone()
    } else {
        String::new()
    };
    let mut sandbox_turns_used = 0usize;
    if !blocked {
        let turns_block = format_sandbox_turns(&req.turns, &ctx.target);
        if !turns_block.is_empty() {
            if !history_text.is_empty() {
                history_text.push_str("\n\n");
            }
            history_text.push_str(&turns_block);
            sandbox_turns_used = req.turns.len();
        }
    }

    let mut images: Vec<(String, String)> = Vec::new();
    let mut has_image = false;
    if !blocked {
        if let Some(path) = image_path {
            let (data_url, hash) = media::encode_image_file_to_data_url(path)
                .map_err(|e| format!("图片处理失败：{}", e))?;
            if !data_url.is_empty() {
                images.push((data_url, hash));
                has_image = true;
            }
        }
    }

    let prepared = if !whitelist_ok {
        None
    } else if blocked {
        Some(chat::prepare_prompt(cfg, &ctx.prompt_sender, "", &ctx.history_text))
    } else {
        Some(chat::prepare_prompt(cfg, &ctx.prompt_sender, &user_text, &history_text))
    };
    let config_json = match prepared.as_ref() {
        Some(p) => build_config_summary(cfg, &ctx.prompt_sender, p),
        None => empty_config_summary(),
    };
    if let Some(p) = prepared.as_ref() {
        append_config_warnings(p, &mut ctx.warnings);
    }
    if let Some(obj) = ctx.gate_json.as_object_mut() {
        obj.insert("warnings".into(), json!(ctx.warnings));
    }

    Ok(PreparedRun {
        target_json: ctx.target_json,
        gate_json: ctx.gate_json,
        config_json,
        history_db_count: ctx.db_count,
        history_db_chars: ctx.db_chars,
        sandbox_turns: sandbox_turns_used,
        prompt_sender: ctx.prompt_sender.clone(),
        user_text,
        prepared,
        images,
        has_image,
        blocked,
        blocked_reason: if blocked { block_reason } else { String::new() },
        started,
    })
}

fn sticker_base(global_enabled: bool, target_enabled: bool) -> Value {
    json!({
        "tag": "",
        "global_enabled": global_enabled,
        "target_enabled": target_enabled,
        "matched_name": "",
        "would_send": false,
        "note": "实际发送还受概率/冷却影响；沙盒不消耗冷却",
    })
}

fn diagnostics_payload(
    run: &PreparedRun,
    prepared: Option<&PreparedPrompt>,
    elapsed: f64,
    empty_reply: bool,
) -> Value {
    let (system_prompt, system_chars) = match prepared {
        Some(p) => (p.system_prompt.clone(), p.system_prompt.chars().count()),
        None => (String::new(), 0),
    };
    json!({
        "target": &run.target_json,
        "gate": &run.gate_json,
        "config": &run.config_json,
        "history": {
            "db_count": run.history_db_count,
            "db_chars": run.history_db_chars,
            "sandbox_turns": run.sandbox_turns,
        },
        "prompt": {
            "system_prompt": system_prompt,
            "system_chars": system_chars,
            "has_image": run.has_image,
        },
        "elapsed": elapsed,
        "empty_reply": empty_reply,
    })
}

pub async fn complete_run(cfg: &Value, run: PreparedRun) -> Value {
    let st_cfg = config::stickers_config(cfg);
    let global_enabled = st_cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
    let target_cfg = chat::lookup_target(cfg, &run.prompt_sender);
    let target_enabled = target_cfg
        .get("stickers_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let sticker_default = sticker_base(global_enabled, target_enabled);

    if run.blocked {
        let elapsed = round_to(run.started.elapsed().as_secs_f64(), 2);
        let diagnostics = diagnostics_payload(&run, run.prepared.as_ref(), elapsed, false);
        return json!({
            "blocked": true,
            "blocked_reason": run.blocked_reason,
            "error": "",
            "reply": "",
            "final_reply": "",
            "segments": [],
            "sticker": sticker_default,
            "diagnostics": diagnostics,
        });
    }

    let Some(prepared) = run.prepared.as_ref() else {
        let elapsed = round_to(run.started.elapsed().as_secs_f64(), 2);
        let diagnostics = diagnostics_payload(&run, None, elapsed, false);
        return json!({
            "blocked": true,
            "blocked_reason": "仅支持调试白名单中的对象",
            "error": "",
            "reply": "",
            "final_reply": "",
            "segments": [],
            "sticker": sticker_default,
            "diagnostics": diagnostics,
        });
    };

    let (api_key, _, _, _) = config::public_api(cfg);
    if api_key.trim().is_empty() {
        let elapsed = round_to(run.started.elapsed().as_secs_f64(), 2);
        let diagnostics = diagnostics_payload(&run, Some(prepared), elapsed, false);
        return json!({
            "blocked": false,
            "blocked_reason": "",
            "error": "请先在「设置 - AI 引擎」中填写 API Key 后再测试。",
            "reply": "",
            "final_reply": "",
            "segments": [],
            "sticker": sticker_default,
            "diagnostics": diagnostics,
        });
    }

    match chat::generate_ai_reply_with_prepared(cfg, prepared, &run.user_text, &run.images).await {
        Ok(ai) => {
            let reply_text = ai.text.trim().to_string();
            let sticker_tag = ai
                .sticker_tag
                .clone()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty());
            let include_prefix = cfg.get("include_prefix").and_then(|v| v.as_bool()).unwrap_or(false);
            let reply_prefix = cfg.get("reply_prefix").and_then(|v| v.as_str()).unwrap_or("[AI自动回复] ");
            let segments: Vec<String> = chat::split_reply_segments(&reply_text, chat::MAX_REPLY_SEGMENTS)
                .into_iter()
                .map(|seg| {
                    if include_prefix && !reply_prefix.is_empty() {
                        format!("{}{}", reply_prefix, seg)
                    } else {
                        seg
                    }
                })
                .collect();
            let final_reply = if reply_text.is_empty() && sticker_tag.is_some() {
                "（仅发送表情包）".to_string()
            } else {
                segments.join("\n")
            };
            let sticker = match &sticker_tag {
                Some(tag) => {
                    let matched = stickers::match_entry(tag);
                    let matched_name = matched
                        .as_ref()
                        .and_then(|e| e.get("name").and_then(|v| v.as_str()))
                        .unwrap_or("")
                        .to_string();
                    let would_send = global_enabled && target_enabled && matched.is_some();
                    json!({
                        "tag": tag,
                        "global_enabled": global_enabled,
                        "target_enabled": target_enabled,
                        "matched_name": matched_name,
                        "would_send": would_send,
                        "note": "实际发送还受概率/冷却影响；沙盒不消耗冷却",
                    })
                }
                None => sticker_default,
            };
            let empty_reply = reply_text.is_empty() && sticker_tag.is_none();
            let elapsed = round_to(run.started.elapsed().as_secs_f64(), 2);
            let diagnostics = diagnostics_payload(&run, Some(prepared), elapsed, empty_reply);
            json!({
                "blocked": false,
                "blocked_reason": "",
                "error": "",
                "reply": reply_text,
                "final_reply": final_reply,
                "segments": segments,
                "sticker": sticker,
                "diagnostics": diagnostics,
            })
        }
        Err(e) => {
            let elapsed = round_to(run.started.elapsed().as_secs_f64(), 2);
            let diagnostics = diagnostics_payload(&run, Some(prepared), elapsed, false);
            json!({
                "blocked": false,
                "blocked_reason": "",
                "error": format!("AI 请求失败：{}", e.message),
                "reply": "",
                "final_reply": "",
                "segments": [],
                "sticker": sticker_default,
                "diagnostics": diagnostics,
            })
        }
    }
}
