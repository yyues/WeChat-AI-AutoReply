//! Control-center service state and operations (port of `web_service.py`).

use crate::config;
use crate::knowledge;
use crate::paths;
use crate::platform;
use crate::proactive;
use crate::prompts;
use crate::skills;
use crate::stickers;
use crate::util::{
    clean_name_list, json_bool, json_f64, json_i64, json_str, json_string_list, now_unix, round_to,
    safe_float, safe_int, truncate_chars, write_json_atomic,
};
use chrono::Local;
use parking_lot::Mutex;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::fs;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

const MAX_LOG_READ_BYTES: u64 = 65536;
const DEFAULT_ANALYZE_MESSAGE: &str = "待选择好友/群聊并解析聊天记录";

pub struct ConfigState {
    pub data: Value,
    pub load_error: Option<String>,
}

#[derive(Clone)]
pub struct AnalyzeState {
    pub busy: bool,
    pub status: String,
    pub friend: String,
    pub message: String,
}

impl Default for AnalyzeState {
    fn default() -> Self {
        AnalyzeState {
            busy: false,
            status: String::new(),
            friend: String::new(),
            message: DEFAULT_ANALYZE_MESSAGE.to_string(),
        }
    }
}

pub struct BatchState {
    pub busy: bool,
    pub total: usize,
    pub done: usize,
    pub ok: usize,
    pub failed: usize,
    pub current: String,
    pub started_at: f64,
    pub finished_at: f64,
    pub message: String,
    pub stall_threshold: f64,
    pub items: Vec<Value>,
    pub stall_log: Vec<Value>,
}

impl Default for BatchState {
    fn default() -> Self {
        BatchState {
            busy: false,
            total: 0,
            done: 0,
            ok: 0,
            failed: 0,
            current: String::new(),
            started_at: 0.0,
            finished_at: 0.0,
            message: String::new(),
            stall_threshold: 60.0,
            items: Vec::new(),
            stall_log: Vec::new(),
        }
    }
}

pub struct AppService {
    pub config: Mutex<ConfigState>,
    pub status: Mutex<Value>,
    pub monitoring: AtomicBool,
    pub log_gen: AtomicU64,
    pub bot_action_lock: Mutex<()>,
    pub analyze: Mutex<AnalyzeState>,
    pub batch: Mutex<BatchState>,
    pub bot_log_lock: Mutex<()>,
}

impl AppService {
    pub fn new() -> Arc<Self> {
        let (data, load_error) = config::load_config();
        let svc = Arc::new(AppService {
            config: Mutex::new(ConfigState { data, load_error }),
            status: Mutex::new(json!({
                "wx_text": "检测中...",
                "wx_state": "idle",
                "wx_offscreen": false,
                "bot_text": "检测中...",
                "bot_state": "idle",
                "bot_running": false,
                "bot_pid": null,
                "bot_paused": false,
            })),
            monitoring: AtomicBool::new(true),
            log_gen: AtomicU64::new(0),
            bot_action_lock: Mutex::new(()),
            analyze: Mutex::new(AnalyzeState::default()),
            batch: Mutex::new(BatchState::default()),
            bot_log_lock: Mutex::new(()),
        });
        svc.migrate_legacy_profiles_to_kb();
        svc.restore_batch_report();
        svc
    }

    // ------------------------------------------------------------------
    // Config helpers
    // ------------------------------------------------------------------

    pub fn config_snapshot(&self) -> Value {
        self.config.lock().data.clone()
    }

    pub fn config_error(&self) -> Option<String> {
        self.config.lock().load_error.clone()
    }

    pub fn save_config_data(&self, data: &Value) -> Result<(), String> {
        config::save_config_to(&paths::config_file(), data)
    }

    /// Clone current config, mutate it, persist atomically; roll back on failure.
    pub fn update_config<F>(&self, f: F) -> Result<Value, String>
    where
        F: FnOnce(&mut Value) -> Result<(), String>,
    {
        let mut guard = self.config.lock();
        let old = guard.data.clone();
        let mut next = old.clone();
        f(&mut next)?;
        config::save_config_to(&paths::config_file(), &next)?;
        guard.data = next.clone();
        Ok(next)
    }

    pub fn migrate_legacy_profiles_to_kb(&self) {
        let mut cfg = self.config_snapshot();
        if cfg.get("knowledge_base").is_none() {
            return;
        }
        let kb = knowledge::manager();
        let mut changed = false;

        let self_profiles = kb.list_self_profiles();
        let default_persona_cfg = cfg
            .get("default_persona")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let default_persona = if default_persona_cfg.is_empty() { "默认".to_string() } else { default_persona_cfg };

        if self_profiles.is_empty() {
            let prompt = {
                let s = json_str(&cfg, "system_prompt");
                if s.trim().is_empty() { prompts::DEFAULT_PROMPTS[0].1.to_string() } else { s }
            };
            let _ = kb.upsert_self_profile(
                &default_persona,
                &json!({"prompt": prompt, "basic_info": "", "cautions": ""}),
            );
            changed = true;
        }
        let self_profiles = kb.list_self_profiles();
        let chosen_default = if self_profiles.contains_key(&default_persona) {
            default_persona.clone()
        } else {
            self_profiles.keys().next().cloned().unwrap_or_default()
        };
        if !chosen_default.is_empty() && chosen_default != default_persona {
            cfg["default_persona"] = json!(chosen_default);
            changed = true;
        }
        let current_default = cfg.get("default_persona").and_then(|v| v.as_str()).unwrap_or("默认").to_string();
        if let Some(prof) = self_profiles.get(&current_default) {
            let prompt = prof.get("prompt").and_then(|v| v.as_str()).unwrap_or("");
            if !prompt.is_empty() && json_str(&cfg, "system_prompt") != prompt {
                cfg["system_prompt"] = json!(prompt);
                changed = true;
            }
        }

        // Legacy friend_personas / friend_skills -> contact profiles.
        let contact_profiles = kb.list_contact_profiles();
        let mut legacy_names: HashSet<String> = HashSet::new();
        if let Some(fp) = cfg.get("friend_personas").and_then(|v| v.as_object()) {
            for (name, persona) in fp {
                let old_persona = persona.as_str().unwrap_or("").trim().to_string();
                let skills_val = cfg
                    .get("friend_skills")
                    .and_then(|v| v.get(name))
                    .cloned()
                    .unwrap_or(json!([]));
                let skills_list = clean_name_list(&skills_val);
                if old_persona.is_empty() && skills_list.is_empty() {
                    continue;
                }
                legacy_names.insert(name.clone());
                if contact_profiles.contains_key(name) {
                    continue;
                }
                let profile = json!({
                    "my_persona": "",
                    "persona": old_persona,
                    "basic_info": "",
                    "cautions": "",
                    "events": [],
                    "skills": skills_list,
                });
                let _ = kb.upsert_contact_profile(name, &profile);
                changed = true;
            }
        }
        if let Some(fs_map) = cfg.get("friend_skills").and_then(|v| v.as_object()) {
            for (name, skills_val) in fs_map {
                if legacy_names.contains(name) || contact_profiles.contains_key(name) {
                    continue;
                }
                let skills_list = clean_name_list(skills_val);
                if skills_list.is_empty() {
                    continue;
                }
                let profile = json!({
                    "my_persona": "",
                    "persona": "",
                    "basic_info": "",
                    "cautions": "",
                    "events": [],
                    "skills": skills_list,
                });
                let _ = kb.upsert_contact_profile(name, &profile);
                changed = true;
            }
        }

        // Per-target skills now bind to whitelist target_configs; move legacy contact-profile skills over.
        let mut target_configs = cfg
            .get("target_configs")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        let mut migrated_skills = false;
        for (name, prof) in kb.list_contact_profiles() {
            let skills = clean_name_list(prof.get("skills").unwrap_or(&Value::Null));
            if skills.is_empty() {
                continue;
            }
            let entry = target_configs.entry(name.clone()).or_insert_with(|| {
                json!({
                    "kind": "",
                    "username": "",
                    "my_persona": "",
                    "custom_replies": [],
                    "member_profiles": [],
                    "skills": [],
                    "stickers_enabled": true,
                })
            });
            let has_skills = entry
                .get("skills")
                .and_then(|v| v.as_array())
                .map(|a| !a.is_empty())
                .unwrap_or(false);
            if !has_skills {
                entry["skills"] = json!(skills);
            }
            let mut next = prof.clone();
            next["skills"] = json!([]);
            let _ = kb.upsert_contact_profile(&name, &next);
            migrated_skills = true;
        }
        if migrated_skills {
            cfg["target_configs"] = Value::Object(target_configs);
            changed = true;
        }

        let analyze_prompt = json_str(&cfg, "chat_analyze_prompt");
        if analyze_prompt.starts_with("你是微信聊天风格分析师") {
            cfg["chat_analyze_prompt"] = json!(prompts::DEFAULT_CHAT_ANALYZE_PROMPT);
            changed = true;
        }
        for legacy_key in ["friend_personas", "friend_skills", "prompt_preset", "custom_prompt"] {
            if cfg.as_object().map(|m| m.contains_key(legacy_key)).unwrap_or(false) {
                cfg.as_object_mut().unwrap().remove(legacy_key);
                changed = true;
            }
        }
        if changed {
            let _ = self.update_config(|c| {
                *c = cfg.clone();
                Ok(())
            });
        }
    }

    // ------------------------------------------------------------------
    // Logs
    // ------------------------------------------------------------------

    pub fn append_log(&self, line: &str) {
        let _guard = self.bot_log_lock.lock();
        let path = paths::log_file();
        let _ = rotate_log_if_needed(&path);
        if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{}", line);
        }
    }

    pub fn log_operation(&self, action: &str, detail: &str) {
        let ts = Local::now().format("%Y-%m-%d %H:%M:%S");
        let line = if detail.trim().is_empty() {
            format!("[{}] 🖥️ [控制中心] {}", ts, action)
        } else {
            format!("[{}] 🖥️ [控制中心] {} | {}", ts, action, detail)
        };
        self.append_log(&line);
    }

    pub fn log_snapshot(&self) -> (String, u64, u64) {
        let path = paths::log_file();
        let gen = self.log_gen.load(Ordering::SeqCst);
        let Ok(meta) = fs::metadata(&path) else {
            return (String::new(), 0, gen);
        };
        let size = meta.len();
        let mut start = size.saturating_sub(MAX_LOG_READ_BYTES);
        let mut text = String::new();
        if let Ok(mut f) = fs::File::open(&path) {
            if start > 0 && f.seek(SeekFrom::Start(start)).is_ok() {
                let mut buf = Vec::new();
                if f.read_to_end(&mut buf).is_ok() {
                    if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                        start += pos as u64 + 1;
                        buf = buf[pos + 1..].to_vec();
                    }
                    text = String::from_utf8_lossy(&buf).replace("\r\n", "\n").replace('\r', "\n");
                }
            } else if f.read_to_end(&mut Vec::new()).is_ok() {
                let _ = f.seek(SeekFrom::Start(0));
                let mut buf = Vec::new();
                let _ = f.read_to_end(&mut buf);
                text = String::from_utf8_lossy(&buf).replace("\r\n", "\n").replace('\r', "\n");
                start = 0;
            }
        }
        let _ = start;
        (text, size, gen)
    }

    pub fn read_logs(&self, offset: u64, gen: u64) -> (String, u64, u64, bool) {
        let path = paths::log_file();
        let current_gen = self.log_gen.load(Ordering::SeqCst);
        if current_gen != gen {
            let (text, offset, g) = self.log_snapshot();
            return (text, offset, g, true);
        }
        let Ok(meta) = fs::metadata(&path) else {
            return (String::new(), 0, gen, false);
        };
        let size = meta.len();
        let mut start = offset;
        if size < offset {
            start = 0;
        } else if size - offset > MAX_LOG_READ_BYTES {
            start = size - MAX_LOG_READ_BYTES;
        }
        let Ok(mut f) = fs::File::open(&path) else {
            return (String::new(), start, gen, false);
        };
        if f.seek(SeekFrom::Start(start)).is_err() {
            return (String::new(), start, gen, false);
        }
        let mut buf = Vec::new();
        if f.read_to_end(&mut buf).is_err() {
            return (String::new(), start, gen, false);
        }
        if start > 0 && size - offset > MAX_LOG_READ_BYTES {
            if let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                start += pos as u64 + 1;
                buf = buf[pos + 1..].to_vec();
            }
        }
        let text = String::from_utf8_lossy(&buf).replace("\r\n", "\n").replace('\r', "\n");
        (text, size, gen, false)
    }

    pub fn clear_logs(&self) -> Result<(), String> {
        let path = paths::log_file();
        let mut f = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&path)
            .map_err(|e| format!("清空日志失败: {}", e))?;
        let _ = f.flush();
        self.log_gen.fetch_add(1, Ordering::SeqCst);
        self.log_operation("清空日志", "");
        Ok(())
    }

    pub fn open_log_file(&self) -> Value {
        let path = paths::log_file();
        let _ = fs::OpenOptions::new().create(true).append(true).open(&path);
        let _ = std::process::Command::new("explorer").arg(&path).spawn();
        action_result("", "", "")
    }

    // ------------------------------------------------------------------
    // Status monitor
    // ------------------------------------------------------------------

    pub fn start_monitors(self: &Arc<Self>) {
        let svc = Arc::clone(self);
        std::thread::spawn(move || {
            let mut tick: u64 = 0;
            while svc.monitoring.load(Ordering::SeqCst) {
                let st = svc.compute_status(tick);
                *svc.status.lock() = st;
                tick += 1;
                for _ in 0..15 {
                    if !svc.monitoring.load(Ordering::SeqCst) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        });
    }

    pub fn compute_status(&self, tick: u64) -> Value {
        let mut wx_text = "检测中...".to_string();
        let mut wx_state = "idle".to_string();
        let mut wx_offscreen = false;
        let mut is_iconic = false;
        let mut hwnd_opt = None;
        match platform::get_wechat_hwnd(tick % 10 == 0) {
            Some((hwnd, ver)) => {
                hwnd_opt = Some(hwnd);
                if let Some(rect) = platform::window_rect(hwnd) {
                    is_iconic = platform::is_iconic(hwnd);
                    wx_offscreen = !is_iconic && platform::is_rect_offscreen(&rect);
                    wx_text = format!("正常连接 (WeChat {}.x, HWND: {})", ver, platform::hwnd_to_isize(hwnd));
                    wx_state = "ok".to_string();
                } else {
                    wx_text = "未检测到窗口 (请先登录打开微信)".to_string();
                    wx_state = "error".to_string();
                }
            }
            None => {
                wx_text = "未检测到窗口 (请先登录打开微信)".to_string();
                wx_state = "error".to_string();
            }
        }
        let (running, pid) = self.bot_running_info();
        let (bot_text, bot_state) = if running {
            if hwnd_opt.is_some() && is_iconic {
                (format!("已暂停 (PID: {} · 微信已最小化)", pid.unwrap_or(0)), "paused")
            } else {
                (format!("正在运行 (PID: {})", pid.unwrap_or(0)), "ok")
            }
        } else {
            ("未启动（请将左侧消息列表滑至顶层，防漏识别）".to_string(), "idle")
        };
        json!({
            "wx_text": wx_text,
            "wx_state": wx_state,
            "wx_offscreen": wx_offscreen,
            "bot_text": bot_text,
            "bot_state": bot_state,
            "bot_running": running,
            "bot_pid": pid,
            "bot_paused": bot_state == "paused",
        })
    }

    pub fn get_status(&self) -> Value {
        self.status.lock().clone()
    }

    // ------------------------------------------------------------------
    // Bot process lifecycle
    // ------------------------------------------------------------------

    fn pid_is_our_bot(&self, pid: u32) -> bool {
        if !platform::pid_alive(pid) {
            return false;
        }
        let exe = platform::process_image_name(pid);
        if exe.is_empty() {
            return false;
        }
        if exe.contains("python") {
            return true;
        }
        if let Ok(cur) = std::env::current_exe() {
            let cur_name = cur
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            let cur_lower = cur.to_string_lossy().to_lowercase();
            if exe == cur_lower || (!cur_name.is_empty() && exe.ends_with(&cur_name)) {
                return true;
            }
        }
        false
    }

    pub fn bot_pid(&self) -> Option<u32> {
        let pid = platform::read_pid_file(&paths::pid_file())?;
        if self.pid_is_our_bot(pid) {
            Some(pid)
        } else {
            let _ = fs::remove_file(paths::pid_file());
            None
        }
    }

    pub fn bot_running_info(&self) -> (bool, Option<u32>) {
        match self.bot_pid() {
            Some(pid) => (true, Some(pid)),
            None => (false, None),
        }
    }

    fn kill_bot_now(&self) {
        if let Some(pid) = self.bot_pid() {
            platform::kill_pid(pid);
            for _ in 0..20 {
                if !platform::pid_alive(pid) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            if platform::pid_alive(pid) {
                platform::kill_pid(pid);
            }
        }
        let _ = fs::remove_file(paths::pid_file());
    }

    pub fn start_bot(&self) -> Value {
        let guard = match self.bot_action_lock.try_lock() {
            Some(g) => g,
            None => return action_result("info", "请稍候", "上一次操作尚未完成"),
        };
        self.kill_bot_now();
        std::thread::sleep(Duration::from_millis(300));
        let exe = match std::env::current_exe() {
            Ok(e) => e,
            Err(e) => return action_result("error", "启动失败", &format!("无法定位程序路径: {}", e)),
        };
        let ws = paths::workspace_dir();
        if let Err(e) = platform::spawn_bot_process(&exe, &ws) {
            self.log_operation("启动后台失败", &e);
            return action_result("error", "启动失败", &e);
        }
        let mut pid = None;
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(150));
            if let Some(p) = self.bot_pid() {
                pid = Some(p);
                break;
            }
        }
        drop(guard);
        if let Some(p) = pid {
            self.log_operation("启动后台", &format!("PID={}", p));
            action_result("success", "启动成功", &format!("后台 AI 守护进程已启动 (PID: {})", p))
        } else {
            self.log_operation("启动后台异常", "进程未保持运行");
            action_result("error", "启动异常", "后台进程启动后未能保持运行，请查看日志")
        }
    }

    pub fn stop_bot(&self) -> Value {
        let guard = match self.bot_action_lock.try_lock() {
            Some(g) => g,
            None => return action_result("info", "请稍候", "上一次操作尚未完成"),
        };
        self.kill_bot_now();
        std::thread::sleep(Duration::from_millis(300));
        drop(guard);
        let restored = self.restore_wechat_from_offscreen(false).is_some();
        self.log_operation("停止后台", if restored { "已停止并还原微信窗口" } else { "已停止" });
        if restored {
            action_result("info", "已停止", "后台 AI 守护进程已停止，并已还原微信窗口")
        } else {
            action_result("info", "已停止", "后台 AI 守护进程已停止")
        }
    }

    pub fn restart_bot(&self) -> Value {
        let stop = self.stop_bot();
        let _ = stop;
        self.start_bot()
    }

    // ------------------------------------------------------------------
    // WeChat offscreen
    // ------------------------------------------------------------------

    fn move_wechat_offscreen(&self, hwnd: windows::Win32::Foundation::HWND, rect: &platform::WinRect, is_iconic: bool) {
        if !is_iconic && !platform::is_rect_offscreen(rect) && rect.width() >= 400 && rect.height() >= 300 {
            let saved = json!([rect.left, rect.top, rect.width(), rect.height()]);
            let _ = self.update_config(|c| {
                c["saved_window_rect"] = saved.clone();
                Ok(())
            });
        } else if is_iconic {
            if let Some(norm_rect) = platform::get_wechat_normal_rect(hwnd) {
                let _ = self.update_config(|c| {
                    c["saved_window_rect"] = json!(norm_rect);
                    Ok(())
                });
            }
        }
        let cfg = self.config_snapshot();
        let (_, _, w, h) = platform::sanitize_window_rect(cfg.get("saved_window_rect"));
        let (off_x, off_y) = platform::compute_offscreen_origin(w, h);
        platform::move_wechat_offscreen(hwnd, off_x, off_y, w, h);
        if is_iconic {
            std::thread::sleep(Duration::from_millis(60));
            let offscreen = platform::window_rect(hwnd)
                .map(|r| platform::is_rect_offscreen(&r))
                .unwrap_or(false);
            if platform::is_iconic(hwnd) || !offscreen {
                platform::move_wechat_offscreen(hwnd, off_x, off_y, w, h);
            }
        }
    }

    fn restore_wechat_from_offscreen(&self, bring_to_front: bool) -> Option<(i32, i32, i32, i32)> {
        let (hwnd, _) = platform::get_wechat_hwnd(false)?;
        let rect = platform::window_rect(hwnd)?;
        if platform::is_iconic(hwnd) || !platform::is_rect_offscreen(&rect) {
            return None;
        }
        let cfg = self.config_snapshot();
        let (x, y, w, h) = platform::sanitize_window_rect(cfg.get("saved_window_rect"));
        platform::restore_wechat(hwnd, x, y, w, h, bring_to_front);
        Some((x, y, w, h))
    }

    pub fn toggle_offscreen_wechat(&self) -> Value {
        let Some((hwnd, _)) = platform::get_wechat_hwnd(false) else {
            self.log_operation("隐藏/召回微信失败", "未检测到微信窗口");
            return action_result("warning", "提示", "未检测到微信窗口！请先登录打开微信。");
        };
        let Some(rect) = platform::window_rect(hwnd) else {
            return action_result("warning", "提示", "无法读取微信窗口位置");
        };
        let iconic = platform::is_iconic(hwnd);
        let truly_offscreen = !iconic && platform::is_rect_offscreen(&rect);
        if truly_offscreen {
            if let Some((x, y, w, h)) = self.restore_wechat_from_offscreen(true) {
                self.log_operation("召回微信窗口", &format!("位置=({}, {}) | 尺寸={}x{}", x, y, w, h));
                return action_result(
                    "success",
                    "已召回微信",
                    &format!("已还原到桌面最前端 ({}, {})，尺寸 {}x{}", x, y, w, h),
                );
            }
            return action_result("warning", "提示", "未检测到处于离屏状态的微信窗口！");
        }
        self.move_wechat_offscreen(hwnd, &rect, iconic);
        self.log_operation("隐藏微信至离屏", "");
        action_result("success", "已隐藏至离屏", "微信已移入离屏隐形空间，桌面零占位，后台 AI 依然全速秒回！")
    }

    pub fn create_desktop_shortcut(&self) -> Value {
        match platform::create_desktop_shortcut() {
            Ok(name) => {
                self.log_operation("创建桌面快捷方式", &name);
                action_result("success", "快捷方式已创建", &format!("已在桌面生成：{}", name))
            }
            Err(e) => {
                self.log_operation("创建桌面快捷方式失败", &e);
                action_result("error", "错误", &format!("创建快捷方式失败: {}", e))
            }
        }
    }

    // ------------------------------------------------------------------
    // Engine
    // ------------------------------------------------------------------

    pub fn engine_payload(&self) -> Value {
        config::engine_payload(&self.config_snapshot())
    }

    pub fn save_engine(&self, body: &Value) -> Result<Value, String> {
        let msg = self.update_config(|cfg| {
            config::apply_engine_update(cfg, body);
            Ok(())
        })?;
        let _ = msg;
        self.log_operation("保存 AI 引擎配置", "");
        Ok(json!({"message": "配置已成功写入，后台 AI 守护进程将自动应用最新设置。"}))
    }

    pub fn save_engine_public(&self, body: &Value) -> Result<Value, String> {
        let cfg = self.update_config(|cfg| {
            config::apply_engine_update(cfg, body);
            Ok(())
        })?;
        // system_prompt / default_persona are handled via profiles; nothing else.
        let _ = cfg;
        Ok(json!({"message": "配置已成功写入，后台 AI 守护进程将自动应用最新设置。"}))
    }

    // ------------------------------------------------------------------
    // Stickers
    // ------------------------------------------------------------------

    pub fn stickers_payload(&self) -> Value {
        let cfg = self.config_snapshot();
        json!({
            "config": config::stickers_config(&cfg),
            "stickers": stickers::list_stickers(),
            "stats": stickers::stats(),
        })
    }

    pub fn save_stickers_config(&self, body: &Value) -> Result<Value, String> {
        self.update_config(|cfg| {
            config::apply_stickers_config(cfg, body);
            Ok(())
        })?;
        self.log_operation("保存表情包配置", "");
        Ok(self.stickers_payload())
    }

    pub fn stickers_upload(&self, paths: &[PathBuf]) -> Value {
        let mut added = 0usize;
        let mut skipped = 0usize;
        let mut errors: Vec<String> = Vec::new();
        for p in paths {
            let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("表情包");
            match fs::read(p) {
                Ok(bytes) => match stickers::ingest_bytes(&bytes, Some(name), "upload", Vec::new(), "") {
                    Ok((_, true)) => added += 1,
                    Ok((_, false)) => skipped += 1,
                    Err(e) => {
                        let label = p.file_name().and_then(|s| s.to_str()).unwrap_or("文件");
                        errors.push(format!("{}: {}", label, e));
                    }
                },
                Err(e) => errors.push(format!("{}: 读取失败 {}", p.display(), e)),
            }
        }
        let mut payload = self.stickers_payload();
        let err_note = if errors.is_empty() {
            String::new()
        } else {
            format!("，失败 {} 个：{}", errors.len(), errors.join("；"))
        };
        payload["message"] = json!(format!("已导入 {} 个，跳过重复 {} 个{}", added, skipped, err_note));
        payload["added"] = json!(added);
        payload["errors"] = json!(errors);
        payload
    }

    pub fn stickers_update(&self, body: &Value) -> Result<Value, String> {
        let id = json_str(body, "id");
        let id = id.trim();
        if id.is_empty() {
            return Err("缺少表情包 ID".into());
        }
        stickers::update_entry(id, body)?;
        Ok(self.stickers_payload())
    }

    pub fn stickers_delete(&self, id: &str) -> Result<Value, String> {
        let id = id.trim();
        if id.is_empty() {
            return Err("缺少表情包 ID".into());
        }
        stickers::delete_entry(id)?;
        Ok(self.stickers_payload())
    }

    // ------------------------------------------------------------------
    // Lists / whitelist
    // ------------------------------------------------------------------

    pub fn lists_payload_from(cfg: &Value) -> Value {
        let kb = knowledge::manager();
        let self_profiles = kb.list_self_profiles();
        let contact_profiles = kb.list_contact_profiles();
        let custom_map = kb.list_custom_replies();
        let mut custom_replies = Vec::new();
        for (name, rule) in custom_map {
            custom_replies.push(json!({
                "name": name,
                "enabled": rule.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
            }));
        }
        json!({
            "whitelist_mode": cfg.get("whitelist_mode").and_then(|v| v.as_bool()).unwrap_or(true),
            "whitelist": cfg.get("whitelist").cloned().unwrap_or(json!([])),
            "blacklist": cfg.get("blacklist").cloned().unwrap_or(json!([])),
            "target_configs": config::normalize_target_configs(cfg.get("target_configs")),
            "options": {
                "my_personas": self_profiles.keys().collect::<Vec<_>>(),
                "contact_profiles": contact_profiles.keys().collect::<Vec<_>>(),
                "custom_replies": custom_replies,
                "available_skills": skills::list_builtin_skills(),
            }
        })
    }

    pub fn lists_payload(&self) -> Value {
        let cfg = self.config_snapshot();
        Self::lists_payload_from(&cfg)
    }

    pub fn set_whitelist_mode(&self, enabled: bool) -> Result<Value, String> {
        let cfg = self.update_config(|cfg| {
            cfg["whitelist_mode"] = json!(enabled);
            Ok(())
        })?;
        Ok(Self::lists_payload_from(&cfg))
    }

    pub fn save_whitelist_config(&self, body: &Value) -> Result<Value, String> {
        let name = json_str(body, "name").trim().to_string();
        if name.is_empty() {
            return Err("白名单对象名称不能为空".into());
        }
        let cfg = self.update_config(|cfg| {
            let wl: Vec<String> = cfg
                .get("whitelist")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            if !wl.iter().any(|w| w == &name) {
                return Err(format!("对象【{}】不在白名单中", name));
            }
            let mut configs = cfg.get("target_configs").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let old = configs.get(&name).and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let username = if body.get("username").is_some() {
                json_str(body, "username")
            } else {
                old.get("username").and_then(|v| v.as_str()).unwrap_or("").to_string()
            };
            let kind_raw = json_str(body, "kind");
            let kind = if kind_raw == "friend" || kind_raw == "group" { kind_raw } else { String::new() };
            let my_persona = json_str(body, "my_persona").trim().to_string();
            let custom_replies = clean_name_list(body.get("custom_replies").unwrap_or(&Value::Null));
            let member_profiles = clean_name_list(body.get("member_profiles").unwrap_or(&Value::Null));
            let skills = if body.get("skills").is_some() {
                clean_name_list(body.get("skills").unwrap_or(&Value::Null))
            } else {
                clean_name_list(old.get("skills").unwrap_or(&Value::Null))
            };
            let stickers_enabled = body
                .get("stickers_enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or_else(|| {
                    old.get("stickers_enabled")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true)
                });
            configs.insert(name.clone(), json!({
                "kind": kind,
                "username": username.trim(),
                "my_persona": my_persona,
                "custom_replies": custom_replies,
                "member_profiles": member_profiles,
                "skills": skills,
                "stickers_enabled": stickers_enabled,
            }));
            cfg["target_configs"] = Value::Object(configs);
            Ok(())
        })?;
        Ok(Self::lists_payload_from(&cfg))
    }

    pub fn add_whitelist_target(&self, name: &str, kind: &str, username: &str) -> Result<Value, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("名称不能为空".into());
        }
        let cfg = self.update_config(|cfg| {
            let mut wl: Vec<String> = cfg
                .get("whitelist")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            if !wl.iter().any(|w| w == name) {
                wl.push(name.to_string());
            }
            cfg["whitelist"] = json!(wl);
            let mut configs = cfg.get("target_configs").and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let old = configs.get(name).and_then(|v| v.as_object()).cloned().unwrap_or_default();
            let mut entry = old;
            let k = if kind == "friend" || kind == "group" { kind } else { "" };
            if !k.is_empty() {
                entry.insert("kind".into(), json!(k));
            } else if !entry.contains_key("kind") {
                entry.insert("kind".into(), json!(""));
            }
            if !username.trim().is_empty() {
                entry.insert("username".into(), json!(username.trim()));
            } else if !entry.contains_key("username") {
                entry.insert("username".into(), json!(""));
            }
            if !entry.contains_key("my_persona") {
                entry.insert("my_persona".into(), json!(""));
            }
            if !entry.contains_key("custom_replies") {
                entry.insert("custom_replies".into(), json!([]));
            }
            if !entry.contains_key("member_profiles") {
                entry.insert("member_profiles".into(), json!([]));
            }
            if !entry.contains_key("skills") {
                entry.insert("skills".into(), json!([]));
            }
            configs.insert(name.to_string(), Value::Object(entry));
            cfg["target_configs"] = Value::Object(configs);
            Ok(())
        })?;
        self.log_operation("加入白名单", name);
        Ok(Self::lists_payload_from(&cfg))
    }

    pub fn add_list_item(&self, kind: &str, value: &str) -> Result<Value, String> {
        if kind != "whitelist" && kind != "blacklist" {
            return Err("名单类型无效".into());
        }
        let value = value.trim().to_string();
        if value.is_empty() {
            return Err("名称不能为空".into());
        }
        let cfg = self.update_config(|cfg| {
            let mut list: Vec<String> = cfg
                .get(kind)
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            if !list.contains(&value) {
                list.push(value.clone());
            }
            cfg[kind] = json!(list);
            Ok(())
        })?;
        Ok(Self::lists_payload_from(&cfg))
    }

    pub fn remove_list_item(&self, kind: &str, value: &str) -> Result<Value, String> {
        if kind != "whitelist" && kind != "blacklist" {
            return Err("名单类型无效".into());
        }
        let value = value.trim().to_string();
        let cfg = self.update_config(|cfg| {
            let list: Vec<String> = cfg
                .get(kind)
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default();
            let filtered: Vec<String> = list.into_iter().filter(|x| x != &value).collect();
            cfg[kind] = json!(filtered);
            if kind == "whitelist" {
                if let Some(obj) = cfg.get_mut("target_configs").and_then(|v| v.as_object_mut()) {
                    obj.remove(&value);
                }
            }
            Ok(())
        })?;
        Ok(Self::lists_payload_from(&cfg))
    }

    // ------------------------------------------------------------------
    // Profiles
    // ------------------------------------------------------------------

    pub fn profiles_payload(&self) -> Value {
        let cfg = self.config_snapshot();
        let kb = knowledge::manager();
        let self_profiles = kb.list_self_profiles();
        let contact_profiles = kb.list_contact_profiles();
        json!({
            "self_profiles": self_profiles,
            "contact_profiles": contact_profiles,
            "default_persona": cfg.get("default_persona").and_then(|v| v.as_str()).unwrap_or("默认"),
            "whitelist": cfg.get("whitelist").cloned().unwrap_or(json!([])),
            "self_templates": prompts::default_prompts_map(),
            "contact_templates": prompts::persona_templates_map(),
            "available_skills": skills::list_builtin_skills(),
        })
    }

    pub fn upsert_self_profile(&self, name: &str, profile: &Value) -> Result<Value, String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("档案名称不能为空".into());
        }
        let clean = prompts::sanitize_self_profile(Some(profile));
        if clean.get("prompt").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
            return Err("我的档案 Prompt 不能为空。".into());
        }
        let existing_profiles = knowledge::manager().list_self_profiles();
        let was_empty = existing_profiles.is_empty();
        knowledge::manager().upsert_self_profile(&name, &clean)?;
        let cfg = self.config_snapshot();
        let default_persona = cfg.get("default_persona").and_then(|v| v.as_str()).unwrap_or("默认").to_string();
        let is_default = default_persona == name;
        if was_empty || is_default {
            let prompt = clean.get("prompt").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
            let _ = self.update_config(|cfg| {
                if was_empty {
                    cfg["default_persona"] = json!(name);
                }
                cfg["system_prompt"] = json!(prompt);
                Ok(())
            });
        }
        Ok(json!({"message": format!("我的档案【{}】已保存", name), "title": "已保存"}))
    }

    pub fn delete_self_profile(&self, name: &str) -> Result<Value, String> {
        let name = name.trim();
        let cfg = self.config_snapshot();
        let default_persona = cfg.get("default_persona").and_then(|v| v.as_str()).unwrap_or("默认");
        if name == default_persona {
            return Err("默认档案不能删除，请先把其他档案设为默认".into());
        }
        let kb = knowledge::manager();
        let mut affected: Vec<String> = Vec::new();
        for (contact, prof) in kb.list_contact_profiles() {
            let binding = prof.get("my_persona").and_then(|v| v.as_str()).unwrap_or("").trim();
            if binding.eq_ignore_ascii_case(name) {
                let mut next = prof.clone();
                next["my_persona"] = json!("");
                let _ = kb.upsert_contact_profile(&contact, &next);
                affected.push(contact);
            }
        }
        let deleted = kb.delete_self_profile(name).unwrap_or(false);
        if !deleted {
            return Err(format!("未找到我的档案【{}】", name));
        }
        Ok(json!({"message": format!("已删除我的档案【{}】", name), "affected": affected}))
    }

    pub fn set_default_self_profile(&self, name: &str) -> Result<Value, String> {
        let name = name.trim();
        let kb = knowledge::manager();
        let profiles = kb.list_self_profiles();
        let Some((key, prof)) = profiles
            .iter()
            .find(|(k, _)| k.as_str() == name || k.eq_ignore_ascii_case(name))
        else {
            return Err(format!("未找到我的档案【{}】", name));
        };
        let prompt = prof.get("prompt").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let key = key.clone();
        let _ = self.update_config(|cfg| {
            cfg["default_persona"] = json!(key);
            cfg["system_prompt"] = json!(prompt);
            Ok(())
        });
        Ok(json!({"message": format!("已将【{}】设为默认档案", name)}))
    }

    pub fn upsert_contact_profile(&self, contact: &str, profile: &Value) -> Result<Value, String> {
        let contact = contact.trim();
        if contact.is_empty() {
            return Err("联系人不能为空".into());
        }
        let clean = prompts::sanitize_contact_profile(Some(profile));
        let has_any = !clean.get("my_persona").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty()
            || !clean.get("content").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty();
        if !has_any {
            return Err("联系人档案至少需要填写档案内容或绑定我的档案。".into());
        }
        knowledge::manager().upsert_contact_profile(contact, &clean)?;
        Ok(json!({"message": format!("联系人档案【{}】已保存", contact)}))
    }

    pub fn delete_contact_profile(&self, contact: &str) -> Result<Value, String> {
        let contact = contact.trim();
        let deleted = knowledge::manager().delete_contact_profile(contact)?;
        if !deleted {
            return Err(format!("未找到联系人档案【{}】", contact));
        }
        Ok(json!({"message": format!("已删除联系人档案【{}】", contact)}))
    }

    // ------------------------------------------------------------------
    // Custom replies
    // ------------------------------------------------------------------

    pub fn custom_replies_payload(&self) -> Value {
        let map = knowledge::manager().list_custom_replies();
        let mut rules = Vec::new();
        for (name, rule) in map {
            let content = rule.get("content").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let (_, keywords, always) = prompts::parse_custom_reply(&json!({"content": content}));
            rules.push(json!({
                "id": rule.get("id").cloned().unwrap_or(json!("")),
                "name": name,
                "content": content,
                "enabled": rule.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true),
                "keywords": keywords,
                "always": always,
                "char_count": content.chars().count(),
                "updated_at": rule.get("updated_at").cloned().unwrap_or(json!("")),
            }));
        }
        json!({
            "rules": rules,
            "templates": prompts::custom_reply_templates_map(),
        })
    }

    pub fn upsert_custom_reply(&self, name: &str, content: &str, enabled: bool) -> Result<Value, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("规则名称不能为空".into());
        }
        if content.trim().is_empty() {
            return Err("自定义回复规则内容不能为空。".into());
        }
        let existed = knowledge::manager().list_custom_replies().contains_key(name);
        knowledge::manager().upsert_custom_reply(
            name,
            &json!({"content": content, "enabled": enabled}),
            Some(enabled),
        )?;
        Ok(json!({
            "message": if existed { format!("规则【{}】已更新", name) } else { format!("规则【{}】已创建", name) },
            "title": "已保存"
        }))
    }

    pub fn delete_custom_reply(&self, name: &str) -> Result<Value, String> {
        let deleted = knowledge::manager().delete_custom_reply(name)?;
        if !deleted {
            return Err(format!("未找到规则【{}】", name));
        }
        Ok(json!({"message": format!("已删除规则【{}】", name)}))
    }

    pub fn toggle_custom_reply(&self, name: &str, enabled: bool) -> Result<Value, String> {
        let result = knowledge::manager().set_custom_reply_enabled(name, enabled)?;
        match result {
            Some(state) => Ok(json!({
                "message": format!("规则【{}】已{}", name, if state { "启用" } else { "停用" }),
                "enabled": state
            })),
            None => Err(format!("未找到规则【{}】", name)),
        }
    }

    pub fn preview_custom_reply(&self, message: &str, sender: &str, history: &str) -> Result<Value, String> {
        if message.trim().is_empty() {
            return Err("请输入要测试的消息内容".into());
        }
        let cfg = self.config_snapshot();
        let rules = json!(knowledge::manager().list_custom_replies());
        let target_config = prompts::lookup_target_config(&cfg, sender);
        let (block, meta) = prompts::build_custom_reply_prompt(&rules, message, sender, history, Some(&target_config));
        Ok(json!({
            "matched": meta.matched,
            "block": block,
            "bound_only": meta.bound_only,
        }))
    }

    // ------------------------------------------------------------------
    // Knowledge base
    // ------------------------------------------------------------------

    fn kb_config_from(cfg: &Value) -> Value {
        let kb = cfg.get("knowledge_base");
        let enabled = kb.and_then(|v| v.get("enabled")).and_then(|v| v.as_bool()).unwrap_or(true);
        let direct_threshold = safe_int(kb.and_then(|v| v.get("direct_threshold")), 3000, Some(0), Some(100000));
        let top_k = safe_int(kb.and_then(|v| v.get("top_k")), 3, Some(1), Some(8));
        let max_context_chars = safe_int(kb.and_then(|v| v.get("max_context_chars")), 1800, Some(500), Some(6000));
        json!({
            "enabled": enabled,
            "direct_threshold": direct_threshold,
            "top_k": top_k,
            "max_context_chars": max_context_chars,
        })
    }

    pub fn kb_payload(&self) -> Value {
        let cfg = self.config_snapshot();
        let kb_cfg = Self::kb_config_from(&cfg);
        let kb = knowledge::manager();
        let docs = kb.list_documents();
        let threshold = kb_cfg.get("direct_threshold").and_then(|v| v.as_u64()).unwrap_or(3000) as usize;
        let stats = kb.get_stats(Some(threshold));
        let total = stats.get("total_docs").and_then(|v| v.as_u64()).unwrap_or(0);
        let enabled = stats.get("enabled_docs").and_then(|v| v.as_u64()).unwrap_or(0);
        let chars = stats.get("enabled_chars").and_then(|v| v.as_u64()).unwrap_or(0);
        let managed = stats.get("managed_docs").and_then(|v| v.as_u64()).unwrap_or(0);
        let mode = stats.get("mode").and_then(|v| v.as_str()).unwrap_or("empty");
        let mode_label = match mode {
            "empty" => "空库(未生效)",
            "direct" => "小文档直通全量",
            "bm25" => "大文档BM25智能检索",
            _ => "未知",
        };
        let stats_text = format!(
            "已启用: {}/{} 份 | {} 字 | 模式: {} | 受管档案/规则: {} 份(自动管理)",
            enabled, total, chars, mode_label, managed
        );
        json!({
            "docs": docs,
            "stats": stats,
            "stats_text": stats_text,
            "stats_ok": true,
            "config": kb_cfg,
            "pdf_supported": knowledge::is_pdf_supported(),
        })
    }

    pub fn save_kb_params(&self, params: &Value, persist: bool) -> Result<(), String> {
        let has_any = params.get("enabled").is_some()
            || params.get("top_k").is_some()
            || params.get("max_context_chars").is_some()
            || params.get("direct_threshold").is_some();
        if !has_any {
            return Ok(());
        }
        let mut cfg = self.config_snapshot();
        let mut kb = cfg.get("knowledge_base").cloned().filter(|v| v.is_object()).unwrap_or_else(config::default_knowledge_base);
        if let Some(v) = params.get("enabled").and_then(|v| v.as_bool()) {
            kb["enabled"] = json!(v);
        }
        if let Some(v) = params.get("top_k") {
            kb["top_k"] = json!(safe_int(Some(v), 3, Some(1), Some(8)));
        }
        if let Some(v) = params.get("max_context_chars") {
            kb["max_context_chars"] = json!(safe_int(Some(v), 1800, Some(500), Some(6000)));
        }
        if let Some(v) = params.get("direct_threshold") {
            kb["direct_threshold"] = json!(safe_int(Some(v), 3000, Some(0), Some(100000)));
        }
        cfg["knowledge_base"] = kb;
        if persist {
            self.update_config(|c| {
                c["knowledge_base"] = cfg["knowledge_base"].clone();
                Ok(())
            })?;
        }
        Ok(())
    }

    pub fn kb_upload(&self, paths: &[PathBuf]) -> Value {
        let kb = knowledge::manager();
        let mut success = 0usize;
        let mut errors: Vec<String> = Vec::new();
        for p in paths {
            match kb.add_file(p, None, None, "") {
                Ok(_) => success += 1,
                Err(e) => {
                    let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("文件");
                    errors.push(format!("{}: {}", name, e));
                }
            }
        }
        if errors.is_empty() && success > 0 {
            action_result("success", "上传成功", &format!("已导入 {} 个文档", success))
        } else if success > 0 {
            action_result("warning", "部分导入成功", &format!("成功 {} 个，失败 {} 个：{}", success, errors.len(), errors.join("；")))
        } else {
            action_result("error", "导入失败", &errors.join("；"))
        }
    }

    pub fn kb_add_note(&self, title: &str, body: &str) -> Result<Value, String> {
        knowledge::manager().add_text_note(title, body, None, None, "")?;
        Ok(json!({"message": "笔记已保存并加入知识库"}))
    }

    pub fn kb_toggle(&self, id: &str) -> Result<Value, String> {
        let Some(doc) = knowledge::manager().get_document(id) else {
            return Err("未找到该文档".into());
        };
        let kind = doc.get("managed_kind").and_then(|v| v.as_str()).unwrap_or("");
        if !kind.is_empty() {
            return Err("受管档案/规则由各自模块维护，不能在知识库中停用。".into());
        }
        knowledge::manager().toggle_document(id, None)?;
        Ok(json!({"ok": true}))
    }

    pub fn kb_delete(&self, id: &str) -> Result<Value, String> {
        let Some(doc) = knowledge::manager().get_document(id) else {
            return Err("未找到该文档".into());
        };
        let kind = doc.get("managed_kind").and_then(|v| v.as_str()).unwrap_or("");
        if !kind.is_empty() {
            return Err("受管档案/规则由各自模块维护，不能在知识库中删除。".into());
        }
        knowledge::manager().delete_document(id)?;
        Ok(json!({"message": "文档已删除"}))
    }

    pub fn kb_preview(&self, id: &str) -> Result<Value, String> {
        knowledge::manager()
            .get_document(id)
            .ok_or_else(|| "未找到该文档".to_string())
    }

    pub fn kb_open_folder(&self) {
        let dir = paths::knowledge_base_dir();
        let _ = fs::create_dir_all(&dir);
        let _ = std::process::Command::new("explorer").arg(&dir).spawn();
    }

    pub fn kb_search(&self, query: &str, params: &Value) -> Result<Value, String> {
        let _ = self.save_kb_params(params, true);
        let cfg = self.config_snapshot();
        let kb_cfg = Self::kb_config_from(&cfg);
        let result = knowledge::retrieve_for_query(query, &kb_cfg, "");
        let text = knowledge::format_kb_search_result(query, &result);
        Ok(json!({"text": text}))
    }

    // ------------------------------------------------------------------
    // Proactive service operations
    // ------------------------------------------------------------------

    pub fn proactive_payload(&self) -> Value {
        let cfg = self.config_snapshot();
        proactive::proactive_payload(&cfg)
    }

    pub fn save_proactive_settings(&self, enabled: Option<bool>, quiet_hours: Option<Vec<String>>) -> Result<Value, String> {
        let cfg = self.update_config(|cfg| {
            let legacy = cfg.get("proactive").cloned();
            proactive::save_settings_md(legacy.as_ref(), enabled, quiet_hours)?;
            cfg["proactive"] = proactive::normalize_proactive_config_value(legacy.as_ref());
            Ok(())
        })?;
        Ok(proactive::proactive_payload(&cfg))
    }

    pub fn save_proactive_contact(&self, name: &str, plan: &Value) -> Result<Value, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("联系人名称不能为空".into());
        }
        let cfg = self.update_config(|cfg| {
            let legacy = cfg.get("proactive").cloned();
            let pro = proactive::normalize_proactive_config_value(legacy.as_ref());
            let existing = pro
                .get("contacts")
                .and_then(|v| v.get(name))
                .cloned()
                .unwrap_or_else(proactive::default_contact_plan);
            let mut merged = existing;
            if let (Some(dst), Some(src)) = (merged.as_object_mut(), plan.as_object()) {
                let defaults = proactive::default_contact_plan();
                for (k, v) in src {
                    if defaults.get(k).is_some() && !v.is_null() {
                        dst.insert(k.clone(), v.clone());
                    }
                }
            }
            let normalized = proactive::normalize_contact_plan(Some(&merged));
            proactive::save_contact_md(name, &normalized, legacy.as_ref())?;
            cfg["proactive"] = proactive::normalize_proactive_config_value(legacy.as_ref());
            Ok(())
        })?;
        Ok(proactive::proactive_payload(&cfg))
    }

    pub fn delete_proactive_contact(&self, name: &str) -> Result<Value, String> {
        let name = name.trim().to_string();
        let cfg = self.update_config(|cfg| {
            let legacy = cfg.get("proactive").cloned();
            proactive::delete_contact_md(&name, legacy.as_ref())?;
            cfg["proactive"] = proactive::normalize_proactive_config_value(legacy.as_ref());
            Ok(())
        })?;
        Ok(proactive::proactive_payload(&cfg))
    }

    pub fn proactive_open_folder(&self) {
        let cfg = self.config_snapshot();
        let _ = proactive::materialize_contacts_from(cfg.get("proactive"));
        let dir = paths::proactive_config_dir();
        let _ = fs::create_dir_all(&dir);
        let _ = std::process::Command::new("explorer").arg(&dir).spawn();
    }

    pub fn proactive_draft_action(&self, draft_id: &str, action: &str, text: &str) -> Result<Value, String> {
        if action != "approve" && action != "reject" {
            return Err("草稿操作仅支持 approve / reject".into());
        }
        let drafts = proactive::load_drafts();
        let Some(draft) = drafts
            .iter()
            .find(|d| d.get("id").and_then(|v| v.as_str()) == Some(draft_id))
        else {
            return Err("未找到该草稿".into());
        };
        let status = draft.get("status").and_then(|v| v.as_str()).unwrap_or("pending");
        if status != "pending" {
            let label = match status {
                "sending" => "发送中",
                "sent" => "已发送",
                "rejected" => "已跳过",
                "expired" => "已过期",
                "failed" => "发送失败",
                _ => status,
            };
            return Err(format!("该草稿当前状态为「{}」，不能再次操作", label));
        }
        let (message, command) = if action == "approve" {
            let proposed = if !text.trim().is_empty() { text } else { draft.get("text").and_then(|v| v.as_str()).unwrap_or("") };
            let cleaned = proactive::clean_draft_message(proposed);
            if cleaned.is_empty() {
                return Err("草稿内容不能为空".into());
            }
            (
                "已确认草稿，后台将尽快发送（需守护进程正在运行）".to_string(),
                json!({"action": "approve", "draft_id": draft_id, "text": cleaned}),
            )
        } else {
            ("已跳过该草稿".to_string(), json!({"action": "reject", "draft_id": draft_id}))
        };
        proactive::write_command(command)?;
        let cfg = self.config_snapshot();
        Ok(json!({"message": message, "payload": proactive::proactive_payload(&cfg)}))
    }

    pub fn trigger_proactive_generate(&self, contact: &str) -> Result<Value, String> {
        let cfg = self.config_snapshot();
        let pro = proactive::normalize_proactive_config_value(cfg.get("proactive"));
        let contacts = pro.get("contacts").and_then(|v| v.as_object()).cloned().unwrap_or_default();
        if !contacts.contains_key(contact) {
            return Err(format!("联系人【{}】尚未配置主动聊天计划", contact));
        }
        let drafts = proactive::load_drafts();
        if let Some(d) = proactive::pending_draft_for(&drafts, contact, now_unix()) {
            let _ = d;
            return Err("该联系人已有待确认草稿，请先处理".into());
        }
        proactive::write_command(json!({"action": "generate", "contact": contact}))?;
        Ok(json!({"message": "已通知后台生成草稿（需守护进程正在运行），请稍候刷新查看"}))
    }

    pub fn shutdown(&self) {
        self.monitoring.store(false, Ordering::SeqCst);
        self.log_operation("控制中心正在关闭", "");
        self.kill_bot_now();
        let _ = self.restore_wechat_from_offscreen(false);
    }

    pub fn cleanup_previous_processes(&self) {
        if let Some(pid) = platform::read_pid_file(&paths::pid_file()) {
            if self.pid_is_our_bot(pid) {
                platform::kill_pid(pid);
            }
            let _ = fs::remove_file(paths::pid_file());
        }
    }

    // ------------------------------------------------------------------
    // Batch report persistence (filled by analyze module)
    // ------------------------------------------------------------------

    fn restore_batch_report(&self) {
        let Some(report) = crate::util::read_json_file(&paths::batch_report_file()) else {
            return;
        };
        let mut batch = self.batch.lock();
        batch.total = report.get("total").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        batch.done = report.get("done").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        batch.ok = report.get("ok").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        batch.failed = report.get("failed").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
        batch.started_at = report.get("started_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
        batch.finished_at = report.get("finished_at").and_then(|v| v.as_f64()).unwrap_or(0.0);
        batch.message = report.get("message").and_then(|v| v.as_str()).unwrap_or("").to_string();
        let mut items = report.get("items").and_then(|v| v.as_array()).cloned().unwrap_or_default();
        for item in items.iter_mut() {
            let status = item.get("status").and_then(|v| v.as_str()).unwrap_or("");
            if status == "pending" || status == "running" {
                item["status"] = json!("interrupted");
                item["stage"] = json!("已中断");
                item["message"] = json!("上次批量解析被中断");
            }
        }
        batch.items = items;
        batch.stall_log = report.get("stall_log").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    }
}

pub fn action_result(level: &str, title: &str, content: &str) -> Value {
    json!({"level": level, "title": title, "content": content})
}

pub fn batch_report_from_state(
    total: usize,
    done: usize,
    ok: usize,
    failed: usize,
    started_at: f64,
    finished_at: f64,
    message: &str,
    items: &[Value],
    stall_log: &[Value],
) -> Value {
    json!({
        "busy": false,
        "total": total,
        "done": done,
        "ok": ok,
        "failed": failed,
        "started_at": started_at,
        "finished_at": finished_at,
        "message": message,
        "stall_threshold": 60.0,
        "items": items,
        "stall_log": stall_log,
    })
}

fn rotate_log_if_needed(path: &std::path::Path) -> std::io::Result<()> {
    let meta = match fs::metadata(path) {
        Ok(m) => m,
        Err(_) => return Ok(()),
    };
    if meta.len() < 5 * 1024 * 1024 {
        return Ok(());
    }
    for i in (1..=3).rev() {
        let src = if i == 1 { path.to_path_buf() } else { PathBuf::from(format!("{}.{}", path.display(), i - 1)) };
        let dst = PathBuf::from(format!("{}.{}", path.display(), i));
        if src.exists() {
            let _ = fs::rename(&src, &dst);
        }
    }
    Ok(())
}

#[allow(dead_code)]
fn _unused() {
    let _ = json_bool(&Value::Null, "", false);
    let _ = json_f64(&Value::Null, "", 0.0);
    let _ = json_i64(&Value::Null, "", 0);
    let _ = json_string_list(&Value::Null, "");
    let _ = round_to(0.0, 2);
    let _ = safe_float(None, 0.0, None, None);
    let _ = truncate_chars("", 0);
    let _ = write_json_atomic(std::path::Path::new(""), &Value::Null);
}
