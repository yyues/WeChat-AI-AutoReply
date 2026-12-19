//! WeChat 4.x 发送链路（UIA 版）：
//! 热激活 Qt accessibility gate -> UIA 定位会话 (会话列表优先，搜索兜底) ->
//! 输入框 ValuePattern.SetValue / 剪贴板粘贴 -> 点击“发送”按钮 -> 输入框清空校验。

use std::ffi::c_void;
use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use windows::core::BSTR;
use windows::Win32::Foundation::{
    BOOL, CloseHandle, HANDLE, HGLOBAL, HWND, LPARAM, POINT, RECT, TRUE,
};
use windows::Win32::Graphics::Gdi::{BITMAPINFOHEADER, BI_RGB};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Diagnostics::Debug::{ReadProcessMemory, WriteProcessMemory};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, CREATE_TOOLHELP_SNAPSHOT_FLAGS,
    MODULEENTRY32W, TH32CS_SNAPMODULE, TH32CS_SNAPMODULE32,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{CF_DIB, CF_UNICODETEXT};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, PROCESS_ACCESS_RIGHTS,
    PROCESS_QUERY_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker,
    IUIAutomationValuePattern, UIA_ValuePatternId,
};
use windows::Win32::UI::HiDpi::{
    SetThreadDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    mouse_event, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP,
    VIRTUAL_KEY, VK_CONTROL, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId,
    IsIconic, IsWindowVisible, SetCursorPos, SetForegroundWindow, SetWindowPos, ShowWindow,
    SwitchToThisWindow, HWND_NOTOPMOST, HWND_TOPMOST, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW,
};

use crate::{bot::bot_log, platform};

const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
const IMAGE_SCN_MEM_WRITE: u32 = 0x8000_0000;

static GATE_CACHE: Lazy<Mutex<Option<(String, u32)>>> = Lazy::new(|| Mutex::new(None));

/// 发送文本回复。返回 `(success, uncertain)`；uncertain 为 true 时调用方按已提交处理以避免重发。
pub fn send_reply(target_name: &str, text: &str) -> (bool, bool) {
    if target_name.trim().is_empty() || text.is_empty() {
        bot_log("⚠️ [发送] 目标会话或消息内容为空，跳过发送");
        return (false, false);
    }
    let Some((hwnd, _ver)) = platform::get_wechat_hwnd(false) else {
        bot_log("⚠️ [发送] 未找到微信主窗口（请确认微信正在运行）");
        return (false, false);
    };
    let prev_fg = unsafe { GetForegroundWindow() };
    let mut old_cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut old_cursor);
    }
    if !activate_wechat(hwnd) {
        bot_log("🚫 [发送] 未能将微信切到前台，终止发送（防串窗）");
        restore_foreground(prev_fg, hwnd);
        return (false, false);
    }
    let Some(uia) = Uia::new(hwnd) else {
        bot_log("❌ [发送] 初始化 UIAutomation 失败");
        restore_foreground(prev_fg, hwnd);
        return (false, false);
    };
    if !ensure_gate_hot(&uia) {
        bot_log("❌ [发送] UIA 控件树未激活（若刚重启微信请重试；仍失败需重启微信进程）");
        restore_foreground(prev_fg, hwnd);
        restore_cursor(old_cursor);
        return (false, false);
    }
    if let Err(err) = open_chat(&uia, target_name) {
        bot_log(&format!("⚠️ [发送] 无法定位目标会话【{}】：{}", target_name, err));
        restore_foreground(prev_fg, hwnd);
        restore_cursor(old_cursor);
        return (false, false);
    }

    // 优先 UIA ValuePattern.SetValue；不可用或发送未清空时回退剪贴板粘贴。
    let mut used_clipboard = false;
    let mut old_clip = String::new();
    let mut outcome = submit_text_once(&uia, target_name, text, false);
    if matches!(outcome, SubmitOutcome::SetupFailed | SubmitOutcome::NotSent) {
        old_clip = clipboard_get_text();
        if clipboard_set_text(text) {
            used_clipboard = true;
            bot_log("ℹ️ [发送] 回退剪贴板粘贴方式重试");
            outcome = submit_text_once(&uia, target_name, text, true);
        }
    }
    if used_clipboard && !old_clip.is_empty() {
        let _ = clipboard_set_text(&old_clip);
    }
    restore_foreground(prev_fg, hwnd);
    restore_cursor(old_cursor);

    match outcome {
        SubmitOutcome::Sent => {
            bot_log(&format!("✅ [发送] 已回复【{}】并确认输入框已清空", target_name));
            (true, false)
        }
        SubmitOutcome::Uncertain => {
            bot_log(&format!(
                "⚠️ [发送] 已点击发送但无法确认输入框状态【{}】，按已提交处理",
                target_name
            ));
            (true, true)
        }
        SubmitOutcome::NotSent => {
            bot_log(&format!("❌ [发送] 回复【{}】失败：点击发送后输入框未清空", target_name));
            (false, false)
        }
        SubmitOutcome::SetupFailed => {
            bot_log(&format!("❌ [发送] 回复【{}】失败：消息未能写入输入框", target_name));
            (false, false)
        }
    }
}

/// 发送图片/表情包。返回 `(submitted, uncertain)`，最终送达由调用方轮询数据库确认。
pub fn send_sticker(target_name: &str, image_path: &std::path::Path) -> (bool, bool) {
    if !image_path.is_file() {
        bot_log(&format!("⚠️ [表情包] 文件不存在：{}", image_path.display()));
        return (false, false);
    }
    let Some((hwnd, _ver)) = platform::get_wechat_hwnd(false) else {
        bot_log("⚠️ [表情包发送] 未找到微信主窗口");
        return (false, false);
    };
    let prev_fg = unsafe { GetForegroundWindow() };
    let mut old_cursor = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut old_cursor);
    }
    if !activate_wechat(hwnd) {
        bot_log("🚫 [表情包发送] 未能将微信切到前台，终止发送");
        restore_foreground(prev_fg, hwnd);
        return (false, false);
    }
    let Some(uia) = Uia::new(hwnd) else {
        bot_log("❌ [表情包发送] 初始化 UIAutomation 失败");
        restore_foreground(prev_fg, hwnd);
        return (false, false);
    };
    if !ensure_gate_hot(&uia) {
        bot_log("❌ [表情包发送] UIA 控件树未激活");
        restore_foreground(prev_fg, hwnd);
        restore_cursor(old_cursor);
        return (false, false);
    }
    if let Err(err) = open_chat(&uia, target_name) {
        bot_log(&format!("⚠️ [表情包发送] 无法定位目标会话【{}】：{}", target_name, err));
        restore_foreground(prev_fg, hwnd);
        restore_cursor(old_cursor);
        return (false, false);
    }
    if !clear_input_strict(&uia) {
        bot_log(&format!("⚠️ [表情包发送] 当前输入框无法清空，放弃发送【{}】", target_name));
        restore_foreground(prev_fg, hwnd);
        restore_cursor(old_cursor);
        return (false, false);
    }

    let old_clipboard = clipboard_get_text();
    let mut submitted = false;
    if clipboard_set_image(image_path) {
        if let Some(input) = find_chat_input(&uia) {
            if click_element(&uia, &input) {
                unsafe {
                    send_ctrl_v();
                }
                thread::sleep(Duration::from_millis(500));
                if title_matches_target(&uia, target_name) {
                    if let Some(btn) = find_send_button(&uia) {
                        if click_element(&uia, &btn) {
                            thread::sleep(Duration::from_millis(350));
                            submitted = true;
                        }
                    }
                }
            }
        }
    }
    if !old_clipboard.is_empty() {
        let _ = clipboard_set_text(&old_clipboard);
    }
    restore_foreground(prev_fg, hwnd);
    restore_cursor(old_cursor);
    if submitted {
        bot_log(&format!("📤 [表情包] 已提交到【{}】，等待数据库确认", target_name));
        (true, true)
    } else {
        bot_log(&format!("❌ [表情包发送] 提交失败【{}】", target_name));
        (false, false)
    }
}

// ---------------------------------------------------------------------------
// UIA 会话与发送逻辑
// ---------------------------------------------------------------------------

struct Uia {
    automation: IUIAutomation,
    walker: IUIAutomationTreeWalker,
    hwnd: HWND,
}

impl Uia {
    fn new(hwnd: HWND) -> Option<Self> {
        unsafe {
            let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let automation: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let walker = automation.RawViewWalker().ok()?;
            Some(Self {
                automation,
                walker,
                hwnd,
            })
        }
    }

    fn root(&self) -> Option<IUIAutomationElement> {
        unsafe { self.automation.ElementFromHandle(self.hwnd).ok() }
    }
}

#[derive(Clone)]
struct MatchEl {
    el: IUIAutomationElement,
    class: String,
    aid: String,
    name: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SubmitOutcome {
    Sent,
    Uncertain,
    NotSent,
    SetupFailed,
}

fn ensure_gate_hot(uia: &Uia) -> bool {
    if unsafe { tree_materialized(&uia.automation, uia.hwnd) } {
        return true;
    }
    let pid = pid_of_window(uia.hwnd);
    let Some((base, dll_path)) = (unsafe { find_weixin_module(pid) }) else {
        bot_log("❌ [UIA] 未在微信进程中找到 Weixin.dll");
        return false;
    };
    let mut candidates: Vec<u32> = Vec::new();
    if let Some((cached_path, cached_rva)) = GATE_CACHE.lock().clone() {
        if cached_path == dll_path {
            candidates.push(cached_rva);
        }
    }
    for rva in scan_gate_rvas(&dll_path) {
        if !candidates.contains(&rva) {
            candidates.push(rva);
        }
    }
    if candidates.is_empty() {
        bot_log("❌ [UIA] 未找到 Qt accessibility gate 特征，无法激活控件树");
        return false;
    }

    let access = PROCESS_ACCESS_RIGHTS(
        PROCESS_VM_READ.0
            | PROCESS_VM_WRITE.0
            | PROCESS_VM_OPERATION.0
            | PROCESS_QUERY_INFORMATION.0,
    );
    let Ok(handle) = (unsafe { OpenProcess(access, false, pid) }) else {
        bot_log("❌ [UIA] OpenProcess 失败（请确保程序与微信权限级别一致）");
        return false;
    };
    let mut ok = false;
    for rva in candidates {
        let address = base + rva as usize;
        let Some(original) = (unsafe { read_process_u8(handle, address) }) else {
            continue;
        };
        if original != 1 && unsafe { !write_process_u8(handle, address, 1) } {
            continue;
        }
        let deadline = Instant::now() + Duration::from_millis(2500);
        while Instant::now() < deadline {
            if unsafe { tree_materialized(&uia.automation, uia.hwnd) } {
                ok = true;
                break;
            }
            thread::sleep(Duration::from_millis(100));
        }
        if ok {
            *GATE_CACHE.lock() = Some((dll_path.clone(), rva));
            bot_log(&format!("🔌 [UIA] 控件树已激活（Weixin.dll+0x{:X}）", rva));
            break;
        }
        if original != 1 {
            let _ = unsafe { write_process_u8(handle, address, original) };
        }
    }
    let _ = unsafe { CloseHandle(handle) };
    ok
}

fn open_chat(uia: &Uia, target: &str) -> Result<(), String> {
    ensure_chat_tab(uia);
    if title_matches_target(uia, target) {
        return Ok(());
    }

    // 1) 先尝试直接点击可见会话列表中的会话项
    if let Some(root) = uia.root() {
        let cells = collect_session_cells(uia, &root);
        if let Some(cell) = cells.into_iter().find(|c| session_cell_matches(c, target)) {
            if click_element(uia, &cell.el) {
                if wait_for_title(uia, target, Duration::from_millis(1500)) {
                    return Ok(());
                }
            }
        }
    }

    // 2) 搜索兜底
    match search_and_open(uia, target) {
        Ok(()) => Ok(()),
        Err(err) => {
            cancel_search(uia);
            Err(err)
        }
    }
}

fn ensure_chat_tab(uia: &Uia) {
    let Some(root) = uia.root() else {
        return;
    };
    let mut nodes = 0usize;
    let has_chat_page = dfs_find(
        &uia.walker,
        &root,
        0,
        20,
        &mut nodes,
        2000,
        &|_ct, class, _aid, _name| {
            class == "mmui::ChatSessionList" || class == "mmui::ChatMessagePage"
        },
    )
    .is_some();
    if has_chat_page {
        return;
    }
    let mut nodes = 0usize;
    if let Some(tab) = dfs_find(
        &uia.walker,
        &root,
        0,
        20,
        &mut nodes,
        2000,
        &|ct, class, _aid, name| {
            ct == 50000 && class == "mmui::XTabBarItem" && name == "微信"
        },
    ) {
        if click_element(uia, &tab) {
            thread::sleep(Duration::from_millis(250));
        }
    }
}

fn search_and_open(uia: &Uia, target: &str) -> Result<(), String> {
    let Some(edit) = open_search_editor(uia) else {
        return Err("未能打开搜索输入框".to_string());
    };
    let _ = click_element(uia, &edit);
    thread::sleep(Duration::from_millis(60));
    let edit = uia
        .root()
        .and_then(|root| find_search_editor(uia, &root))
        .unwrap_or(edit);
    if !set_value(&edit, target) {
        return Err("搜索框 ValuePattern.SetValue 失败".to_string());
    }
    thread::sleep(Duration::from_millis(180));

    let deadline = Instant::now() + Duration::from_millis(2600);
    let mut last_items: Vec<MatchEl> = Vec::new();
    loop {
        if let Some(popup) = find_search_popup(uia) {
            last_items = collect_search_items(uia, &popup);
            let candidates = pick_search_candidates(&last_items, target);
            for cand in candidates.into_iter().take(3) {
                if click_element(uia, &cand.el) {
                    if wait_for_title(uia, target, Duration::from_millis(1800)) {
                        close_popup_if_open(uia);
                        return Ok(());
                    }
                }
            }
        }
        if Instant::now() >= deadline {
            break;
        }
        thread::sleep(Duration::from_millis(150));
    }

    let mut names: Vec<String> = Vec::new();
    for item in last_items.iter() {
        let name = item.name.replace('\n', " ");
        if name.trim().is_empty() {
            continue;
        }
        if names.len() < 10 {
            names.push(format!(
                "{}({})",
                truncate_chars(&name, 24),
                item.class.trim_start_matches("mmui::")
            ));
        }
    }
    if names.is_empty() {
        Err("搜索结果为空或未出现匹配项".to_string())
    } else {
        Err(format!("搜索结果未匹配，候选：{}", names.join(" / ")))
    }
}

fn open_search_editor(uia: &Uia) -> Option<IUIAutomationElement> {
    if let Some(root) = uia.root() {
        if let Some(edit) = find_search_editor(uia, &root) {
            return Some(edit);
        }
        let mut nodes = 0usize;
        let entry = dfs_find(
            &uia.walker,
            &root,
            0,
            20,
            &mut nodes,
            2500,
            &|_ct, class, _aid, name| {
                class == "mmui::XSearchField" || (class == "mmui::XHBoxView" && name == "搜索")
            },
        )?;
        if !click_element(uia, &entry) {
            return None;
        }
    }
    let deadline = Instant::now() + Duration::from_millis(1500);
    loop {
        thread::sleep(Duration::from_millis(120));
        if let Some(root) = uia.root() {
            if let Some(edit) = find_search_editor(uia, &root) {
                return Some(edit);
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
    }
}

fn find_search_editor(uia: &Uia, root: &IUIAutomationElement) -> Option<IUIAutomationElement> {
    let mut nodes = 0usize;
    dfs_find(
        &uia.walker,
        root,
        0,
        24,
        &mut nodes,
        3000,
        &|ct, class, aid, name| {
            class == "mmui::XValidatorTextEdit"
                || (ct == 50004
                    && class != "mmui::ChatInputField"
                    && (aid.contains("search") || name == "搜索"))
        },
    )
}

fn find_search_popup(uia: &Uia) -> Option<IUIAutomationElement> {
    if let Some(root) = uia.root() {
        let mut nodes = 0usize;
        if let Some(popup) = dfs_find(
            &uia.walker,
            &root,
            0,
            16,
            &mut nodes,
            1500,
            &|_ct, class, _aid, _name| class == "mmui::SearchContentPopover",
        ) {
            if element_visible(&popup) {
                return Some(popup);
            }
        }
    }
    let mut hwnds: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_windows_proc),
            LPARAM(&mut hwnds as *mut Vec<HWND> as isize),
        );
    }
    let wx_pid = pid_of_window(uia.hwnd);
    for hwnd in hwnds {
        if pid_of_window(hwnd) != wx_pid || unsafe { !IsWindowVisible(hwnd).as_bool() } {
            continue;
        }
        if let Ok(root) = unsafe { uia.automation.ElementFromHandle(hwnd) } {
            if unsafe { prop_class(&root) } == "mmui::SearchContentPopover" {
                return Some(root);
            }
        }
    }
    None
}

fn element_visible(element: &IUIAutomationElement) -> bool {
    let rect = unsafe { element.CurrentBoundingRectangle().ok() };
    let Some(rect) = rect else {
        return false;
    };
    if rect.right <= rect.left || rect.bottom <= rect.top {
        return false;
    }
    if let Ok(handle) = unsafe { element.CurrentNativeWindowHandle() } {
        if !handle.0.is_null() && unsafe { !IsWindowVisible(handle).as_bool() } {
            return false;
        }
    }
    true
}

fn collect_session_cells(uia: &Uia, root: &IUIAutomationElement) -> Vec<MatchEl> {
    let mut nodes = 0usize;
    let mut out = Vec::new();
    dfs_collect(
        &uia.walker,
        root,
        0,
        28,
        &mut nodes,
        4000,
        &|_ct, class, aid, _name| {
            class == "mmui::ChatSessionCell" || aid.starts_with("session_item_")
        },
        &mut out,
    );
    out
}

fn collect_search_items(uia: &Uia, popup: &IUIAutomationElement) -> Vec<MatchEl> {
    let mut nodes = 0usize;
    let mut out = Vec::new();
    dfs_collect(
        &uia.walker,
        popup,
        0,
        14,
        &mut nodes,
        800,
        &|ct, _class, _aid, _name| ct == 50007,
        &mut out,
    );
    out
}

fn pick_search_candidates(items: &[MatchEl], target: &str) -> Vec<MatchEl> {
    let tnorm = norm_name(target);
    if tnorm.is_empty() {
        return Vec::new();
    }
    let mut primary = Vec::new();
    let mut secondary = Vec::new();
    for item in items {
        if center_of(&item.el).is_none() {
            continue;
        }
        let first = first_line_norm(&item.name);
        let full = norm_name(&item.name);
        let name_exact = first == tnorm || full == tnorm;
        let name_contains = full.contains(&tnorm);
        let is_function = item.aid.starts_with("search_item_function_");
        let is_recent = item.class.contains("SearchRecent");
        let is_generic_cell = item.class == "mmui::XTableCell";

        if item.aid.starts_with("search_item_") && !is_function && (name_exact || name_contains) {
            primary.push(item.clone());
        } else if !is_generic_cell
            && !is_recent
            && item.class != "mmui::SearchMessageCellView"
            && item.class.to_ascii_lowercase().contains("search")
            && name_exact
        {
            primary.push(item.clone());
        } else if item.class == "mmui::SearchMessageCellView" && name_exact {
            secondary.push(item.clone());
        }
    }
    primary.extend(secondary);
    primary
}

fn session_cell_matches(cell: &MatchEl, target: &str) -> bool {
    if center_of(&cell.el).is_none() {
        return false;
    }
    let trimmed_target = target.trim();
    if cell.aid == format!("session_item_{}", trimmed_target) {
        return true;
    }
    let target_norm = norm_name(trimmed_target);
    if target_norm.is_empty() {
        return false;
    }
    first_line_norm(&cell.name) == target_norm
}

fn cancel_search(uia: &Uia) {
    if find_search_popup(uia).is_some() {
        unsafe {
            send_esc();
        }
        thread::sleep(Duration::from_millis(180));
    }
    if let Some(root) = uia.root() {
        if let Some(edit) = find_search_editor(uia, &root) {
            let _ = set_value(&edit, "");
        }
    }
}

fn close_popup_if_open(uia: &Uia) {
    if find_search_popup(uia).is_some() {
        unsafe {
            send_esc();
        }
        thread::sleep(Duration::from_millis(180));
    }
}

fn submit_text_once(
    uia: &Uia,
    target: &str,
    text: &str,
    via_clipboard: bool,
) -> SubmitOutcome {
    if via_clipboard {
        let Some(input) = find_chat_input(uia) else {
            return SubmitOutcome::SetupFailed;
        };
        if !click_element(uia, &input) {
            return SubmitOutcome::SetupFailed;
        }
        unsafe {
            send_ctrl_a();
            thread::sleep(Duration::from_millis(30));
            send_delete();
        }
        thread::sleep(Duration::from_millis(100));
        let Some(input) = find_chat_input(uia) else {
            return SubmitOutcome::SetupFailed;
        };
        if let Some(value) = get_value(&input) {
            if !value.trim().is_empty() {
                return SubmitOutcome::SetupFailed;
            }
        }
        unsafe {
            send_ctrl_v();
        }
        thread::sleep(Duration::from_millis(320));
        let Some(input) = find_chat_input(uia) else {
            return SubmitOutcome::SetupFailed;
        };
        match get_value(&input) {
            Some(value) if text_matches(&value, text) => {}
            Some(_) => return SubmitOutcome::SetupFailed,
            None => {}
        }
    } else {
        let Some(input) = find_chat_input(uia) else {
            return SubmitOutcome::SetupFailed;
        };
        if !set_value(&input, text) {
            return SubmitOutcome::SetupFailed;
        }
        thread::sleep(Duration::from_millis(220));
        let Some(input) = find_chat_input(uia) else {
            return SubmitOutcome::SetupFailed;
        };
        match get_value(&input) {
            Some(value) if text_matches(&value, text) => {}
            Some(_) => return SubmitOutcome::SetupFailed,
            None => return SubmitOutcome::SetupFailed,
        }
    }

    if !title_matches_target(uia, target) {
        bot_log("🚫 [发送] 输入后会话已切走，放弃发送");
        return SubmitOutcome::NotSent;
    }
    let Some(btn) = find_send_button(uia) else {
        bot_log("⚠️ [发送] 未找到“发送”按钮");
        return SubmitOutcome::NotSent;
    };
    if !click_element(uia, &btn) {
        return SubmitOutcome::NotSent;
    }

    let deadline = Instant::now() + Duration::from_millis(1600);
    loop {
        if let Some(input) = find_chat_input(uia) {
            match get_value(&input) {
                Some(value) if value.trim().is_empty() => return SubmitOutcome::Sent,
                Some(_) => {}
                None => return SubmitOutcome::Uncertain,
            }
        } else if title_matches_target(uia, target) {
            return SubmitOutcome::Uncertain;
        }
        if Instant::now() >= deadline {
            return SubmitOutcome::NotSent;
        }
        thread::sleep(Duration::from_millis(120));
    }
}

fn find_chat_input(uia: &Uia) -> Option<IUIAutomationElement> {
    let root = uia.root()?;
    let mut nodes = 0usize;
    dfs_find(
        &uia.walker,
        &root,
        0,
        28,
        &mut nodes,
        4000,
        &|ct, class, aid, _name| {
            class == "mmui::ChatInputField"
                || (ct == 50004 && aid == "chat_input_field")
        },
    )
}

fn find_send_button(uia: &Uia) -> Option<IUIAutomationElement> {
    let root = uia.root()?;
    let mut nodes = 0usize;
    dfs_find(
        &uia.walker,
        &root,
        0,
        28,
        &mut nodes,
        4000,
        &|ct, _class, _aid, name| {
            ct == 50000
                && (name == "发送"
                    || name == "发送(S)"
                    || name.eq_ignore_ascii_case("Send")
                    || name.eq_ignore_ascii_case("Send(S)"))
        },
    )
}

fn clear_input_strict(uia: &Uia) -> bool {
    let Some(input) = find_chat_input(uia) else {
        return false;
    };
    if get_value(&input)
        .map(|v| v.trim().is_empty())
        .unwrap_or(false)
    {
        return true;
    }
    if set_value(&input, "") {
        thread::sleep(Duration::from_millis(120));
        if find_chat_input(uia)
            .and_then(|i| get_value(&i))
            .map(|v| v.trim().is_empty())
            .unwrap_or(false)
        {
            return true;
        }
    }
    let Some(input) = find_chat_input(uia) else {
        return false;
    };
    if !click_element(uia, &input) {
        return false;
    }
    unsafe {
        send_ctrl_a();
        thread::sleep(Duration::from_millis(30));
        send_delete();
    }
    thread::sleep(Duration::from_millis(120));
    match find_chat_input(uia).and_then(|i| get_value(&i)) {
        Some(v) => v.trim().is_empty(),
        None => true,
    }
}

fn current_chat_title(uia: &Uia) -> Option<String> {
    let root = uia.root()?;
    let mut nodes = 0usize;
    let el = dfs_find(
        &uia.walker,
        &root,
        0,
        28,
        &mut nodes,
        4000,
        &|_ct, _class, aid, _name| aid.ends_with("current_chat_name_label"),
    )?;
    unsafe { el.CurrentName().map(|b| b.to_string()).ok() }
}

fn title_matches_target(uia: &Uia, target: &str) -> bool {
    match current_chat_title(uia) {
        Some(title) => title_matches(&title, target),
        None => false,
    }
}

fn wait_for_title(uia: &Uia, target: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if title_matches_target(uia, target) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn title_matches(title: &str, target: &str) -> bool {
    let title_norm = norm_name(title);
    let target_norm = norm_name(target);
    !title_norm.is_empty() && title_norm == target_norm
}

// ---------------------------------------------------------------------------
// UIA 元素读取与查找
// ---------------------------------------------------------------------------

fn dfs_find<F>(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
    max_depth: usize,
    nodes: &mut usize,
    max_nodes: usize,
    pred: &F,
) -> Option<IUIAutomationElement>
where
    F: Fn(i32, &str, &str, &str) -> bool,
{
    if depth > max_depth || *nodes >= max_nodes {
        return None;
    }
    *nodes += 1;
    unsafe {
        let ctype = element.CurrentControlType().map(|v| v.0).unwrap_or(0);
        let class = prop_class(element);
        let aid = prop_aid(element);
        let name = prop_name(element);
        if pred(ctype, &class, &aid, &name) {
            return Some(element.clone());
        }
        let mut child = walker.GetFirstChildElement(element).ok();
        while let Some(node) = child {
            if let Some(found) = dfs_find(walker, &node, depth + 1, max_depth, nodes, max_nodes, pred)
            {
                return Some(found);
            }
            child = walker.GetNextSiblingElement(&node).ok();
        }
    }
    None
}

fn dfs_collect<F>(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
    max_depth: usize,
    nodes: &mut usize,
    max_nodes: usize,
    pred: &F,
    out: &mut Vec<MatchEl>,
) where
    F: Fn(i32, &str, &str, &str) -> bool,
{
    if depth > max_depth || *nodes >= max_nodes {
        return;
    }
    *nodes += 1;
    unsafe {
        let ctype = element.CurrentControlType().map(|v| v.0).unwrap_or(0);
        let class = prop_class(element);
        let aid = prop_aid(element);
        let name = prop_name(element);
        if pred(ctype, &class, &aid, &name) {
            out.push(MatchEl {
                el: element.clone(),
                class,
                aid,
                name,
            });
        }
        let mut child = walker.GetFirstChildElement(element).ok();
        while let Some(node) = child {
            dfs_collect(
                walker,
                &node,
                depth + 1,
                max_depth,
                nodes,
                max_nodes,
                pred,
                out,
            );
            child = walker.GetNextSiblingElement(&node).ok();
        }
    }
}

unsafe fn prop_class(element: &IUIAutomationElement) -> String {
    element
        .CurrentClassName()
        .map(|b| b.to_string())
        .unwrap_or_default()
}

unsafe fn prop_aid(element: &IUIAutomationElement) -> String {
    element
        .CurrentAutomationId()
        .map(|b| b.to_string())
        .unwrap_or_default()
}

unsafe fn prop_name(element: &IUIAutomationElement) -> String {
    element
        .CurrentName()
        .map(|b| b.to_string())
        .unwrap_or_default()
}

fn get_value(element: &IUIAutomationElement) -> Option<String> {
    unsafe {
        let pattern: IUIAutomationValuePattern = element
            .GetCurrentPatternAs(UIA_ValuePatternId)
            .ok()?;
        pattern.CurrentValue().ok().map(|b| b.to_string())
    }
}

fn set_value(element: &IUIAutomationElement, value: &str) -> bool {
    unsafe {
        let Ok(pattern) = element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
        else {
            return false;
        };
        let bstr = BSTR::from(value);
        pattern.SetValue(&bstr).is_ok()
    }
}

fn center_of(element: &IUIAutomationElement) -> Option<(i32, i32)> {
    let rect = unsafe { element.CurrentBoundingRectangle().ok()? };
    let width = rect.right - rect.left;
    let height = rect.bottom - rect.top;
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2))
}

// ---------------------------------------------------------------------------
// 文本 / 名称归一化
// ---------------------------------------------------------------------------

fn strip_member_count(name: &str) -> String {
    let trimmed = name.trim();
    for (open, close) in [('(', ')'), ('（', '）')] {
        if trimmed.ends_with(close) {
            if let Some(pos) = trimmed.rfind(open) {
                let inner = &trimmed[pos + open.len_utf8()..trimmed.len() - close.len_utf8()];
                if !inner.is_empty() && inner.chars().all(|c| c.is_ascii_digit()) {
                    return trimmed[..pos].trim().to_string();
                }
            }
        }
    }
    trimmed.to_string()
}

fn norm_name(name: &str) -> String {
    let mut out = String::new();
    for ch in strip_member_count(name).to_lowercase().chars() {
        if ch.is_whitespace() || "^_~-., '\"`*#@!:;|/\\".contains(ch) {
            continue;
        }
        let mapped = match ch {
            '0' => 'o',
            '1' | 'i' => 'l',
            other => other,
        };
        out.push(mapped);
    }
    out
}

fn first_line_norm(name: &str) -> String {
    name.lines()
        .find(|line| !line.trim().is_empty())
        .map(norm_name)
        .unwrap_or_default()
}

fn norm_text(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim_end_matches('\u{FFFC}')
        .trim_end()
        .to_string()
}

fn text_matches(actual: &str, expected: &str) -> bool {
    norm_text(actual) == norm_text(expected)
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max).collect();
        out.push('…');
        out
    }
}

// ---------------------------------------------------------------------------
// 键鼠输入 / 前台激活 / 剪贴板
// ---------------------------------------------------------------------------

fn activate_wechat(hwnd: HWND) -> bool {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
            thread::sleep(Duration::from_millis(40));
        }
        let cur_fore = GetForegroundWindow();
        if cur_fore == hwnd {
            return true;
        }
        let cur_thread = if cur_fore.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(cur_fore, None)
        };
        let wx_thread = GetWindowThreadProcessId(hwnd, None);
        let my_thread = GetCurrentThreadId();
        let mut attached_cur = false;
        let mut attached_my = false;
        if cur_thread != 0 && cur_thread != wx_thread {
            attached_cur = AttachThreadInput(cur_thread, wx_thread, TRUE).as_bool();
        }
        if my_thread != 0 && my_thread != wx_thread {
            attached_my = AttachThreadInput(my_thread, wx_thread, TRUE).as_bool();
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetWindowPos(
            hwnd,
            HWND_TOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW,
        );
        let _ = SetForegroundWindow(hwnd);
        let _ = BringWindowToTop(hwnd);
        let _ = SwitchToThisWindow(hwnd, TRUE);
        let _ = SetWindowPos(
            hwnd,
            HWND_NOTOPMOST,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        if attached_cur {
            let _ = AttachThreadInput(cur_thread, wx_thread, BOOL(0));
        }
        if attached_my {
            let _ = AttachThreadInput(my_thread, wx_thread, BOOL(0));
        }
        thread::sleep(Duration::from_millis(50));
        GetForegroundWindow() == hwnd
    }
}

fn wechat_has_foreground(hwnd: HWND) -> bool {
    unsafe {
        let fg = GetForegroundWindow();
        if fg == hwnd {
            return true;
        }
        if fg.0.is_null() {
            return false;
        }
        pid_of_window(fg) != 0 && pid_of_window(fg) == pid_of_window(hwnd)
    }
}

fn ensure_wechat_foreground(hwnd: HWND) -> bool {
    if wechat_has_foreground(hwnd) {
        true
    } else {
        activate_wechat(hwnd)
    }
}

fn restore_foreground(orig_hwnd: HWND, wx_hwnd: HWND) {
    unsafe {
        if orig_hwnd.0.is_null() || orig_hwnd == wx_hwnd {
            return;
        }
        let _ = SetForegroundWindow(orig_hwnd);
        if GetForegroundWindow() == orig_hwnd {
            return;
        }
        let fg = GetForegroundWindow();
        let fg_thread = if fg.0.is_null() {
            0
        } else {
            GetWindowThreadProcessId(fg, None)
        };
        let my_thread = GetCurrentThreadId();
        let mut attached = false;
        if fg_thread != 0 && fg_thread != my_thread {
            attached = AttachThreadInput(my_thread, fg_thread, TRUE).as_bool();
        }
        let _ = SetForegroundWindow(orig_hwnd);
        if attached {
            let _ = AttachThreadInput(my_thread, fg_thread, BOOL(0));
        }
        thread::sleep(Duration::from_millis(20));
    }
}

fn restore_cursor(old: POINT) {
    if old.x != 0 || old.y != 0 {
        unsafe {
            let _ = SetCursorPos(old.x, old.y);
        }
    }
}

fn click_element(uia: &Uia, element: &IUIAutomationElement) -> bool {
    let Some((x, y)) = center_of(element) else {
        return false;
    };
    if let Some(rect) = platform::window_rect(uia.hwnd) {
        if x < rect.left || x > rect.right || y < rect.top || y > rect.bottom {
            return false;
        }
    }
    if !ensure_wechat_foreground(uia.hwnd) {
        return false;
    }
    unsafe {
        let _ = SetCursorPos(x, y);
        thread::sleep(Duration::from_millis(25));
        mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
        thread::sleep(Duration::from_millis(35));
        mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
    }
    thread::sleep(Duration::from_millis(80));
    true
}

unsafe fn make_key_input(vk: VIRTUAL_KEY, keyup: bool) -> INPUT {
    let scan = MapVirtualKeyW(vk.0 as u32, MAPVK_VK_TO_VSC) as u16;
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: if keyup {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

unsafe fn send_key_evt(vk: VIRTUAL_KEY, keyup: bool) {
    let input = make_key_input(vk, keyup);
    SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
}

unsafe fn send_ctrl_v() {
    let inputs = [
        make_key_input(VK_CONTROL, false),
        make_key_input(VK_V, false),
        make_key_input(VK_V, true),
        make_key_input(VK_CONTROL, true),
    ];
    SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
}

unsafe fn send_ctrl_a() {
    let inputs = [
        make_key_input(VK_CONTROL, false),
        make_key_input(VIRTUAL_KEY(0x41), false),
        make_key_input(VIRTUAL_KEY(0x41), true),
        make_key_input(VK_CONTROL, true),
    ];
    SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
}

unsafe fn send_delete() {
    send_key_evt(VIRTUAL_KEY(0x2E), false);
    send_key_evt(VIRTUAL_KEY(0x2E), true);
}

unsafe fn send_esc() {
    send_key_evt(VIRTUAL_KEY(0x1B), false);
    thread::sleep(Duration::from_millis(15));
    send_key_evt(VIRTUAL_KEY(0x1B), true);
}

fn clipboard_get_text() -> String {
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT.0 as u32).is_err() {
            return String::new();
        }
        if OpenClipboard(HWND(std::ptr::null_mut())).is_err() {
            return String::new();
        }
        let mut out = String::new();
        if let Ok(handle) = GetClipboardData(CF_UNICODETEXT.0 as u32) {
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if !ptr.is_null() {
                let mut len = 0usize;
                while *ptr.add(len) != 0 && len < 1_000_000 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr, len);
                out = String::from_utf16_lossy(slice);
                let _ = GlobalUnlock(hglobal);
            }
        }
        let _ = CloseClipboard();
        out
    }
}

fn clipboard_set_text(text: &str) -> bool {
    unsafe {
        if OpenClipboard(HWND(std::ptr::null_mut())).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * 2;
        let Ok(hglobal) = GlobalAlloc(GMEM_MOVEABLE, bytes) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hglobal) as *mut u8;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr, bytes);
        let _ = GlobalUnlock(hglobal);
        let ok = SetClipboardData(CF_UNICODETEXT.0 as u32, HANDLE(hglobal.0)).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

fn clipboard_set_image(path: &std::path::Path) -> bool {
    let Ok(img) = image::open(path) else {
        return false;
    };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 || w > 20000 || h > 20000 {
        return false;
    }
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w as i32,
        biHeight: h as i32,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        biSizeImage: w * h * 4,
        ..Default::default()
    };
    let header_bytes = unsafe {
        std::slice::from_raw_parts(
            &header as *const BITMAPINFOHEADER as *const u8,
            std::mem::size_of::<BITMAPINFOHEADER>(),
        )
    };
    let pixel_len = (w as usize) * (h as usize) * 4;
    let total = header_bytes.len() + pixel_len;
    unsafe {
        if OpenClipboard(HWND(std::ptr::null_mut())).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hglobal) = GlobalAlloc(GMEM_MOVEABLE, total) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hglobal) as *mut u8;
        if ptr.is_null() {
            let _ = CloseClipboard();
            return false;
        }
        std::ptr::copy_nonoverlapping(header_bytes.as_ptr(), ptr, header_bytes.len());
        let pixels = ptr.add(header_bytes.len());
        for row in 0..h {
            let src_y = h - 1 - row;
            for col in 0..w {
                let p = rgba.get_pixel(col, src_y);
                let off = ((row * w + col) * 4) as usize;
                *pixels.add(off) = p[2];
                *pixels.add(off + 1) = p[1];
                *pixels.add(off + 2) = p[0];
                *pixels.add(off + 3) = 255;
            }
        }
        let _ = GlobalUnlock(hglobal);
        let ok = SetClipboardData(CF_DIB.0 as u32, HANDLE(hglobal.0)).is_ok();
        let _ = CloseClipboard();
        ok
    }
}

// ---------------------------------------------------------------------------
// Qt accessibility gate 热激活（Weixin.dll 1 字节）
// ---------------------------------------------------------------------------

unsafe extern "system" fn enum_windows_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<HWND>);
    list.push(hwnd);
    TRUE
}

fn pid_of_window(hwnd: HWND) -> u32 {
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    pid
}

fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

unsafe fn find_weixin_module(pid: u32) -> Option<(usize, String)> {
    let flags = CREATE_TOOLHELP_SNAPSHOT_FLAGS(TH32CS_SNAPMODULE.0 | TH32CS_SNAPMODULE32.0);
    let snapshot = CreateToolhelp32Snapshot(flags, pid).ok()?;
    let mut entry = MODULEENTRY32W {
        dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
        ..Default::default()
    };
    let mut found = None;
    let mut ok = Module32FirstW(snapshot, &mut entry).is_ok();
    while ok {
        let name = wide_to_string(&entry.szModule).to_ascii_lowercase();
        if name == "weixin.dll" {
            found = Some((
                entry.modBaseAddr as usize,
                wide_to_string(&entry.szExePath),
            ));
            break;
        }
        ok = Module32NextW(snapshot, &mut entry).is_ok();
    }
    let _ = CloseHandle(snapshot);
    found
}

unsafe fn read_process_u8(handle: HANDLE, address: usize) -> Option<u8> {
    let mut value = 0u8;
    ReadProcessMemory(
        handle,
        address as *const c_void,
        &mut value as *mut u8 as *mut c_void,
        1,
        None,
    )
    .ok()?;
    Some(value)
}

unsafe fn write_process_u8(handle: HANDLE, address: usize, value: u8) -> bool {
    WriteProcessMemory(
        handle,
        address as *const c_void,
        &value as *const u8 as *const c_void,
        1,
        None,
    )
    .is_ok()
}

unsafe fn tree_materialized(automation: &IUIAutomation, hwnd: HWND) -> bool {
    let Ok(root) = automation.ElementFromHandle(hwnd) else {
        return false;
    };
    let root_class = root
        .CurrentClassName()
        .map(|b| b.to_string())
        .unwrap_or_default();
    if !root_class.starts_with("mmui::") {
        return false;
    }
    if root_class != "mmui::MainWindow" {
        return true;
    }
    if let Ok(walker) = automation.RawViewWalker() {
        let mut nodes = 0usize;
        if contains_mmui_content(&walker, &root, 0, &mut nodes) {
            return true;
        }
    }
    false
}

unsafe fn contains_mmui_content(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
    nodes: &mut usize,
) -> bool {
    if depth > 8 || *nodes >= 200 {
        return false;
    }
    *nodes += 1;
    let class_name = element
        .CurrentClassName()
        .map(|b| b.to_string())
        .unwrap_or_default();
    if class_name == "mmui::MainView"
        || class_name == "mmui::ChatMasterView"
        || class_name == "mmui::XSplitterView"
    {
        return true;
    }
    let mut child = walker.GetFirstChildElement(element).ok();
    while let Some(node) = child {
        if contains_mmui_content(walker, &node, depth + 1, nodes) {
            return true;
        }
        child = walker.GetNextSiblingElement(&node).ok();
    }
    false
}

struct PeSection {
    rva: u32,
    vsize: u32,
    raw_ptr: u32,
    raw_size: u32,
    chars: u32,
}

fn read_u16_le(data: &[u8], off: usize) -> Option<u16> {
    let bytes = data.get(off..off + 2)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let bytes = data.get(off..off + 4)?;
    Some(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_i32_le(data: &[u8], off: usize) -> Option<i32> {
    read_u32_le(data, off).map(|v| v as i32)
}

fn parse_pe_sections(data: &[u8]) -> Vec<PeSection> {
    let Some(pe_off) = read_u32_le(data, 0x3C).map(|v| v as usize) else {
        return Vec::new();
    };
    if !data
        .get(pe_off..pe_off + 4)
        .map(|s| s == b"PE\0\0")
        .unwrap_or(false)
    {
        return Vec::new();
    }
    let coff = pe_off + 4;
    let count = read_u16_le(data, coff + 2).unwrap_or(0) as usize;
    let opt_size = read_u16_le(data, coff + 16).unwrap_or(0) as usize;
    let sec_off = coff + 20 + opt_size;
    let mut sections = Vec::with_capacity(count);
    for i in 0..count {
        let off = sec_off + i * 40;
        let (Some(vsize), Some(rva), Some(raw_size), Some(raw_ptr), Some(chars)) = (
            read_u32_le(data, off + 8),
            read_u32_le(data, off + 12),
            read_u32_le(data, off + 16),
            read_u32_le(data, off + 20),
            read_u32_le(data, off + 36),
        ) else {
            break;
        };
        sections.push(PeSection {
            rva,
            vsize,
            raw_ptr,
            raw_size,
            chars,
        });
    }
    sections
}

fn offset_to_rva(sections: &[PeSection], off: usize) -> Option<u32> {
    for section in sections {
        let start = section.raw_ptr as usize;
        let end = start.saturating_add(section.raw_size as usize);
        if off >= start && off < end {
            return Some(section.rva.wrapping_add((off - start) as u32));
        }
    }
    None
}

fn rva_in_section(sections: &[PeSection], rva: u32, chars_mask: u32) -> bool {
    sections.iter().any(|section| {
        let size = section.vsize.max(section.raw_size);
        rva >= section.rva
            && rva < section.rva.saturating_add(size)
            && (section.chars & chars_mask) != 0
    })
}

fn rip_xrefs(data: &[u8], sections: &[PeSection], target_rva: u32) -> Vec<u32> {
    let mut hits = Vec::new();
    for section in sections {
        if section.chars & IMAGE_SCN_MEM_EXECUTE == 0 {
            continue;
        }
        let start = section.raw_ptr as usize;
        let end = start
            .saturating_add(section.raw_size as usize)
            .min(data.len());
        if end <= start + 8 {
            continue;
        }
        let mut i = start;
        while i + 7 <= end {
            let b0 = data[i];
            if (0x40..=0x4F).contains(&b0) && data[i + 1] == 0x8D && (data[i + 2] & 0xC7) == 0x05 {
                if let Some(disp) = read_i32_le(data, i + 3) {
                    let insn_rva = section.rva as i64 + (i - start) as i64;
                    if insn_rva + 7 + disp as i64 == target_rva as i64 {
                        hits.push(insn_rva as u32);
                    }
                }
            }
            if b0 == 0x8D && (data[i + 1] & 0xC7) == 0x05 {
                if let Some(disp) = read_i32_le(data, i + 2) {
                    let insn_rva = section.rva as i64 + (i - start) as i64;
                    if insn_rva + 6 + disp as i64 == target_rva as i64 {
                        hits.push(insn_rva as u32);
                    }
                }
            }
            i += 1;
        }
    }
    hits
}

fn scan_gate_rvas(dll_path: &str) -> Vec<u32> {
    let Ok(data) = fs::read(dll_path) else {
        return Vec::new();
    };
    let sections = parse_pe_sections(&data);
    if sections.is_empty() {
        return Vec::new();
    }
    let core_pattern = b"qt.accessibility.core";
    let core_off = data
        .windows(core_pattern.len())
        .position(|w| w == core_pattern);
    let core_xrefs = core_off
        .and_then(|off| offset_to_rva(&sections, off))
        .map(|rva| rip_xrefs(&data, &sections, rva))
        .unwrap_or_default();

    let mut found: Vec<(u32, u32)> = Vec::new();
    let n = data.len();
    let mut i = 0usize;
    while i + 18 <= n {
        if data[i] == 0x48
            && data[i + 1] == 0x85
            && data[i + 2] == 0xC9
            && data[i + 3] == 0x0F
            && data[i + 4] == 0x84
            && data[i + 9] == 0x80
            && data[i + 10] == 0x3D
            && data[i + 15] == 0x00
            && data[i + 16] == 0x0F
            && data[i + 17] == 0x84
        {
            if let (Some(match_rva), Some(disp_rva)) =
                (offset_to_rva(&sections, i), offset_to_rva(&sections, i + 11))
            {
                if rva_in_section(&sections, match_rva, IMAGE_SCN_MEM_EXECUTE) {
                    if let Some(disp) = read_i32_le(&data, i + 11) {
                        let cmp_rva = disp_rva as i64 - 2;
                        let target = cmp_rva + 7 + disp as i64;
                        if target > 0 && target <= u32::MAX as i64 {
                            let target_rva = target as u32;
                            if rva_in_section(&sections, target_rva, IMAGE_SCN_MEM_WRITE) {
                                let dist = if core_xrefs.is_empty() {
                                    u32::MAX
                                } else {
                                    core_xrefs
                                        .iter()
                                        .map(|x| {
                                            (*x as i64 - match_rva as i64)
                                                .unsigned_abs()
                                                .min(u32::MAX as u64)
                                                as u32
                                        })
                                        .min()
                                        .unwrap_or(u32::MAX)
                                };
                                found.push((dist, target_rva));
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }

    if found.is_empty() {
        return Vec::new();
    }
    found.sort_by_key(|(dist, _)| *dist);
    let near: Vec<u32> = found
        .iter()
        .filter(|(dist, _)| *dist <= 0x20000)
        .map(|(_, rva)| *rva)
        .collect();
    let mut out: Vec<u32> = if !near.is_empty() {
        near
    } else {
        found.iter().map(|(_, rva)| *rva).collect()
    };
    out.dedup();
    out
}
