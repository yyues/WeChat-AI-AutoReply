//! Chat analysis (single + batch), checkpointing, and sandbox testing.

use crate::ai;
use crate::chat;
use crate::config;
use crate::db::WeChatDb;
use crate::knowledge;
use crate::paths;
use crate::prompts;
use crate::service::{batch_report_from_state, AppService};
use crate::util::{now_unix, now_unix_i64, read_json_file, safe_int, write_json_atomic};
use chrono::Local;
use regex::Regex;
use serde_json::{json, Value};
use sha1::{Digest, Sha1};
use std::sync::Arc;
use std::time::Duration;

fn sha1_hex(data: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(data.as_bytes());
    hex::encode(hasher.finalize())
}

fn classify_stage(message: &str) -> &'static str {
    if message.contains("准备") {
        "准备中"
    } else if message.contains("恢复断点") {
        "恢复断点"
    } else if message.contains("读取聊天记录") {
        "读取聊天记录"
    } else if message.contains("分段解析") {
        "分段解析"
    } else if message.contains("API 重试") {
        "API 重试"
    } else if message.contains("AI 分析") || message.contains("合并") {
        "AI 分析"
    } else {
        "解析中"
    }
}

fn checkpoint_file() -> std::path::PathBuf {
    paths::analyze_checkpoint_file()
}

fn load_checkpoint() -> Value {
    read_json_file(&checkpoint_file()).unwrap_or(Value::Null)
}

fn save_checkpoint(value: &Value) {
    let _ = write_json_atomic(&checkpoint_file(), value);
}

fn clear_checkpoint() {
    let _ = std::fs::remove_file(checkpoint_file());
}

fn analyze_resume_info(friend: &str) -> Value {
    let cp = load_checkpoint();
    if cp.is_null() {
        return json!({"available": false, "friend": "", "done": 0, "total": 0, "merge_done": 0});
    }
    let cp_friend = cp
        .get("identity")
        .and_then(|v| v.get("friend"))
        .and_then(|v| v.as_str())
        .unwrap_or("");
    if cp_friend != friend {
        return json!({"available": false, "friend": friend, "done": 0, "total": 0, "merge_done": 0});
    }
    let chunks = cp.get("chunks").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let done = chunks.iter().filter(|c| !c.is_null()).count();
    let merge_done = cp
        .get("merged_parts")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    json!({
        "available": done > 0 || merge_done > 0,
        "friend": cp_friend,
        "done": done,
        "total": chunks.len(),
        "merge_done": merge_done,
    })
}

fn existing_profile_for_ai(cfg: &Value, friend: &str) -> String {
    let _ = cfg;
    let map = knowledge::manager().list_contact_profiles();
    let Some(profile) = map.get(friend).or_else(|| {
        map.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(friend))
            .map(|(_, v)| v)
    }) else {
        return String::new();
    };
    let view = json!({
        "persona": profile.get("persona").cloned().unwrap_or(json!("")),
        "basic_info": profile.get("basic_info").cloned().unwrap_or(json!("")),
        "cautions": profile.get("cautions").cloned().unwrap_or(json!("")),
        "events": profile.get("events").cloned().unwrap_or(json!([])),
    });
    format!("\n\n已有档案（仅供合并参考，请在其基础上补全，保留已有事实）：\n{}", view)
}

async fn chat_with_retry(cfg: &Value, system_prompt: &str, user_text: &str, temperature: f64) -> Result<String, String> {
    let mut last_err = String::new();
    for attempt in 0..3 {
        match ai::simple_chat(cfg, system_prompt, user_text, temperature, 180).await {
            Ok(text) => return Ok(text),
            Err(e) => {
                last_err = e;
                if attempt < 2 {
                    tokio::time::sleep(Duration::from_secs(3)).await;
                }
            }
        }
    }
    Err(last_err)
}

fn split_transcript_chunks(lines: &[String], chunk_chars: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut buf = String::new();
    for line in lines {
        let add = line.chars().count() + if buf.is_empty() { 0 } else { 1 };
        if !buf.is_empty() && buf.chars().count() + add > chunk_chars {
            chunks.push(std::mem::take(&mut buf));
        }
        if !buf.is_empty() {
            buf.push('\n');
        }
        if line.chars().count() > chunk_chars {
            for part in line.chars().collect::<Vec<_>>().chunks(chunk_chars) {
                if !buf.is_empty() {
                    chunks.push(std::mem::take(&mut buf));
                }
                chunks.push(part.iter().collect());
            }
        } else {
            buf.push_str(line);
        }
    }
    if !buf.trim().is_empty() {
        chunks.push(buf);
    }
    chunks
}

fn combined_json_text(value: &Value) -> String {
    value.to_string()
}

async fn run_single_analysis(svc: Arc<AppService>, friend: String, range: String, prompt_override: String) {
    let result: Result<(usize, bool), String> = async {
        let cfg = svc.config_snapshot();
        let (api_key, _, model, _) = config::public_api(&cfg);
        if api_key.trim().is_empty() {
            return Err("请先在设置中配置 API Key".to_string());
        }
        let analyze_prompt = {
            let p = if !prompt_override.trim().is_empty() {
                prompt_override.trim().to_string()
            } else {
                let stored = cfg.get("chat_analyze_prompt").and_then(|v| v.as_str()).unwrap_or("");
                if stored.trim().is_empty() { prompts::DEFAULT_CHAT_ANALYZE_PROMPT.to_string() } else { stored.trim().to_string() }
            };
            p.replace("{friend}", &friend)
        };
        let range_key = chat::normalize_chat_analyze_range(&range);
        let chunk_chars = safe_int(cfg.get("chat_analyze_chunk_chars"), 12000, Some(2000), Some(60000)) as usize;
        let max_chunks = safe_int(cfg.get("chat_analyze_max_chunks"), 40, Some(1), Some(200)) as usize;
        let max_messages = safe_int(cfg.get("chat_analyze_max_messages"), 50000, Some(100), Some(200000)) as usize;
        let chunk_prompt_tpl = cfg
            .get("chat_analyze_chunk_prompt")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(prompts::DEFAULT_CHAT_ANALYZE_CHUNK_PROMPT)
            .to_string();
        let merge_prompt_tpl = cfg
            .get("chat_analyze_merge_prompt")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or(prompts::DEFAULT_CHAT_ANALYZE_MERGE_PROMPT)
            .to_string();

        svc.set_analyze_message("📖 正在读取聊天记录...");
        let db = WeChatDb::open(&cfg)?;
        let target = chat::resolve_contact_target(&db, &friend)?;
        let lines = chat::collect_chat_lines_by_range(&db, &target, &range_key, max_messages);
        if lines.is_empty() {
            return Err(format!("未读取到【{}】在所选时间范围内的聊天记录", friend));
        }
        let transcript = lines.join("\n");
        let existing_text = existing_profile_for_ai(&cfg, &friend);
        let existing_profile = knowledge::manager()
            .list_contact_profiles()
            .get(&friend)
            .cloned()
            .unwrap_or_else(|| json!({}));

        let final_ai: Value;
        let mut added_events = 0usize;
        if transcript.chars().count() <= 20000 {
            svc.set_analyze_message("🤖 正在调用 AI 分析聊天记录...");
            let user_text = format!(
                "{}{}",
                if existing_text.is_empty() { String::new() } else { existing_text.trim_start().to_string() + "\n\n" },
                format!("聊天记录（按时间从旧到新）：\n{}", transcript)
            );
            let raw = chat_with_retry(&cfg, &analyze_prompt, &user_text, 0.3).await?;
            final_ai = prompts::parse_profile_analysis(&raw)?;
        } else {
            let mut chunks = split_transcript_chunks(&lines, chunk_chars);
            if chunks.len() > max_chunks {
                chunks = chunks[chunks.len() - max_chunks..].to_vec();
            }
            let identity = json!({
                "friend": friend,
                "range_key": range_key,
                "model": model,
                "prompt_hash": sha1_hex(&analyze_prompt),
                "chunk_prompt_hash": sha1_hex(&chunk_prompt_tpl),
                "merge_prompt_hash": sha1_hex(&merge_prompt_tpl),
                "chunk_chars": chunk_chars,
                "max_chunks": max_chunks,
                "max_messages": max_messages,
            });
            let mut cp = load_checkpoint();
            if cp.get("identity") != Some(&identity) {
                cp = json!({"identity": identity, "chunks": vec![Value::Null; chunks.len()], "merged_parts": []});
                save_checkpoint(&cp);
            }
            let done_before = cp.get("chunks").and_then(|v| v.as_array()).map(|a| a.iter().filter(|c| !c.is_null()).count()).unwrap_or(0);
            if done_before > 0 {
                svc.set_analyze_message(&format!("♻️ 正在从断点恢复（已完成 {}/{} 段）...", done_before, chunks.len()));
            }
            let total = chunks.len();
            let mut summaries: Vec<Value> = Vec::new();
            for (i, chunk) in chunks.iter().enumerate() {
                let hash = sha1_hex(chunk);
                let existing_summary = cp
                    .get("chunks")
                    .and_then(|v| v.get(i))
                    .cloned()
                    .filter(|v| v.get("hash").and_then(|h| h.as_str()) == Some(hash.as_str()))
                    .and_then(|v| v.get("summary").cloned());
                if let Some(s) = existing_summary {
                    summaries.push(s);
                    continue;
                }
                svc.set_analyze_message(&format!("📖 正在分段解析... 第 {}/{} 批", i + 1, total));
                let sys = chunk_prompt_tpl
                    .replace("{friend}", &friend)
                    .replace("{index}", &(i + 1).to_string())
                    .replace("{total}", &total.to_string());
                let raw = chat_with_retry(&cfg, &sys, chunk, 0.3).await?;
                let parsed = match prompts::parse_profile_analysis(&raw) {
                    Ok(v) => v,
                    Err(e) if e.contains("内容为空") => {
                        json!({"persona": "", "basic_info": "", "cautions": "", "events": []})
                    }
                    Err(e) => return Err(e),
                };
                summaries.push(parsed.clone());
                if let Some(arr) = cp.get_mut("chunks").and_then(|v| v.as_array_mut()) {
                    while arr.len() < total {
                        arr.push(Value::Null);
                    }
                    arr[i] = json!({"hash": hash, "summary": parsed});
                }
                save_checkpoint(&cp);
            }
            // Merge summaries in batches if they are too long.
            let mut merged_texts: Vec<String> = summaries.iter().map(combined_json_text).collect();
            loop {
                let combined = merged_texts.join("\n");
                if combined.chars().count() <= 18000 || merged_texts.len() <= 1 {
                    break;
                }
                let mut groups: Vec<String> = Vec::new();
                let mut cur = String::new();
                for text in &merged_texts {
                    if !cur.is_empty() && cur.chars().count() + text.chars().count() + 2 > 15000 {
                        groups.push(std::mem::take(&mut cur));
                    }
                    if !cur.is_empty() {
                        cur.push_str("\n\n");
                    }
                    cur.push_str(text);
                }
                if !cur.is_empty() {
                    groups.push(cur);
                }
                svc.set_analyze_message(&format!("🤖 正在合并 {} 段解析结果...", groups.len()));
                let mut next = Vec::new();
                for group in groups {
                    let sys = merge_prompt_tpl
                        .replace("{friend}", &friend)
                        .replace("{count}", &total.to_string());
                    let raw = chat_with_retry(&cfg, &sys, &group, 0.3).await?;
                    let parsed = prompts::parse_profile_analysis(&raw)?;
                    next.push(combined_json_text(&parsed));
                }
                merged_texts = next;
            }
            svc.set_analyze_message("🤖 正在生成最终联系人档案...");
            let summary = merged_texts.join("\n");
            let user_text = format!(
                "以下是分段提取结果的汇总，请合并去重并输出最终 JSON 档案：\n{}{}",
                summary,
                if existing_text.is_empty() { String::new() } else { format!("\n\n{}", existing_text.trim()) }
            );
            let raw = chat_with_retry(&cfg, &analyze_prompt, &user_text, 0.3).await?;
            final_ai = prompts::parse_profile_analysis(&raw)?;
            // update merged_parts checkpoint before clearing, for diagnostics
            cp["merged_parts"] = json!([summary]);
            save_checkpoint(&cp);
        }

        let (merged_profile, added, updated) = prompts::merge_profile_analysis(&existing_profile, &final_ai);
        added_events = added;
        knowledge::manager().upsert_contact_profile(&friend, &merged_profile)?;
        clear_checkpoint();
        let _ = updated;
        Ok((added_events, true))
    }
    .await;

    match result {
        Ok((added, _)) => {
            svc.finish_analyze("ok", &format!("已自动完善【{}】的联系人档案（新增 {} 条事件）", friend, added));
        }
        Err(err) => {
            svc.finish_analyze("error", &format!("{}", err));
        }
    }
}

impl AppService {
    pub fn analyze_state(&self) -> Value {
        let st = self.analyze.lock();
        json!({"busy": st.busy, "status": st.status, "friend": st.friend, "message": st.message})
    }

    pub fn set_analyze_message(&self, message: &str) {
        self.analyze.lock().message = message.to_string();
    }

    pub fn finish_analyze(&self, status: &str, message: &str) {
        let mut st = self.analyze.lock();
        st.busy = false;
        st.status = status.to_string();
        st.message = message.to_string();
        let friend = st.friend.clone();
        drop(st);
        let prefix = if status == "ok" { "✅" } else { "❌" };
        self.log_operation("AI 解析聊天记录", &format!("{} {} | {}", prefix, friend, message));
    }

    pub fn analyze_status(&self) -> Value {
        self.analyze_state()
    }

    pub fn analyze_payload(&self) -> Value {
        let cfg = self.config_snapshot();
        let state = self.analyze.lock().clone();
        let batch_busy = self.batch.lock().busy;
        let prompt = {
            let s = cfg.get("chat_analyze_prompt").and_then(|v| v.as_str()).unwrap_or("");
            if s.trim().is_empty() { prompts::DEFAULT_CHAT_ANALYZE_PROMPT.to_string() } else { s.to_string() }
        };
        let range = cfg
            .get("chat_analyze_time_range")
            .and_then(|v| v.as_str())
            .unwrap_or("1y")
            .to_string();
        json!({
            "prompt": prompt,
            "time_range": chat::normalize_chat_analyze_range(&range),
            "default_prompt": prompts::DEFAULT_CHAT_ANALYZE_PROMPT,
            "ranges": prompts::analyze_ranges_json(),
            "whitelist": cfg.get("whitelist").cloned().unwrap_or(json!([])),
            "busy": state.busy,
            "status_text": state.message,
            "status": state.status,
            "friend": state.friend,
            "resume": analyze_resume_info(&state.friend),
            "batch_busy": batch_busy,
        })
    }

    /// Start analysis for a single friend. Spawns the worker on the Tokio runtime.
    pub async fn start_chat_analyze(
        self: &Arc<Self>,
        friend: &str,
        time_range: &str,
        prompt: &str,
        from_batch: bool,
    ) -> Result<Value, String> {
        let friend = friend.trim().to_string();
        if friend.is_empty() {
            return Err("好友备注名不能为空".into());
        }
        {
            let state = self.analyze.lock();
            if state.busy {
                return Err("当前已有解析任务正在进行，请等待完成".into());
            }
        }
        if !from_batch && self.batch.lock().busy {
            return Err("批量解析正在进行中，请等待完成".into());
        }
        let cfg = self.config_snapshot();
        let (api_key, _, _, _) = config::public_api(&cfg);
        if api_key.trim().is_empty() {
            return Err("请先在设置中配置 API Key".into());
        }
        let range = chat::normalize_chat_analyze_range(time_range);
        let prompt_text = prompt.trim().to_string();
        let cfg_clone = cfg.clone();
        let _ = self.update_config(|c| {
            if !prompt_text.is_empty() {
                c["chat_analyze_prompt"] = json!(prompt_text);
            }
            c["chat_analyze_time_range"] = json!(range);
            Ok(())
        });
        {
            let mut state = self.analyze.lock();
            state.busy = true;
            state.status = String::new();
            state.friend = friend.clone();
            state.message = "准备中...".to_string();
        }
        self.log_operation("开始 AI 解析", &format!("好友={} 范围={}", friend, range));
        let svc = Arc::clone(self);
        let friend_task = friend.clone();
        let range_task = range.clone();
        let prompt_task = prompt_text.clone();
        let cfg_task = cfg_clone;
        let _ = cfg_task;
        tokio::spawn(async move {
            run_single_analysis(svc, friend_task, range_task, prompt_task).await;
        });
        Ok(json!({"ok": true}))
    }

    pub fn analyze_batch_status(&self) -> Value {
        let b = self.batch.lock();
        json!({
            "busy": b.busy,
            "total": b.total,
            "done": b.done,
            "ok": b.ok,
            "failed": b.failed,
            "current": b.current,
            "started_at": b.started_at,
            "finished_at": b.finished_at,
            "message": b.message,
            "stall_threshold": b.stall_threshold,
            "items": b.items,
            "stall_log": b.stall_log,
        })
    }

    fn save_batch_report(&self) {
        let b = self.batch.lock();
        let report = batch_report_from_state(
            b.total, b.done, b.ok, b.failed, b.started_at, b.finished_at, &b.message, &b.items, &b.stall_log,
        );
        drop(b);
        let _ = write_json_atomic(&paths::batch_report_file(), &report);
    }

    pub async fn start_batch_analyze(
        self: &Arc<Self>,
        friends_input: &Value,
        time_range: &str,
        prompt: &str,
    ) -> Result<Value, String> {
        let mut friends: Vec<String> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        match friends_input {
            Value::Array(arr) => {
                for item in arr {
                    if let Some(name) = item.as_str() {
                        let n = name.trim();
                        if !n.is_empty() && seen.insert(n.to_lowercase()) {
                            friends.push(n.to_string());
                        }
                    }
                }
            }
            Value::String(s) => {
                for part in Regex::new(r"[,，、;；\n\r\t]+").unwrap().split(s) {
                    let n = part.trim();
                    if !n.is_empty() && seen.insert(n.to_lowercase()) {
                        friends.push(n.to_string());
                    }
                }
            }
            _ => {}
        }
        if friends.is_empty() {
            return Err("请至少选择一个好友或群聊".into());
        }
        if self.analyze.lock().busy {
            return Err("当前有解析任务正在进行，请等待完成".into());
        }
        if self.batch.lock().busy {
            return Err("批量解析正在进行中".into());
        }
        let cfg = self.config_snapshot();
        let (api_key, _, _, _) = config::public_api(&cfg);
        if api_key.trim().is_empty() {
            return Err("请先在设置中配置 API Key".into());
        }
        let range = chat::normalize_chat_analyze_range(time_range);
        let prompt_text = prompt.trim().to_string();
        let _ = self.update_config(|c| {
            if !prompt_text.is_empty() {
                c["chat_analyze_prompt"] = json!(prompt_text);
            }
            c["chat_analyze_time_range"] = json!(range);
            Ok(())
        });
        let items: Vec<Value> = friends
            .iter()
            .map(|f| {
                json!({
                    "friend": f,
                    "status": "pending",
                    "stage": "排队中",
                    "message": "等待解析",
                    "history": [],
                    "stalls": [],
                })
            })
            .collect();
        {
            let mut b = self.batch.lock();
            b.busy = true;
            b.total = friends.len();
            b.done = 0;
            b.ok = 0;
            b.failed = 0;
            b.current = String::new();
            b.started_at = now_unix();
            b.finished_at = 0.0;
            b.message = format!("批量解析中... 共 {} 位", friends.len());
            b.stall_threshold = 60.0;
            b.items = items.clone();
            b.stall_log = Vec::new();
        }
        self.save_batch_report();
        self.log_operation("开始批量 AI 解析", &format!("共 {} 位", friends.len()));
        let total_friends = friends.len();
        let svc = Arc::clone(self);
        let range_task = range.clone();
        let prompt_task = prompt_text.clone();
        tokio::spawn(async move {
            let total = total_friends;
            let mut ok_count = 0usize;
            let mut failed_count = 0usize;
            for (i, friend) in friends.iter().enumerate() {
                let started = now_unix();
                {
                    let mut b = svc.batch.lock();
                    b.current = friend.clone();
                    if let Some(item) = b.items.get_mut(i) {
                        item["status"] = json!("running");
                        item["stage"] = json!("准备中");
                        item["message"] = json!("准备解析");
                        item["started_at"] = json!(started);
                        item["updated_at"] = json!(started);
                        let hist = item.get_mut("history").and_then(|v| v.as_array_mut());
                        if let Some(hist) = hist {
                            hist.push(json!({"at": started, "stage": "准备中", "message": "准备解析"}));
                            if hist.len() > 200 {
                                let drop_n = hist.len() - 200;
                                hist.drain(0..drop_n);
                            }
                        }
                    }
                }
                svc.save_batch_report();
                let launch = svc.start_chat_analyze(friend, &range_task, &prompt_task, true).await;
                if let Err(err) = launch {
                    failed_count += 1;
                    let mut b = svc.batch.lock();
                    b.done += 1;
                    b.failed += 1;
                    if let Some(item) = b.items.get_mut(i) {
                        item["status"] = json!("error");
                        item["stage"] = json!("启动失败");
                        item["message"] = json!(err);
                        item["error"] = json!(err);
                        item["finished_at"] = json!(now_unix());
                    }
                    drop(b);
                    svc.save_batch_report();
                    continue;
                }
                let mut last_stage = String::new();
                let mut last_change = now_unix();
                let mut stall_marked = false;
                loop {
                    tokio::time::sleep(Duration::from_millis(400)).await;
                    let st = svc.analyze_state();
                    let busy = st.get("busy").and_then(|v| v.as_bool()).unwrap_or(false);
                    let message = st.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
                    let stage = classify_stage(&message).to_string();
                    let now = now_unix();
                    {
                        let mut b = svc.batch.lock();
                        let stall_threshold = b.stall_threshold;
                        if let Some(item) = b.items.get_mut(i) {
                            item["message"] = json!(message);
                            item["elapsed"] = json!((now - started).round());
                            item["updated_at"] = json!(now);
                            if stage != last_stage {
                                item["stage"] = json!(stage);
                                if let Some(hist) = item.get_mut("history").and_then(|v| v.as_array_mut()) {
                                    hist.push(json!({"at": now, "stage": stage, "message": message}));
                                    if hist.len() > 200 {
                                        let drop_n = hist.len() - 200;
                                        hist.drain(0..drop_n);
                                    }
                                }
                                last_stage = stage.clone();
                                last_change = now;
                                stall_marked = false;
                            } else if busy && !stall_marked && now - last_change >= stall_threshold {
                                let secs = (now - last_change).round();
                                let stall = json!({
                                    "at": now, "friend": friend, "stage": stage,
                                    "message": message, "seconds": secs, "elapsed": (now - started).round()
                                });
                                if let Some(stalls) = item.get_mut("stalls").and_then(|v| v.as_array_mut()) {
                                    stalls.push(stall.clone());
                                }
                                b.stall_log.push(stall);
                                stall_marked = true;
                            }
                        }
                    }
                    if !busy {
                        let status = st.get("status").and_then(|v| v.as_str()).unwrap_or("error").to_string();
                        let final_msg = st.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
                        let success = status == "ok";
                        if success {
                            ok_count += 1;
                        } else {
                            failed_count += 1;
                        }
                        let mut b = svc.batch.lock();
                        b.done += 1;
                        if success {
                            b.ok += 1;
                        } else {
                            b.failed += 1;
                        }
                        if let Some(item) = b.items.get_mut(i) {
                            item["status"] = json!(if success { "ok" } else { "error" });
                            item["stage"] = json!(if success { "完成" } else { "失败" });
                            item["message"] = json!(final_msg);
                            if !success {
                                item["error"] = json!(final_msg);
                            }
                            item["finished_at"] = json!(now_unix());
                            item["elapsed"] = json!((now_unix() - started).round());
                        }
                        drop(b);
                        svc.save_batch_report();
                        break;
                    }
                    // Safety: if analyze task vanished without changing state (should not happen), avoid infinite loop.
                    if now - started > 3600.0 {
                        failed_count += 1;
                        {
                            let mut b = svc.batch.lock();
                            b.done += 1;
                            b.failed += 1;
                            if let Some(item) = b.items.get_mut(i) {
                                item["status"] = json!("error");
                                item["stage"] = json!("超时");
                                item["message"] = json!("解析超时");
                                item["error"] = json!("解析超时");
                                item["finished_at"] = json!(now);
                            }
                        }
                        break;
                    }
                }
                let _ = ok_count;
            }
            {
                let mut b = svc.batch.lock();
                b.busy = false;
                b.finished_at = now_unix();
                b.current = String::new();
                for item in b.items.iter_mut() {
                    if item.get("status").and_then(|v| v.as_str()) == Some("pending") {
                        item["status"] = json!("skipped");
                        item["stage"] = json!("未执行");
                        item["message"] = json!("未执行");
                    }
                }
                b.message = format!("批量解析完成：成功 {} 位，失败 {} 位，共 {} 位", ok_count, failed_count, total);
            }
            svc.save_batch_report();
            let msg = format!("批量解析完成：成功 {} 位，失败 {} 位，共 {} 位", ok_count, failed_count, total);
            svc.log_operation("批量 AI 解析完成", &msg);
        });
        Ok(json!({"ok": true, "total": total_friends}))
    }
}

#[allow(dead_code)]
fn _unused() {
    let _ = now_unix_i64();
    let _ = Local::now();
}
