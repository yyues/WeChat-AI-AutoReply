//! Background daemon (`--bot`): DB polling, debounce, AI replies, send, and proactive drafts.

use crate::chat::{self, TargetInfo};
use crate::config;
use crate::db::{MessageRow, WeChatDb};
use crate::knowledge;
use crate::media;
use crate::paths;
use crate::platform;
use crate::proactive;
use crate::sender;
use crate::service::action_result;
use crate::stickers;
use crate::util::{json_string_list, now_unix, read_json_file, safe_int, truncate_chars, write_json_atomic};
use chrono::{Local, Timelike};
use parking_lot::Mutex;
use rand::Rng;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::sync::Arc;
use std::time::Duration;

pub fn bot_log(line: &str) {
    let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
    let full = format!("[{}] {}", ts, line);
    println!("{}", full);
    let path = paths::log_file();
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() > 5 * 1024 * 1024 {
            for i in (1..=3).rev() {
                let src = if i == 1 { path.clone() } else { std::path::PathBuf::from(format!("{}.{}", path.display(), i - 1)) };
                let dst = std::path::PathBuf::from(format!("{}.{}", path.display(), i));
                if src.exists() {
                    let _ = fs::rename(&src, &dst);
                }
            }
        }
    }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let _ = writeln!(f, "{}", full);
    }
}

fn bot_cfg() -> Value {
    let (cfg, err) = config::load_config();
    if let Some(e) = err {
        bot_log(&format!("⚠️ [配置] {}", e.lines().next().unwrap_or("")));
    }
    cfg
}

fn build_targets(db: &WeChatDb, cfg: &Value, log: bool) -> HashMap<String, TargetInfo> {
    let mut targets = HashMap::new();
    let whitelist_mode = cfg.get("whitelist_mode").and_then(|v| v.as_bool()).unwrap_or(true);
    if whitelist_mode {
        let wl = json_string_list(cfg, "whitelist");
        for entry in wl {
            let entry = entry.trim().to_string();
            if entry.is_empty() {
                continue;
            }
            let target = match chat::resolve_whitelist_entry(db, cfg, &entry) {
                Ok(t) => t,
                Err(e) => {
                    if log {
                        bot_log(&format!("⚠️ [白名单] {}，已跳过", e));
                    }
                    continue;
                }
            };
            if chat::blacklist_match(cfg, &target.username, &[target.display_name.as_str(), target.canonical.as_str()]) {
                continue;
            }
            targets.insert(target.username.clone(), target);
        }
    } else {
        let special: HashSet<&str> = [
            "filehelper", "weixin", "newsapp", "fmessage", "floatbottle", "medianote", "qmessage",
            "qqmail", "tmessage", "weibo", "brandservicesessionholder", "brandsessionholder", "notifymessage",
        ]
        .into_iter()
        .collect();
        for s in db.get_sessions(200) {
            let username = s.get("username").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            if username.is_empty()
                || username.contains("@chatroom")
                || username.starts_with("gh_")
                || special.contains(username.as_str())
            {
                continue;
            }
            let display = db.get_nickname(&username);
            if chat::blacklist_match(cfg, &username, &[display.as_str()]) {
                continue;
            }
            let display = if display.is_empty() || display == username { username.clone() } else { display };
            targets.insert(
                username.clone(),
                TargetInfo {
                    username: username.clone(),
                    canonical: display.clone(),
                    display_name: display.clone(),
                    send_name: display,
                    is_group: false,
                },
            );
        }
    }
    targets
}

struct PendingBatch {
    items: Vec<MessageRow>,
    last_arrival: f64,
    processing: bool,
}

fn build_item(
    db: &WeChatDb,
    cfg: &Value,
    target: &TargetInfo,
    msg: &MessageRow,
) -> Option<(String, Vec<(String, String)>, Option<(Value, Vec<u8>)>)> {
    let mtype = msg.msg_type.as_str();
    let enable_vision = cfg.get("enable_image_vision").and_then(|v| v.as_bool()).unwrap_or(true);
    let stickers_cfg = config::stickers_config(cfg);
    let collect_received = stickers_cfg
        .get("collect_received")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    let mut images = Vec::new();
    let mut text = String::new();
    let mut collected_sticker: Option<(Value, Vec<u8>)> = None;
    match mtype {
        "文本" => {
            text = chat::clean_group_content(&msg.content, &msg.sender_username);
            let ignored = cfg
                .get("ignored_keywords")
                .and_then(|v| v.as_array())
                .map(|arr| arr.iter().filter_map(|x| x.as_str().map(|s| s.trim().to_string())).collect::<Vec<_>>())
                .unwrap_or_default();
            if ignored.iter().any(|k| k == &text.trim()) {
                return None;
            }
            if text.trim().is_empty() {
                return None;
            }
        }
        "图片" | "动画表情" => {
            let collect = mtype == "动画表情" && collect_received;
            if enable_vision || collect {
                match db.load_message_image(&target.username, msg) {
                    Ok(bytes) => {
                        if collect {
                            match stickers::ingest_bytes(&bytes, None, "collected", Vec::new(), "") {
                                Ok((entry, true)) => collected_sticker = Some((entry, bytes.clone())),
                                Ok((_, false)) => {}
                                Err(e) => bot_log(&format!("⚠️ [表情包收集失败] 好友【{}】: {}", target.canonical, e)),
                            }
                        }
                        if enable_vision {
                            if let Ok((data_url, hash)) = media::encode_image_bytes_to_data_url(&bytes, 768, 85) {
                                if !data_url.is_empty() {
                                    images.push((data_url, hash));
                                }
                            }
                        }
                    }
                    Err(e) => bot_log(&format!("⚠️ [图片解密失败] 好友【{}】: {}", target.canonical, e)),
                }
            }
            if images.is_empty() {
                text = if mtype == "图片" { "[图片]".into() } else { "[动画表情]".into() };
            }
        }
        "语音" => text = chat::VOICE_PROMPT_TEXT.to_string(),
        "视频" => text = "[视频]".into(),
        "位置" => text = "[位置]".into(),
        "文件/链接/卡片" => {
            let title = chat::extract_xml_title(&msg.content);
            text = if title.is_empty() { "[文件/链接/卡片]".into() } else { format!("[分享] {}", title) };
        }
        "系统消息" | "音视频通话" => return None,
        other => text = format!("[{}]", if other.is_empty() { "消息" } else { other }),
    }
    if text.trim().is_empty() && images.is_empty() {
        return None;
    }
    Some((text, images, collected_sticker))
}

async fn reply_worker(
    db: Arc<WeChatDb>,
    target: TargetInfo,
    items: Vec<(MessageRow, String, Vec<(String, String)>)>,
    processing: Arc<Mutex<HashSet<String>>>,
) {
    let cfg = bot_cfg();
    let mut texts: Vec<String> = Vec::new();
    let mut images: Vec<(String, String)> = Vec::new();
    let mut before_seq = i64::MAX;
    for (msg, text, imgs) in &items {
        if !text.is_empty() {
            if target.is_group {
                let mut speaker = chat::load_group_member_names(&db, &target)
                    .get(&msg.sender_username)
                    .cloned()
                    .unwrap_or_else(|| {
                        let n = db.nickname_map();
                        n.get(&msg.sender_username).cloned().unwrap_or_else(|| msg.sender_username.clone())
                    });
                if speaker.is_empty() || speaker == db.wxid {
                    speaker = "群成员".to_string();
                }
                texts.push(format!("{}: {}", speaker, text));
            } else {
                texts.push(text.clone());
            }
        }
        images.extend(imgs.iter().cloned());
        before_seq = before_seq.min(msg.sort_seq);
    }
    if before_seq == i64::MAX {
        before_seq = 0;
    }
    let combined_text = texts.join("，").trim().to_string();
    if combined_text.is_empty() && images.is_empty() {
        processing.lock().remove(&target.username);
        return;
    }
    let history = chat::build_context_from_config(&db, &cfg, &target.username, Some(&target), before_seq);
    bot_log(&format!("🤖 [AI 生成] 好友【{}】收到消息：{}", target.canonical, truncate_chars(&combined_text, 80)));
    match chat::generate_ai_reply(&cfg, &target.canonical, &combined_text, &images, &history).await {
        Ok(reply) => {
            let reply_text = reply.text.trim().to_string();
            let sticker_tag = reply
                .sticker_tag
                .clone()
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty());
            if reply_text.is_empty() && sticker_tag.is_none() {
                bot_log(&format!("⚠️ [AI 空回复] 好友【{}】，本次不发送", target.canonical));
                processing.lock().remove(&target.username);
                return;
            }
            let include_prefix = cfg.get("include_prefix").and_then(|v| v.as_bool()).unwrap_or(false);
            let prefix = cfg.get("reply_prefix").and_then(|v| v.as_str()).unwrap_or("[AI自动回复] ");
            let segments: Vec<String> = chat::split_reply_segments(&reply_text, chat::MAX_REPLY_SEGMENTS)
                .into_iter()
                .map(|seg| {
                    if include_prefix && !prefix.is_empty() {
                        format!("{}{}", prefix, seg)
                    } else {
                        seg
                    }
                })
                .collect();
            if !segments.is_empty() {
                let delay = crate::util::safe_float(cfg.get("reply_delay_seconds"), 0.0, Some(0.0), Some(120.0));
                if delay > 0.0 {
                    tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                }
                let total = segments.len();
                let mut delivered_all = true;
                for (idx, segment) in segments.iter().enumerate() {
                    if idx > 0 {
                        // 模拟真人连续打字发送：多条之间随机停顿，避免机械固定间隔
                        let gap = rand::thread_rng().gen_range(0.5f64..1.5f64);
                        tokio::time::sleep(Duration::from_secs_f64(gap)).await;
                    }
                    let label = if total > 1 {
                        format!("（{}/{}）", idx + 1, total)
                    } else {
                        String::new()
                    };
                    bot_log(&format!(
                        "📤 [发送{}] 好友【{}】回复：{}",
                        label,
                        target.canonical,
                        truncate_chars(segment, 80)
                    ));
                    let send_name = target.send_name.clone();
                    let reply_for_send = segment.clone();
                    let send_res =
                        tokio::task::spawn_blocking(move || sender::send_reply(&send_name, &reply_for_send)).await;
                    let delivered = match send_res {
                        Ok((true, uncertain)) => {
                            if uncertain {
                                bot_log(&format!(
                                    "✅ [发送完成] 好友【{}】{}（气泡校验不确定，已按成功处理避免重发）",
                                    target.canonical, label
                                ));
                            } else {
                                bot_log(&format!("✅ [发送成功] 好友【{}】{}", target.canonical, label));
                            }
                            true
                        }
                        Ok((false, _)) => {
                            bot_log(&format!("🚫 [发送失败] 好友【{}】{}本次回复未送达。", target.canonical, label));
                            false
                        }
                        Err(e) => {
                            bot_log(&format!("🚫 [发送异常] 好友【{}】{}: {}", target.canonical, label, e));
                            false
                        }
                    };
                    if !delivered {
                        delivered_all = false;
                        break;
                    }
                }
                if !delivered_all {
                    if sticker_tag.is_some() {
                        bot_log(&format!("ℹ️ [表情包] 好友【{}】文本未全部送达，跳过表情包发送", target.canonical));
                    }
                    processing.lock().remove(&target.username);
                    return;
                }
            }
            if let Some(tag) = sticker_tag {
                send_sticker_flow(&db, &cfg, &target, &tag).await;
            }
        }
        Err(e) => {
            bot_log(&format!("⚠️ [AI 请求失败] 好友【{}】: {}", target.canonical, e.message));
        }
    }
    processing.lock().remove(&target.username);
}

async fn send_sticker_flow(db: &WeChatDb, cfg: &Value, target: &TargetInfo, tag: &str) {
    let st_cfg = config::stickers_config(cfg);
    if !st_cfg.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false) {
        return;
    }
    let target_cfg = chat::lookup_target(cfg, &target.canonical);
    let allowed = target_cfg
        .get("stickers_enabled")
        .and_then(|v| v.as_bool())
        .unwrap_or(true);
    if !allowed {
        bot_log(&format!("ℹ️ [表情包] 好友【{}】已关闭表情包，跳过发送（AI 选择：{}）", target.canonical, tag));
        return;
    }
    let Some(entry) = stickers::pick_for_send(cfg, &target.username, tag, true) else {
        bot_log(&format!(
            "ℹ️ [表情包] 好友【{}】本次不发表情包（冷却/概率未命中，或标签「{}」未匹配到可用表情）",
            target.canonical, tag
        ));
        return;
    };
    let path = stickers::entry_file_path(&entry);
    if !path.is_file() {
        bot_log(&format!("⚠️ [表情包] 表情文件不存在：{}", path.display()));
        return;
    }
    let delay = crate::util::safe_float(cfg.get("reply_delay_seconds"), 0.0, Some(0.0), Some(120.0));
    if delay > 0.0 {
        tokio::time::sleep(Duration::from_secs_f64(delay)).await;
    }
    let sticker_name = entry.get("name").and_then(|v| v.as_str()).unwrap_or("表情包").to_string();
    bot_log(&format!("📤 [发送表情包] 好友【{}】表情：{}（标签：{}）", target.canonical, sticker_name, tag));
    let prev_seq = db.latest_sort_seq(&target.username);
    let send_name = target.send_name.clone();
    let path_for_send = path.clone();
    let res = tokio::task::spawn_blocking(move || sender::send_sticker(&send_name, &path_for_send)).await;
    match res {
        Ok((true, _)) => {
            // Confirm delivery by polling the WeChat DB for a new self-sent image/sticker message.
            let mut verified = false;
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(200)).await;
                if let Ok(new_msgs) = db.get_new_messages(&target.username, prev_seq, 30) {
                    if new_msgs.iter().any(|m| {
                        !db.wxid.is_empty()
                            && m.sender_username == db.wxid
                            && (m.msg_type == "图片" || m.msg_type == "动画表情")
                    }) {
                        verified = true;
                        break;
                    }
                }
            }
            stickers::mark_sent(&target.username);
            if verified {
                bot_log(&format!("✅ [表情包发送成功] 好友【{}】：{}", target.canonical, sticker_name));
            } else {
                bot_log(&format!(
                    "✅ [表情包已提交] 好友【{}】：{}（数据库暂未回读到新图片消息）",
                    target.canonical, sticker_name
                ));
            }
        }
        Ok((false, _)) => {
            bot_log(&format!("🚫 [表情包发送失败] 好友【{}】：{}", target.canonical, sticker_name));
        }
        Err(e) => {
            bot_log(&format!("🚫 [表情包发送异常] 好友【{}】: {}", target.canonical, e));
        }
    }
}

// ---------------------------------------------------------------------------
// Proactive engine (daemon side)
// ---------------------------------------------------------------------------

async fn proactive_generate(
    db: &WeChatDb,
    cfg: &Value,
    contact: &str,
    plan: &Value,
    trigger: &str,
    targets: &HashMap<String, TargetInfo>,
) -> Result<(), String> {
    let target = targets
        .values()
        .find(|t| t.canonical == contact && !t.is_group)
        .cloned()
        .or_else(|| match chat::resolve_contact_target(db, contact) {
            Ok(t) if !t.is_group => Some(t),
            _ => None,
        });
    let Some(target) = target else {
        return Err(format!("未找到联系人会话：{}", contact));
    };
    let now = now_unix();
    let state_map = proactive::load_state();
    let state = state_map.get(contact).cloned().unwrap_or_else(|| json!({}));
    let context_count = safe_int(cfg.get("context_history_count"), 20, Some(5), Some(100)) as usize;
    let context_chars = safe_int(cfg.get("context_history_max_chars"), 3000, Some(500), Some(10000)) as usize;
    let context = chat::build_chat_context(db, &target.username, Some(&target), 0, context_count, context_chars, true);
    let base_prompt = chat::build_base_prompt_for(cfg, contact);
    let sent: Vec<Value> = state.get("sent").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let recent_initiations = proactive::format_recent_initiations(&sent);
    let timeline = proactive::build_timeline_notes(&state, now);
    let (system_prompt, user_prompt) =
        proactive::build_proactive_prompt(contact, plan, &base_prompt, &context, &recent_initiations, &timeline, now);
    let peer_before = state.get("last_peer_msg_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
    let raw = crate::ai::simple_chat(cfg, &system_prompt, &user_prompt, 0.8, 90).await?;
    let Some(decision) = proactive::parse_draft_decision(&raw) else {
        let mut all = proactive::load_state();
        let mut st = all.get(contact).cloned().unwrap_or_else(|| json!({}));
        st["last_decision"] = json!({"at": now, "should_send": false, "reason": "模型输出无法解析", "trigger": trigger});
        st["next_generate_at"] = json!(now + 1800.0);
        st["updated_at"] = json!(now);
        all[contact] = st;
        let _ = proactive::save_state(&all);
        return Ok(());
    };
    let should = decision.get("should_send").and_then(|v| v.as_bool()).unwrap_or(false);
    let reason = decision.get("reason").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let mut all = proactive::load_state();
    let mut st = all.get(contact).cloned().unwrap_or_else(|| json!({}));
    st["last_decision"] = json!({"at": now, "should_send": should, "reason": reason, "trigger": trigger});
    st["updated_at"] = json!(now);
    if !should {
        if trigger == "manual" {
            st["next_generate_at"] = json!(now + 600.0);
        } else {
            st["next_generate_at"] = json!(now + 7200.0);
        }
        all[contact] = st;
        let _ = proactive::save_state(&all);
        bot_log(&format!("🧠 [主动聊天] 【{}】本轮不发：{}", contact, reason));
        return Ok(());
    }
    let message = decision.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
    let recent_texts: Vec<String> = sent
        .iter()
        .filter_map(|s| s.get("text").and_then(|v| v.as_str()).map(|x| x.to_string()))
        .collect();
    let risk = proactive::check_draft_risk(&message, plan, &recent_texts);
    if !risk.is_empty() {
        st["last_block_reason"] = json!(risk);
        st["next_generate_at"] = json!(now + 4.0 * 3600.0);
        st["last_decision"] = json!({"at": now, "should_send": false, "reason": risk, "trigger": trigger});
        all[contact] = st;
        let _ = proactive::save_state(&all);
        bot_log(&format!("🚫 [主动聊天] 【{}】草稿被风控拦截：{}", contact, risk));
        return Ok(());
    }
    // Re-check whether the peer replied during generation.
    let latest_state = proactive::load_state();
    let latest_peer = latest_state
        .get(contact)
        .and_then(|v| v.get("last_peer_msg_at"))
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0);
    if latest_peer > peer_before {
        return Ok(());
    }
    let mut drafts = proactive::load_drafts();
    if proactive::pending_draft_for(&drafts, contact, now).is_some() {
        return Ok(());
    }
    let id_hex = uuid::Uuid::new_v4().simple().to_string();
    let draft = json!({
        "id": &id_hex[..12],
        "contact": contact,
        "username": target.username,
        "text": message,
        "reason": reason,
        "hook": decision.get("hook").cloned().unwrap_or(json!("")),
        "confidence": decision.get("confidence").cloned().unwrap_or(json!(0.0)),
        "stage": plan.get("stage").cloned().unwrap_or(json!("初识破冰")),
        "status": "pending",
        "created_at": now,
        "created_at_text": Local::now().format("%Y-%m-%d %H:%M").to_string(),
        "updated_at": now,
        "note": "",
    });
    drafts.push(draft);
    if drafts.len() > proactive::DRAFT_KEEP_LIMIT {
        let drop_n = drafts.len() - proactive::DRAFT_KEEP_LIMIT;
        drafts.drain(0..drop_n);
    }
    let _ = proactive::save_drafts(&drafts);
    st["next_generate_at"] = json!(now + 3600.0);
    st["last_block_reason"] = json!("");
    all[contact] = st;
    let _ = proactive::save_state(&all);
    bot_log(&format!("📝 [主动聊天] 已为【{}】生成待确认草稿：{}", contact, message));
    Ok(())
}

async fn handle_proactive_commands(
    db: Arc<WeChatDb>,
    cfg: &Value,
    targets: &HashMap<String, TargetInfo>,
) {
    let commands = proactive::pop_commands();
    for cmd in commands {
        let action = cmd.get("action").and_then(|v| v.as_str()).unwrap_or("");
        match action {
            "generate" => {
                let contact = cmd.get("contact").and_then(|v| v.as_str()).unwrap_or("").trim();
                let pro = proactive::normalize_proactive_config_value(cfg.get("proactive"));
                let plan = pro
                    .get("contacts")
                    .and_then(|v| v.get(contact))
                    .cloned()
                    .unwrap_or(Value::Null);
                if plan.is_null() {
                    bot_log(&format!("⚠️ [主动聊天] 手动生成失败：联系人【{}】未配置计划", contact));
                    continue;
                }
                if let Err(e) = proactive_generate(&db, cfg, contact, &plan, "manual", targets).await {
                    bot_log(&format!("⚠️ [主动聊天] 手动生成失败：【{}】{}", contact, e));
                }
            }
            "approve" | "reject" => {
                let draft_id = cmd.get("draft_id").and_then(|v| v.as_str()).unwrap_or("");
                let mut drafts = proactive::load_drafts();
                let Some(idx) = drafts
                    .iter()
                    .position(|d| d.get("id").and_then(|v| v.as_str()) == Some(draft_id))
                else {
                    continue;
                };
                if drafts[idx].get("status").and_then(|v| v.as_str()) != Some("pending") {
                    continue;
                }
                let contact = drafts[idx].get("contact").and_then(|v| v.as_str()).unwrap_or("").to_string();
                if action == "reject" {
                    drafts[idx]["status"] = json!("rejected");
                    drafts[idx]["note"] = json!("已跳过");
                    drafts[idx]["updated_at"] = json!(now_unix());
                    let _ = proactive::save_drafts(&drafts);
                    bot_log(&format!("⏭️ [主动聊天] 已跳过【{}】的草稿", contact));
                    continue;
                }
                let cmd_text = cmd.get("text").and_then(|v| v.as_str()).unwrap_or("");
                let draft_text = drafts[idx].get("text").and_then(|v| v.as_str()).unwrap_or("");
                let text = proactive::clean_draft_message(if !cmd_text.trim().is_empty() { cmd_text } else { draft_text });
                if text.is_empty() {
                    continue;
                }
                let username = drafts[idx].get("username").and_then(|v| v.as_str()).unwrap_or("").to_string();
                let target = targets
                    .values()
                    .find(|t| t.canonical == contact || (!username.is_empty() && t.username == username))
                    .cloned();
                let Some(target) = target else {
                    drafts[idx]["status"] = json!("failed");
                    drafts[idx]["note"] = json!("未找到联系人会话");
                    drafts[idx]["updated_at"] = json!(now_unix());
                    let _ = proactive::save_drafts(&drafts);
                    bot_log(&format!("❌ [主动聊天] 发送失败：未找到联系人会话【{}】", contact));
                    continue;
                };
                drafts[idx]["status"] = json!("sending");
                drafts[idx]["text"] = json!(text);
                drafts[idx]["updated_at"] = json!(now_unix());
                let _ = proactive::save_drafts(&drafts);
                let send_name = target.send_name.clone();
                let send_text = text.clone();
                let res = tokio::task::spawn_blocking(move || sender::send_reply(&send_name, &send_text)).await;
                let (ok, uncertain) = match res {
                    Ok((ok, uncertain)) => (ok, uncertain),
                    Err(_) => (false, false),
                };
                let mut drafts = proactive::load_drafts();
                if let Some(d) = drafts.iter_mut().find(|d| d.get("id").and_then(|v| v.as_str()) == Some(draft_id)) {
                    let now = now_unix();
                    d["updated_at"] = json!(now);
                    if !ok && !uncertain {
                        d["status"] = json!("pending");
                        d["note"] = json!("发送未成功，可再次确认发送");
                    } else {
                        d["status"] = json!("sent");
                        d["note"] = json!(if uncertain { "已提交，回读验真未确认" } else { "已发送并回读验真" });
                    }
                }
                let _ = proactive::save_drafts(&drafts);
                if ok || uncertain {
                    let now = now_unix();
                    let mut all = proactive::load_state();
                    let mut st = all.get(&contact).cloned().unwrap_or_else(|| json!({}));
                    let was_awaiting = st.get("awaiting_reply").and_then(|v| v.as_bool()).unwrap_or(false);
                    let prev_unanswered = st.get("unanswered").and_then(|v| v.as_i64()).unwrap_or(0);
                    st["unanswered"] = json!(if was_awaiting { prev_unanswered + 1 } else { 1 });
                    st["awaiting_reply"] = json!(true);
                    st["backed_off"] = json!(false);
                    st["last_initiated_at"] = json!(now);
                    st["cooldown_until"] = json!(0.0);
                    st["last_block_reason"] = json!("");
                    let min_gap = proactive::normalize_proactive_config_value(cfg.get("proactive"))
                        .get("contacts")
                        .and_then(|v| v.get(&contact))
                        .and_then(|v| v.get("min_gap_hours"))
                        .and_then(|v| v.as_f64())
                        .unwrap_or(20.0);
                    st["next_generate_at"] = json!(now + min_gap * 3600.0);
                    let mut sent = st.get("sent").and_then(|v| v.as_array()).cloned().unwrap_or_default();
                    sent.push(json!({
                        "at": now,
                        "date": Local::now().format("%Y-%m-%d").to_string(),
                        "text": text.clone(),
                        "hook": drafts.iter().find(|d| d.get("id").and_then(|v| v.as_str()) == Some(draft_id)).and_then(|d| d.get("hook")).cloned().unwrap_or(json!("")),
                    }));
                    if sent.len() > 20 {
                        let drop_n = sent.len() - 20;
                        sent.drain(0..drop_n);
                    }
                    st["sent"] = json!(sent);
                    st["updated_at"] = json!(now);
                    all[contact.as_str()] = st;
                    let _ = proactive::save_state(&all);
                    bot_log(&format!("✅ [主动聊天] 已发送【{}】的草稿：{}", contact, text));
                } else {
                    bot_log(&format!("❌ [主动聊天] 发送【{}】的草稿失败", contact));
                }
            }
            _ => {}
        }
    }
}

async fn proactive_loop(db: Arc<WeChatDb>, targets: Arc<Mutex<HashMap<String, TargetInfo>>>) {
    let mut last_cleanup = 0.0f64;
    loop {
        let cfg = bot_cfg();
        let target_snapshot = targets.lock().clone();
        handle_proactive_commands(db.clone(), &cfg, &target_snapshot).await;
        let pro = proactive::normalize_proactive_config_value(cfg.get("proactive"));
        let enabled = pro.get("enabled").and_then(|v| v.as_bool()).unwrap_or(false);
        let now = now_unix();
        if now - last_cleanup > 60.0 {
            cleanup_drafts(now);
            last_cleanup = now;
        }
        if enabled {
            let contacts = pro.get("contacts").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let quiet = pro.get("quiet_hours").cloned().unwrap_or(json!(["23:00", "08:00"]));
            for (contact, plan) in contacts {
                let state_map = proactive::load_state();
                let state = state_map.get(&contact).cloned().unwrap_or_else(|| json!({}));
                let gate = proactive::evaluate_gate(now, &plan, &state, &quiet);
                if !gate.allowed {
                    if gate.cooldown_until > now {
                        let mut all = proactive::load_state();
                        let mut st = all.get(&contact).cloned().unwrap_or_else(|| json!({}));
                        if st.get("cooldown_until").and_then(|v| v.as_f64()).unwrap_or(0.0) < gate.cooldown_until {
                            st["cooldown_until"] = json!(gate.cooldown_until);
                            st["backed_off"] = json!(true);
                            st["last_block_reason"] = json!(gate.reason);
                            st["updated_at"] = json!(now);
                            all[&contact] = st;
                            let _ = proactive::save_state(&all);
                        }
                        continue;
                    }
                    let mut all = proactive::load_state();
                    let mut st = all.get(&contact).cloned().unwrap_or_else(|| json!({}));
                    if st.get("last_block_reason").and_then(|v| v.as_str()).unwrap_or("") != gate.reason {
                        st["last_block_reason"] = json!(gate.reason);
                        st["updated_at"] = json!(now);
                        all[&contact] = st;
                        let _ = proactive::save_state(&all);
                    }
                    continue;
                }
                let next_generate = state.get("next_generate_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
                if next_generate > now {
                    continue;
                }
                let drafts = proactive::load_drafts();
                if proactive::pending_draft_for(&drafts, &contact, now).is_some() {
                    continue;
                }
                if let Err(e) = proactive_generate(&db, &cfg, &contact, &plan, "auto", &target_snapshot).await {
                    bot_log(&format!("⚠️ [主动聊天] 自动生成失败【{}】: {}", contact, e));
                }
            }
        }
        let interval = pro.get("check_interval_seconds").and_then(|v| v.as_f64()).unwrap_or(20.0).max(5.0);
        tokio::time::sleep(Duration::from_secs_f64(interval)).await;
    }
}

fn cleanup_drafts(now: f64) {
    let mut drafts = proactive::load_drafts();
    let mut changed = false;
    for d in drafts.iter_mut() {
        let status = d.get("status").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let created = d.get("created_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
        if status == "sending" && now - d.get("updated_at").and_then(|v| v.as_f64()).unwrap_or(created) > 120.0 {
            d["status"] = json!("pending");
            d["note"] = json!("发送状态已过期，已恢复为待确认");
            d["updated_at"] = json!(now);
            changed = true;
        } else if status == "pending" && now - created > proactive::DRAFT_TTL_SECONDS {
            d["status"] = json!("expired");
            d["note"] = json!("超过 24 小时未确认，草稿自动作废");
            d["updated_at"] = json!(now);
            changed = true;
        }
    }
    if drafts.len() > proactive::DRAFT_KEEP_LIMIT {
        let drop_n = drafts.len() - proactive::DRAFT_KEEP_LIMIT;
        drafts.drain(0..drop_n);
        changed = true;
    }
    if changed {
        let _ = proactive::save_drafts(&drafts);
    }
}

fn on_peer_message(contact: &str, text: &str) {
    let now = now_unix();
    let mut all = proactive::load_state();
    let mut st = all.get(contact).cloned().unwrap_or_else(|| json!({}));
    st["awaiting_reply"] = json!(false);
    st["unanswered"] = json!(0);
    st["backed_off"] = json!(false);
    st["last_peer_msg_at"] = json!(now);
    st["last_peer_text"] = json!(truncate_chars(text.trim(), 80));
    st["cooldown_until"] = json!(0.0);
    st["next_generate_at"] = json!(0.0);
    st["updated_at"] = json!(now);
    all[contact] = st;
    let _ = proactive::save_state(&all);
    let mut drafts = proactive::load_drafts();
    let mut changed = false;
    for d in drafts.iter_mut() {
        if d.get("contact").and_then(|v| v.as_str()) == Some(contact)
            && d.get("status").and_then(|v| v.as_str()) == Some("pending")
        {
            d["status"] = json!("expired");
            d["note"] = json!("对方已回复，草稿自动作废");
            d["updated_at"] = json!(now);
            changed = true;
        }
    }
    if changed {
        let _ = proactive::save_drafts(&drafts);
    }
}

// ---------------------------------------------------------------------------
// Main loop
// ---------------------------------------------------------------------------

pub async fn run_bot() {
    let _ = paths::workspace_dir();
    let pid_path = paths::pid_file();
    let _ = fs::write(&pid_path, std::process::id().to_string());
    bot_log(&format!("🚀 微信 AI 守护进程已启动 (PID: {}, Rust 版)", std::process::id()));

    let stop_flag = Arc::new(Mutex::new(false));
    let _ = stop_flag;
    let mut targets: Arc<Mutex<HashMap<String, TargetInfo>>> = Arc::new(Mutex::new(HashMap::new()));
    let mut watermarks: HashMap<String, i64> = HashMap::new();
    let mut pending: HashMap<String, PendingBatch> = HashMap::new();
    let mut prepared_items: HashMap<String, Vec<(MessageRow, String, Vec<(String, String)>)>> = HashMap::new();
    let processing: Arc<Mutex<HashSet<String>>> = Arc::new(Mutex::new(HashSet::new()));

    let mut db: Option<Arc<WeChatDb>> = None;
    let mut last_resolve = 0.0f64;
    let mut last_poll = 0.0f64;
    let mut proactive_started = false;

    loop {
        let cfg = bot_cfg();
        let now = now_unix();
        // (Re)open DB when unavailable.
        if db.is_none() {
            match WeChatDb::open(&cfg) {
                Ok(opened) => {
                    let arc = Arc::new(opened);
                    let initial_targets = build_targets(&arc, &cfg, true);
                    for t in initial_targets.values() {
                        let latest = arc.latest_sort_seq(&t.username);
                        watermarks.insert(t.username.clone(), latest);
                    }
                    bot_log(&format!("📚 [数据库] 已连接，当前监听 {} 个会话", initial_targets.len()));
                    *targets.lock() = initial_targets;
                    db = Some(arc.clone());
                    last_resolve = now;
                    if !proactive_started {
                        proactive_started = true;
                        let pro_db = arc.clone();
                        let pro_targets = targets.clone();
                        tokio::spawn(async move { proactive_loop(pro_db, pro_targets).await });
                    }
                }
                Err(e) => {
                    bot_log(&format!("⚠️ [数据库] 打开失败：{}（5 秒后重试）", e));
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    continue;
                }
            }
        }
        let Some(db_arc) = db.clone() else { continue };
        // Refresh targets periodically or when whitelist config changes.
        let resolve_refresh = cfg
            .get("wechat_source")
            .and_then(|v| v.get("resolve_refresh_seconds"))
            .and_then(|v| v.as_f64())
            .unwrap_or(30.0)
            .max(5.0);
        if now - last_resolve >= resolve_refresh {
            let refreshed = build_targets(&db_arc, &cfg, false);
            let mut map = targets.lock();
            for t in refreshed.values() {
                watermarks.entry(t.username.clone()).or_insert_with(|| db_arc.latest_sort_seq(&t.username));
            }
            *map = refreshed;
            last_resolve = now;
        }

        // Poll new messages for every target (throttled by wechat_source.interval).
        let interval = cfg
            .get("wechat_source")
            .and_then(|v| v.get("interval"))
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0)
            .clamp(0.5, 10.0);
        if now - last_poll >= interval {
            last_poll = now;
            let target_snapshot = targets.lock().clone();
            for target in target_snapshot.values() {
                let since = *watermarks.get(&target.username).unwrap_or(&0);
                let new_msgs = match db_arc.get_new_messages(&target.username, since, 200) {
                    Ok(v) => v,
                    Err(e) => {
                        bot_log(&format!("⚠️ [监听] 读取【{}】消息失败：{}", target.canonical, e));
                        continue;
                    }
                };
                if new_msgs.is_empty() {
                    continue;
                }
                for msg in new_msgs {
                    watermarks.insert(target.username.clone(), msg.sort_seq);
                    if !db_arc.wxid.is_empty() && msg.sender_username == db_arc.wxid {
                        continue;
                    }
                    if let Some((text, images, new_sticker)) = build_item(&db_arc, &cfg, target, &msg) {
                        if let Some((entry, bytes)) = new_sticker {
                            let id = entry.get("id").and_then(|v| v.as_str()).unwrap_or("").to_string();
                            bot_log(&format!(
                                "🖼️ [表情包] 已自动收集好友【{}】发来的表情包（id={}）",
                                target.canonical, id
                            ));
                            let st_cfg = config::stickers_config(&cfg);
                            let auto_tag = st_cfg.get("auto_tag").and_then(|v| v.as_bool()).unwrap_or(true);
                            let (api_key, _, _, _) = config::public_api(&cfg);
                            if auto_tag && !id.is_empty() && !api_key.trim().is_empty() {
                                let tag_cfg = cfg.clone();
                                let tag_id = id.clone();
                                tokio::spawn(async move {
                                    match stickers::auto_tag_entry(&tag_cfg, &tag_id, &bytes).await {
                                        Ok(()) => bot_log(&format!("🏷️ [表情包] 已自动打标签（id={}）", tag_id)),
                                        Err(e) => bot_log(&format!("⚠️ [表情包] 自动打标签失败（id={}）: {}", tag_id, e)),
                                    }
                                });
                            }
                        }
                        if msg.msg_type == "文本" {
                            on_peer_message(&target.canonical, &text);
                        } else {
                            on_peer_message(&target.canonical, &format!("[{}]", msg.msg_type));
                        }
                        prepared_items.entry(target.username.clone()).or_default().push((msg, text, images));
                        let entry = pending.entry(target.username.clone()).or_insert_with(|| PendingBatch {
                            items: Vec::new(),
                            last_arrival: 0.0,
                            processing: false,
                        });
                        entry.last_arrival = now_unix();
                    }
                }
            }
        }

        // Debounced batch flush.
        let debounce = cfg.get("reply_debounce_seconds").and_then(|v| v.as_f64()).unwrap_or(0.8).clamp(0.0, 5.0);
        let now2 = now_unix();
        let flush_users: Vec<String> = pending
            .iter()
            .filter(|(u, b)| {
                let has_items = prepared_items.get(*u).map(|v| !v.is_empty()).unwrap_or(false);
                has_items && now2 - b.last_arrival >= debounce && !processing.lock().contains(*u)
            })
            .map(|(u, _)| u.clone())
            .collect();
        for username in flush_users {
            let items = prepared_items.remove(&username).unwrap_or_default();
            if items.is_empty() {
                continue;
            }
            let Some(target) = targets.lock().get(&username).cloned() else { continue };
            processing.lock().insert(username.clone());
            if let Some(b) = pending.get_mut(&username) {
                b.items.clear();
            }
            let db_task = db_arc.clone();
            let proc_set = processing.clone();
            tokio::spawn(async move {
                reply_worker(db_task, target, items, proc_set).await;
            });
        }

        tokio::time::sleep(Duration::from_millis(120)).await;
    }
}

pub fn _cleanup_on_exit() {
    let _ = fs::remove_file(paths::pid_file());
}

#[allow(dead_code)]
fn _unused() {
    let _ = read_json_file(std::path::Path::new(""));
    let _ = write_json_atomic(std::path::Path::new(""), &Value::Null);
    let _ = action_result("", "", "");
    let _ = platform::pid_alive(0);
    let _ = knowledge::manager().list_documents();
    let _ = Local::now().hour();
}
