//! Win32 platform helpers: WeChat window detection, off-screen move/restore,
//! process helpers for the bot, and desktop shortcut creation.

use once_cell::sync::Lazy;
use parking_lot::Mutex;
use serde_json::Value;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::Command;
use windows::core::PWSTR;
use windows::Win32::Foundation::{BOOL, CloseHandle, HWND, LPARAM, RECT, TRUE};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, TerminateProcess, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumWindows, GetClassNameW, GetForegroundWindow, GetSystemMetrics,
    GetWindowPlacement, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindow, IsWindowVisible, SetForegroundWindow, SetWindowPos, ShowWindow, SWP_NOACTIVATE,
    SWP_SHOWWINDOW, SW_HIDE, SW_RESTORE, WINDOWPLACEMENT,
    SM_CXVIRTUALSCREEN,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
};

#[derive(Clone, Copy, Debug)]
pub struct WinRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl WinRect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

pub fn hwnd_from_isize(v: isize) -> HWND {
    HWND(v as *mut core::ffi::c_void)
}

pub fn hwnd_to_isize(h: HWND) -> isize {
    h.0 as isize
}

static WX_HWND_CACHE: Lazy<Mutex<Option<(isize, u32)>>> = Lazy::new(|| Mutex::new(None));

fn wide_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn get_class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    unsafe {
        GetClassNameW(hwnd, &mut buf);
    }
    wide_to_string(&buf)
}

fn get_window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    unsafe {
        GetWindowTextW(hwnd, &mut buf);
    }
    wide_to_string(&buf)
}

pub fn window_rect(hwnd: HWND) -> Option<WinRect> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect) }.ok()?;
    Some(WinRect { left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom })
}

pub fn is_iconic(hwnd: HWND) -> bool {
    unsafe { IsIconic(hwnd).as_bool() }
}

pub fn is_visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd).as_bool() }
}

pub fn process_image_name(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let mut name = String::new();
        if QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len).is_ok() {
            name = wide_to_string(&buf[..len as usize]).to_lowercase();
        }
        let _ = CloseHandle(h);
        name
    }
}

fn hwnd_process_name(hwnd: HWND) -> String {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return String::new();
        }
        let full = process_image_name(pid);
        full.rsplit(['\\', '/']).next().unwrap_or("").to_string()
    }
}

fn window_effective_size(hwnd: HWND) -> (i32, i32) {
    let mut w = 0;
    let mut h = 0;
    if let Some(rect) = window_rect(hwnd) {
        w = rect.width();
        h = rect.height();
    }
    if is_iconic(hwnd) {
        unsafe {
            let mut wp = WINDOWPLACEMENT {
                length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
                ..std::mem::zeroed()
            };
            if GetWindowPlacement(hwnd, &mut wp).is_ok() {
                let r = wp.rcNormalPosition;
                let nw = r.right - r.left;
                let nh = r.bottom - r.top;
                if nw > 0 && nh > 0 {
                    return (nw, nh);
                }
            }
        }
    }
    (w, h)
}

fn is_valid_wechat_hwnd(hwnd: HWND) -> Option<u32> {
    unsafe {
        if !IsWindow(hwnd).as_bool() {
            return None;
        }
    }
    let class = get_class_name(hwnd);
    let title = get_window_title(hwnd);
    let main_title = title == "微信" || title == "WeChat" || title == "Weixin";
    let is_v4 = class.contains("QWindowIcon") || class.trim() == "Q";
    let is_v3 = class.contains("WeChatMainWndForPC");
    let proc = hwnd_process_name(hwnd);
    let proc_ok = proc.is_empty() || proc == "wechat.exe" || proc == "weixin.exe";
    if !proc_ok {
        return None;
    }
    if proc.is_empty() && !is_v3 && !main_title {
        return None;
    }
    if !is_v4 && !is_v3 && !(main_title && !proc.is_empty()) {
        return None;
    }
    let (w, h) = window_effective_size(hwnd);
    if w < 300 || h < 200 {
        return None;
    }
    if title == "Weixin" && !is_visible(hwnd) {
        return None;
    }
    Some(if is_v3 { 3 } else { 4 })
}

struct Candidate {
    main_title: bool,
    visible: bool,
    not_iconic: bool,
    area: i64,
    hwnd: isize,
    ver: u32,
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let class = get_class_name(hwnd);
    let title = get_window_title(hwnd);
    let proc = hwnd_process_name(hwnd);
    let main_title = title == "微信" || title == "WeChat" || title == "Weixin";
    let is_v4 = class.contains("QWindowIcon") || class.trim() == "Q";
    let is_v3 = class.contains("WeChatMainWndForPC");
    let proc_ok = proc.is_empty() || proc == "wechat.exe" || proc == "weixin.exe";
    if !proc_ok {
        return TRUE;
    }
    if proc.is_empty() && !is_v3 && !main_title {
        return TRUE;
    }
    if !is_v4 && !is_v3 && !(main_title && !proc.is_empty()) {
        return TRUE;
    }
    let (w, h) = window_effective_size(hwnd);
    let area = (w.max(0) as i64) * (h.max(0) as i64);
    let vis = is_visible(hwnd);
    let iconic = is_iconic(hwnd);
    let shell = title == "Weixin" && (!vis || w < 300 || h < 200);
    if shell {
        if vis {
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        return TRUE;
    }
    if w >= 300 && h >= 200 {
        let candidates = &mut *(lparam.0 as *mut Vec<Candidate>);
        candidates.push(Candidate {
            main_title,
            visible: vis,
            not_iconic: !iconic,
            area,
            hwnd: hwnd_to_isize(hwnd),
            ver: if is_v3 { 3 } else { 4 },
        });
    }
    TRUE
}

pub fn get_wechat_hwnd(force_refresh: bool) -> Option<(HWND, u32)> {
    if !force_refresh {
        if let Some((v, ver)) = *WX_HWND_CACHE.lock() {
            let hwnd = hwnd_from_isize(v);
            if let Some(found) = is_valid_wechat_hwnd(hwnd) {
                return Some((hwnd, found));
            }
            let mut cache = WX_HWND_CACHE.lock();
            if let Some((cur, _)) = *cache {
                if cur == v {
                    *cache = None;
                }
            }
        }
    }
    let mut candidates: Vec<Candidate> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut candidates as *mut Vec<Candidate> as isize));
    }
    if candidates.is_empty() {
        *WX_HWND_CACHE.lock() = None;
        return None;
    }
    candidates.sort_by(|a, b| {
        (b.main_title, b.visible, b.not_iconic, b.area).cmp(&(a.main_title, a.visible, a.not_iconic, a.area))
    });
    let best = &candidates[0];
    let hwnd = hwnd_from_isize(best.hwnd);
    *WX_HWND_CACHE.lock() = Some((best.hwnd, best.ver));
    Some((hwnd, best.ver))
}

pub fn virtual_desktop_rect() -> (i32, i32, i32, i32) {
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if vw > 0 && vh > 0 {
            return (vx, vy, vw, vh);
        }
    }
    (0, 0, 1920, 1080)
}

pub fn is_rect_offscreen(rect: &WinRect) -> bool {
    let (vx, vy, vw, vh) = virtual_desktop_rect();
    rect.right <= vx - 50 || rect.bottom <= vy - 50 || rect.left >= vx + vw + 50 || rect.top >= vy + vh + 50
}

pub fn compute_offscreen_origin(w: i32, h: i32) -> (i32, i32) {
    let (vx, vy, _, _) = virtual_desktop_rect();
    (vx.min(0) - w.max(2000), vy.min(0) - h.max(2000))
}

pub fn get_wechat_normal_rect(hwnd: HWND) -> Option<[i32; 4]> {
    unsafe {
        let mut wp = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..std::mem::zeroed()
        };
        if GetWindowPlacement(hwnd, &mut wp).is_ok() {
            let r = wp.rcNormalPosition;
            let rect = WinRect { left: r.left, top: r.top, right: r.right, bottom: r.bottom };
            if rect.width() >= 400 && rect.height() >= 300 && !is_rect_offscreen(&rect) {
                return Some([rect.left, rect.top, rect.width(), rect.height()]);
            }
        }
    }
    if let Some(rect) = window_rect(hwnd) {
        if rect.width() >= 400 && rect.height() >= 300 && !is_rect_offscreen(&rect) {
            return Some([rect.left, rect.top, rect.width(), rect.height()]);
        }
    }
    None
}

pub fn sanitize_window_rect(rect_val: Option<&Value>) -> (i32, i32, i32, i32) {
    let default_rect = (100, 100, 1100, 750);
    let mut x = default_rect.0;
    let mut y = default_rect.1;
    let mut w = default_rect.2;
    let mut h = default_rect.3;
    if let Some(Value::Array(arr)) = rect_val {
        if arr.len() >= 4 {
            if let (Some(xv), Some(yv), Some(wv), Some(hv)) = (
                arr[0].as_f64(),
                arr[1].as_f64(),
                arr[2].as_f64(),
                arr[3].as_f64(),
            ) {
                x = xv as i32;
                y = yv as i32;
                w = wv as i32;
                h = hv as i32;
            }
        }
    }
    if w < 400 || h < 300 {
        w = default_rect.2;
        h = default_rect.3;
    }
    let (vx, vy, vw, vh) = virtual_desktop_rect();
    let sw = unsafe { GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CXSCREEN) }.max(1);
    let sh = unsafe { GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_CYSCREEN) }.max(1);
    let (work_left, work_top, work_w, work_h) = (0, 0, sw, sh);
    let visible = (x + w) > (vx + 80)
        && x < (vx + vw - 80)
        && y >= (vy - 40)
        && y < (vy + vh - 80);
    if !visible {
        x = work_left + 50.max((work_w - w) / 2);
        y = work_top + 50.max((work_h - h) / 2);
    }
    (x, y, w, h)
}

pub fn move_wechat_offscreen(hwnd: HWND, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = SetWindowPos(
            hwnd,
            HWND(std::ptr::null_mut()),
            x,
            y,
            w,
            h,
            SWP_SHOWWINDOW | SWP_NOACTIVATE,
        );
    }
}

pub fn restore_wechat(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, bring_to_front: bool) {
    unsafe {
        let _ = ShowWindow(hwnd, SW_RESTORE);
        if bring_to_front {
            let _ = SetWindowPos(hwnd, HWND(-1isize as *mut core::ffi::c_void), x, y, w, h, SWP_SHOWWINDOW);
            let _ = SetWindowPos(
                hwnd,
                HWND(-2isize as *mut core::ffi::c_void),
                0,
                0,
                0,
                0,
                windows::Win32::UI::WindowsAndMessaging::SWP_NOMOVE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOSIZE
                    | windows::Win32::UI::WindowsAndMessaging::SWP_NOACTIVATE,
            );
            let _ = SetForegroundWindow(hwnd);
            let _ = BringWindowToTop(hwnd);
        } else {
            let _ = SetWindowPos(hwnd, HWND(std::ptr::null_mut()), x, y, w, h, SWP_SHOWWINDOW | SWP_NOACTIVATE);
        }
    }
}

pub fn get_foreground_hwnd() -> HWND {
    unsafe { GetForegroundWindow() }
}

// ---------------------------------------------------------------------------
// Bot process helpers
// ---------------------------------------------------------------------------

pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        match OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
            Ok(h) => {
                let _ = CloseHandle(h);
                true
            }
            Err(_) => false,
        }
    }
}

pub fn process_executable(pid: u32) -> Option<PathBuf> {
    if pid == 0 {
        return None;
    }
    let name = process_image_name(pid);
    if name.is_empty() {
        None
    } else {
        Some(PathBuf::from(name))
    }
}

pub fn kill_pid(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) else {
            return false;
        };
        let ok = TerminateProcess(h, 1).is_ok();
        let _ = CloseHandle(h);
        ok
    }
}

pub fn read_pid_file(path: &std::path::Path) -> Option<u32> {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
}

pub fn spawn_bot_process(exe: &std::path::Path, cwd: &std::path::Path) -> Result<u32, String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let child = Command::new(exe)
        .arg("--bot")
        .current_dir(cwd)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("启动后台进程失败: {}", e))?;
    Ok(child.id())
}

pub fn create_desktop_shortcut() -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe_str = exe.to_string_lossy().replace('\'', "''");
    let ws = crate::paths::workspace_dir().to_string_lossy().replace('\'', "''");
    let script = format!(
        "$ws = New-Object -ComObject WScript.Shell; $desktop = [Environment]::GetFolderPath('Desktop'); $lnk = Join-Path $desktop '微信AI回复助手.lnk'; $sc = $ws.CreateShortcut($lnk); $sc.TargetPath = '{}'; $sc.WorkingDirectory = '{}'; $sc.Description = '微信 AI 回复助手'; $sc.Save()",
        exe_str, ws
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .creation_flags(0x0800_0000)
        .status()
        .map_err(|e| format!("创建快捷方式失败: {}", e))?;
    if status.success() {
        Ok("微信AI回复助手.lnk".to_string())
    } else {
        Err("创建快捷方式失败".to_string())
    }
}

#[allow(dead_code)]
fn _unused(_: WINDOWPLACEMENT) {}
