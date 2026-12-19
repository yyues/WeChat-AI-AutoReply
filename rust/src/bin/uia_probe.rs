//! UI Automation 控件树探测工具：用于确认当前微信版本的控件结构。
//!
//! 用法：
//!   cargo run --bin uia_probe
//!   cargo run --bin uia_probe -- --max-depth 12 --max-nodes 3000 --out probe.txt
//!   cargo run --bin uia_probe -- --wake      # 热激活 Qt accessibility gate 后探测
//!   cargo run --bin uia_probe -- --off       # 关闭控件树（把 gate 字节写回 0）
//!
//! 说明：微信 4.1+ 默认按需暴露 UIA 控件树，冷态下只能拿到 Qt 外壳窗口；
//! `--wake` 会扫描 Weixin.dll 的 Qt accessibility gate 并把 active 字节写成 1，
//! 不注入 DLL、不挂钩子；需要与微信进程同级权限（不要用管理员运行）。

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::ffi::c_void;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use windows::core::{BSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, CloseHandle, HANDLE, HGLOBAL, HWND, LPARAM, RECT, TRUE};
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
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_ACCESS_RIGHTS, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker,
    IUIAutomationValuePattern, UIA_ValuePatternId,
};
use windows::Win32::UI::HiDpi::{
    SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    mouse_event, MapVirtualKeyW, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD,
    KEYBDINPUT, KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, VIRTUAL_KEY, VK_CONTROL, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, EnumChildWindows, EnumWindows, GetClassNameW, GetForegroundWindow,
    GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible, SetCursorPos,
    SetForegroundWindow, SetWindowPos, ShowWindow, SwitchToThisWindow, HWND_NOTOPMOST, HWND_TOPMOST,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SW_RESTORE, SW_SHOW,
};

struct Options {
    max_depth: usize,
    max_nodes: usize,
    out: Option<String>,
    all: bool,
    wake: bool,
    off: bool,
    rva: Option<u32>,
    search_probe: bool,
    keyword: Option<String>,
}

struct Coverage {
    flags: BTreeMap<&'static str, bool>,
}

impl Coverage {
    fn new() -> Self {
        let keys = [
            "根窗口: mmui::MainWindow",
            "独立会话窗: mmui::FramelessMainWindow",
            "会话区: mmui::ChatMasterView",
            "搜索框(旧): mmui::XSearchField",
            "搜索入口(4.2): Name=搜索 的 HBoxView",
            "会话列表: mmui::ChatSessionList",
            "会话表格: mmui::XTableView",
            "会话项(4.2): mmui::ChatSessionCell / session_item_*",
            "聊天页: mmui::ChatMessagePage",
            "聊天容器: mmui::XSplitterView",
            "消息列表: mmui::MessageView",
            "消息列表(4.2): mmui::RecyclerListView",
            "输入框: mmui::ChatInputField",
            "输入框 ValuePattern: 可读取",
            "发送按钮: 发送 / 发送(S) / Send(S)",
            "会话信息(旧): mmui::ChatInfoView",
            "标题栏(4.2): mmui::ChatTitleBarMasterView",
            "当前会话标题: current_chat_name_label",
            "搜索弹层: mmui::SearchContentPopover（仅搜索时出现）",
            "搜索输入(4.2): mmui::XValidatorTextEdit",
            "搜索列表(4.2): mmui::XTableView aid=search_list",
            "搜索结果(4.2): mmui::SearchMessageCellView",
            "搜索功能项(4.2): aid=search_item_function_*",
            "最近搜索(4.2): mmui::SearchRecentCellView",
            "右键菜单: mmui::XMenu（仅右键时出现）",
        ];
        let mut flags = BTreeMap::new();
        for key in keys {
            flags.insert(key, false);
        }
        Self { flags }
    }

    fn mark(&mut self, key: &'static str) {
        if let Some(v) = self.flags.get_mut(key) {
            *v = true;
        }
    }

    fn observe(
        &mut self,
        control_type: i32,
        class_name: &str,
        automation_id: &str,
        name: &str,
        value_pattern_available: Option<bool>,
    ) {
        match class_name {
            "mmui::MainWindow" => self.mark("根窗口: mmui::MainWindow"),
            "mmui::FramelessMainWindow" => self.mark("独立会话窗: mmui::FramelessMainWindow"),
            "mmui::ChatMasterView" => self.mark("会话区: mmui::ChatMasterView"),
            "mmui::XSearchField" => self.mark("搜索框(旧): mmui::XSearchField"),
            "mmui::ChatSessionList" => self.mark("会话列表: mmui::ChatSessionList"),
            "mmui::XTableView" => self.mark("会话表格: mmui::XTableView"),
            "mmui::ChatSessionCell" => {
                self.mark("会话项(4.2): mmui::ChatSessionCell / session_item_*")
            }
            "mmui::ChatMessagePage" => self.mark("聊天页: mmui::ChatMessagePage"),
            "mmui::XSplitterView" => self.mark("聊天容器: mmui::XSplitterView"),
            "mmui::MessageView" => self.mark("消息列表: mmui::MessageView"),
            "mmui::RecyclerListView" => self.mark("消息列表(4.2): mmui::RecyclerListView"),
            "mmui::ChatInputField" => {
                self.mark("输入框: mmui::ChatInputField");
                if value_pattern_available == Some(true) {
                    self.mark("输入框 ValuePattern: 可读取");
                }
            }
            "mmui::ChatInfoView" => self.mark("会话信息(旧): mmui::ChatInfoView"),
            "mmui::ChatTitleBarMasterView" => {
                self.mark("标题栏(4.2): mmui::ChatTitleBarMasterView")
            }
            "mmui::SearchContentPopover" => {
                self.mark("搜索弹层: mmui::SearchContentPopover（仅搜索时出现）")
            }
            "mmui::XValidatorTextEdit" => self.mark("搜索输入(4.2): mmui::XValidatorTextEdit"),
            "mmui::SearchMessageCellView" => {
                self.mark("搜索结果(4.2): mmui::SearchMessageCellView")
            }
            "mmui::SearchRecentCellView" => {
                self.mark("最近搜索(4.2): mmui::SearchRecentCellView")
            }
            "mmui::XMenu" => self.mark("右键菜单: mmui::XMenu（仅右键时出现）"),
            _ => {}
        }
        if class_name == "mmui::XTableView" && automation_id == "search_list" {
            self.mark("搜索列表(4.2): mmui::XTableView aid=search_list");
        }
        if automation_id.starts_with("search_item_function_") {
            self.mark("搜索功能项(4.2): aid=search_item_function_*");
        }
        if class_name == "mmui::XHBoxView" && name == "搜索" {
            self.mark("搜索入口(4.2): Name=搜索 的 HBoxView");
        }
        if class_name == "mmui::RecyclerListView" && automation_id.contains("chat_message_list") {
            self.mark("消息列表(4.2): mmui::RecyclerListView");
        }
        if class_name == "mmui::ChatSessionCell" || automation_id.starts_with("session_item_") {
            self.mark("会话项(4.2): mmui::ChatSessionCell / session_item_*");
        }
        if automation_id.ends_with("current_chat_name_label") {
            self.mark("当前会话标题: current_chat_name_label");
        }
        if control_type == 50000
            && (name == "发送"
                || name == "发送(S)"
                || name.eq_ignore_ascii_case("Send")
                || name.eq_ignore_ascii_case("Send(S)"))
        {
            self.mark("发送按钮: 发送 / 发送(S) / Send(S)");
        }
    }
}

struct DumpCtx<'a> {
    walker: &'a IUIAutomationTreeWalker,
    coverage: &'a mut Coverage,
    max_depth: usize,
    max_nodes: usize,
    nodes: usize,
    out: String,
    truncated_depth: bool,
    truncated_nodes: bool,
}

impl<'a> DumpCtx<'a> {
    fn dump(&mut self, element: &IUIAutomationElement, depth: usize) {
        if self.nodes >= self.max_nodes {
            self.truncated_nodes = true;
            return;
        }
        self.nodes += 1;

        unsafe {
            let control_type = element
                .CurrentControlType()
                .map(|v| v.0)
                .unwrap_or(0);
            let class_name = element
                .CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let automation_id = element
                .CurrentAutomationId()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let name = element
                .CurrentName()
                .map(|b| b.to_string())
                .unwrap_or_default();
            let has_focus = element
                .CurrentHasKeyboardFocus()
                .map(|b| b.as_bool())
                .unwrap_or(false);
            let rect = element.CurrentBoundingRectangle().ok();

            let mut value_line = String::new();
            let mut value_pattern_available = None;
            if control_type == 50004 || class_name.ends_with("ChatInputField") {
                match element.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                    Ok(pattern) => {
                        value_pattern_available = Some(true);
                        match pattern.CurrentValue() {
                            Ok(v) => {
                                let raw = v.to_string();
                                if !raw.is_empty() {
                                    value_line = format!(" value=\"{}\"", clean(&raw, 160));
                                }
                            }
                            Err(_) => value_line = " value=<read-error>".to_string(),
                        }
                    }
                    Err(_) => {
                        value_pattern_available = Some(false);
                        value_line = " value=<no-pattern>".to_string();
                    }
                }
            }

            self.coverage.observe(
                control_type,
                &class_name,
                &automation_id,
                &name,
                value_pattern_available,
            );

            let rect_text = match rect {
                Some(r) => format!("[{},{},{},{}]", r.left, r.top, r.right, r.bottom),
                None => "<none>".to_string(),
            };
            let pad = "  ".repeat(depth.min(16));
            self.out.push_str(&format!(
                "{pad}[{:04}] {} class=\"{}\" aid=\"{}\" name=\"{}\" rect={} focus={}{} {}\n",
                self.nodes,
                control_type_name(control_type),
                clean(&class_name, 120),
                clean(&automation_id, 180),
                clean(&name, 160),
                rect_text,
                has_focus,
                value_line,
                if rect.is_none() { "rect-missing" } else { "" },
            ));

            if depth >= self.max_depth {
                if self.walker.GetFirstChildElement(element).is_ok() {
                    self.truncated_depth = true;
                    self.out.push_str(&format!("{pad}... (达到最大深度)\n"));
                }
                return;
            }

            let mut child = match self.walker.GetFirstChildElement(element) {
                Ok(c) => Some(c),
                Err(_) => None,
            };
            while let Some(node) = child {
                if self.nodes >= self.max_nodes {
                    self.truncated_nodes = true;
                    self.out.push_str(&format!("{pad}... (达到最大节点数)\n"));
                    break;
                }
                self.dump(&node, depth + 1);
                child = self.walker.GetNextSiblingElement(&node).ok();
            }
        }
    }
}

fn control_type_name(id: i32) -> &'static str {
    match id {
        50000 => "Button",
        50001 => "Calendar",
        50002 => "CheckBox",
        50003 => "ComboBox",
        50004 => "Edit",
        50005 => "Hyperlink",
        50006 => "Image",
        50007 => "ListItem",
        50008 => "List",
        50009 => "Menu",
        50010 => "MenuBar",
        50011 => "MenuItem",
        50012 => "ProgressBar",
        50013 => "RadioButton",
        50014 => "ScrollBar",
        50015 => "Slider",
        50016 => "Spinner",
        50017 => "StatusBar",
        50018 => "Tab",
        50019 => "TabItem",
        50020 => "Text",
        50021 => "ToolBar",
        50022 => "ToolTip",
        50023 => "Tree",
        50024 => "TreeItem",
        50025 => "Custom",
        50026 => "Group",
        50027 => "Thumb",
        50028 => "DataGrid",
        50029 => "DataItem",
        50030 => "Document",
        50031 => "SplitButton",
        50032 => "Window",
        50033 => "Pane",
        50034 => "Header",
        50035 => "HeaderItem",
        50036 => "Table",
        50037 => "TitleBar",
        50038 => "Separator",
        50039 => "SemanticZoom",
        50040 => "AppBar",
        _ => "Unknown",
    }
}

fn clean(input: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let mut count = 0;
    for ch in input.chars() {
        if count >= max_chars {
            out.push_str("...");
            break;
        }
        match ch {
            '\r' => {}
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
        count += 1;
    }
    out
}

fn window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    unsafe {
        GetClassNameW(hwnd, &mut buf);
    }
    wide_to_string(&buf)
}

fn window_title(hwnd: HWND) -> String {
    let mut buf = [0u16; 512];
    unsafe {
        GetWindowTextW(hwnd, &mut buf);
    }
    wide_to_string(&buf)
}

fn process_path(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let mut path = String::new();
        if QueryFullProcessImageNameW(
            h,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok()
        {
            path = wide_to_string(&buf[..len as usize]);
        }
        let _ = CloseHandle(h);
        path
    }
}

unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let list = &mut *(lparam.0 as *mut Vec<HWND>);
    list.push(hwnd);
    TRUE
}

const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
const IMAGE_SCN_MEM_WRITE: u32 = 0x8000_0000;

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
    if !data.get(pe_off..pe_off + 4).map(|s| s == b"PE\0\0").unwrap_or(false) {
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
    for s in sections {
        let start = s.raw_ptr as usize;
        let end = start.saturating_add(s.raw_size as usize);
        if off >= start && off < end {
            return Some(s.rva.wrapping_add((off - start) as u32));
        }
    }
    None
}

fn rva_in_section(sections: &[PeSection], rva: u32, chars_mask: u32) -> bool {
    sections.iter().any(|s| {
        let size = s.vsize.max(s.raw_size);
        rva >= s.rva && rva < s.rva.saturating_add(size) && (s.chars & chars_mask) != 0
    })
}

/// 在可执行段里查找 RIP 相对 LEA 指令，用于定位引用 `qt.accessibility.core` 的代码位置。
fn rip_xrefs(data: &[u8], sections: &[PeSection], target_rva: u32) -> Vec<u32> {
    let mut hits = Vec::new();
    for s in sections {
        if s.chars & IMAGE_SCN_MEM_EXECUTE == 0 {
            continue;
        }
        let start = s.raw_ptr as usize;
        let end = start
            .saturating_add(s.raw_size as usize)
            .min(data.len());
        if end <= start + 8 {
            continue;
        }
        let mut i = start;
        while i + 7 <= end {
            let b0 = data[i];
            // REX + 8D modrm(05) disp32：LEA reg, [rip+disp32]
            if (0x40..=0x4F).contains(&b0)
                && data[i + 1] == 0x8D
                && (data[i + 2] & 0xC7) == 0x05
            {
                if let Some(disp) = read_i32_le(data, i + 3) {
                    let insn_rva = s.rva as i64 + (i - start) as i64;
                    if insn_rva + 7 + disp as i64 == target_rva as i64 {
                        hits.push(insn_rva as u32);
                    }
                }
            }
            // 8D modrm(05) disp32：不带 REX 的 LEA
            if b0 == 0x8D && (data[i + 1] & 0xC7) == 0x05 {
                if let Some(disp) = read_i32_le(data, i + 2) {
                    let insn_rva = s.rva as i64 + (i - start) as i64;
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

/// 扫描 Weixin.dll，返回 QAccessible active byte 的候选 RVA。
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
        // 48 85 C9 0F 84 ?? ?? ?? ?? 80 3D ?? ?? ?? ?? 00 0F 84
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
                                                .min(u32::MAX as u64) as u32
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
    if let Ok(class_name) = element.CurrentClassName() {
        let class_name = class_name.to_string();
        if class_name == "mmui::MainView"
            || class_name == "mmui::ChatMasterView"
            || class_name == "mmui::XSplitterView"
        {
            return true;
        }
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

fn activate_window(hwnd: HWND) -> bool {
    unsafe {
        if windows::Win32::UI::WindowsAndMessaging::IsIconic(hwnd).as_bool() {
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

fn restore_foreground(orig: HWND, current: HWND) {
    unsafe {
        if orig.0.is_null() || orig == current {
            return;
        }
        let _ = SetForegroundWindow(orig);
        thread::sleep(Duration::from_millis(30));
    }
}

unsafe fn click_screen(x: i32, y: i32) {
    let _ = SetCursorPos(x, y);
    thread::sleep(Duration::from_millis(30));
    mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
    thread::sleep(Duration::from_millis(40));
    mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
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

unsafe fn send_esc() {
    send_key_evt(VIRTUAL_KEY(0x1B), false);
    thread::sleep(Duration::from_millis(15));
    send_key_evt(VIRTUAL_KEY(0x1B), true);
}

unsafe fn find_search_entry(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
) -> Option<IUIAutomationElement> {
    if depth > 24 {
        return None;
    }
    let class_name = element
        .CurrentClassName()
        .map(|b| b.to_string())
        .unwrap_or_default();
    let name = element
        .CurrentName()
        .map(|b| b.to_string())
        .unwrap_or_default();
    if class_name == "mmui::XSearchField"
        || (class_name == "mmui::XHBoxView" && name == "搜索")
    {
        return Some(element.clone());
    }
    let mut child = walker.GetFirstChildElement(element).ok();
    while let Some(node) = child {
        if let Some(found) = find_search_entry(walker, &node, depth + 1) {
            return Some(found);
        }
        child = walker.GetNextSiblingElement(&node).ok();
    }
    None
}

unsafe fn element_summary(element: &IUIAutomationElement) -> String {
    let control_type = element.CurrentControlType().map(|v| v.0).unwrap_or(0);
    let class_name = element
        .CurrentClassName()
        .map(|b| b.to_string())
        .unwrap_or_default();
    let automation_id = element
        .CurrentAutomationId()
        .map(|b| b.to_string())
        .unwrap_or_default();
    let name = element
        .CurrentName()
        .map(|b| b.to_string())
        .unwrap_or_default();
    let rect_text = match element.CurrentBoundingRectangle().ok() {
        Some(r) => format!("[{},{},{},{}]", r.left, r.top, r.right, r.bottom),
        None => "<none>".to_string(),
    };
    format!(
        "{} class=\"{}\" aid=\"{}\" name=\"{}\" rect={}",
        control_type_name(control_type),
        clean(&class_name, 120),
        clean(&automation_id, 180),
        clean(&name, 160),
        rect_text
    )
}

unsafe fn is_search_focus(element: &IUIAutomationElement) -> bool {
    let control_type = element.CurrentControlType().map(|v| v.0).unwrap_or(0);
    let class_name = element
        .CurrentClassName()
        .map(|b| b.to_string())
        .unwrap_or_default();
    let automation_id = element
        .CurrentAutomationId()
        .map(|b| b.to_string())
        .unwrap_or_default();
    let name = element
        .CurrentName()
        .map(|b| b.to_string())
        .unwrap_or_default();
    if class_name == "mmui::ChatInputField" {
        return false;
    }
    let lower = format!("{} {} {}", class_name, automation_id, name).to_lowercase();
    control_type == 50004
        || lower.contains("search")
        || lower.contains("validator")
        || name.contains("搜索")
        || automation_id.contains("search")
}

fn collect_search_related(
    walker: &IUIAutomationTreeWalker,
    element: &IUIAutomationElement,
    depth: usize,
    nodes: &mut usize,
    hits: &mut Vec<String>,
) {
    if *nodes >= 4000 || depth > 30 {
        return;
    }
    *nodes += 1;
    unsafe {
        let control_type = element.CurrentControlType().map(|v| v.0).unwrap_or(0);
        let class_name = element
            .CurrentClassName()
            .map(|b| b.to_string())
            .unwrap_or_default();
        let automation_id = element
            .CurrentAutomationId()
            .map(|b| b.to_string())
            .unwrap_or_default();
        let name = element
            .CurrentName()
            .map(|b| b.to_string())
            .unwrap_or_default();
        let lower = format!("{} {} {}", class_name, automation_id, name).to_lowercase();
        let interesting = control_type == 50004
            || lower.contains("search")
            || lower.contains("popover")
            || lower.contains("validator")
            || lower.contains("result")
            || lower.contains("search_item")
            || name.contains("搜索");
        if interesting {
            hits.push(format!("{}{}", "  ".repeat(depth.min(20)), element_summary(element)));
        }
        let mut child = walker.GetFirstChildElement(element).ok();
        while let Some(node) = child {
            collect_search_related(walker, &node, depth + 1, nodes, hits);
            child = walker.GetNextSiblingElement(&node).ok();
        }
    }
}

fn dump_pid_snapshot(
    automation: &IUIAutomation,
    walker: &IUIAutomationTreeWalker,
    pid: u32,
    opts: &Options,
    coverage: &mut Coverage,
    out: &mut String,
) {
    let mut hwnds: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut hwnds as *mut Vec<HWND> as isize),
        );
    }
    struct SnapWin {
        hwnd: HWND,
        class: String,
        title: String,
        rect: RECT,
        visible: bool,
        area: i64,
    }
    let mut wins: Vec<SnapWin> = Vec::new();
    for hwnd in hwnds {
        let mut wpid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        }
        if wpid != pid {
            continue;
        }
        let class = window_class(hwnd);
        if class.to_ascii_lowercase().contains("shadow") {
            continue;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            continue;
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w < 20 || h < 20 {
            continue;
        }
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        let root = match unsafe { automation.ElementFromHandle(hwnd) } {
            Ok(r) => r,
            Err(_) => continue,
        };
        let root_class = unsafe {
            root.CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default()
        };
        if !visible && !root_class.starts_with("mmui::") {
            continue;
        }
        let title = window_title(hwnd);
        wins.push(SnapWin {
            hwnd,
            class,
            title,
            rect,
            visible,
            area: w as i64 * h as i64,
        });
    }
    wins.sort_by(|a, b| b.area.cmp(&a.area));

    for win in wins {
        let root = match unsafe { automation.ElementFromHandle(win.hwnd) } {
            Ok(r) => r,
            Err(err) => {
                out.push_str(&format!(
                    "--- [快照窗口] HWND=0x{:X} winclass=\"{}\" title=\"{}\" UIA 获取失败: {:?}\n\n",
                    win.hwnd.0 as usize, win.class, win.title, err
                ));
                continue;
            }
        };
        let root_class = unsafe {
            root.CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default()
        };
        let root_name = unsafe {
            root.CurrentName()
                .map(|b| b.to_string())
                .unwrap_or_default()
        };
        out.push_str(&format!(
            "--- [快照窗口] HWND=0x{:X} winclass=\"{}\" title=\"{}\" visible={} rect=[{},{},{},{}]\n",
            win.hwnd.0 as usize,
            win.class,
            win.title,
            win.visible,
            win.rect.left,
            win.rect.top,
            win.rect.right,
            win.rect.bottom
        ));
        out.push_str(&format!(
            "    UIA root class=\"{}\" name=\"{}\"\n",
            clean(&root_class, 120),
            clean(&root_name, 120)
        ));
        if opts.all || root_class.starts_with("mmui::") {
            let mut ctx = DumpCtx {
                walker,
                coverage,
                max_depth: opts.max_depth,
                max_nodes: opts.max_nodes,
                nodes: 0,
                out: String::new(),
                truncated_depth: false,
                truncated_nodes: false,
            };
            ctx.dump(&root, 0);
            out.push_str(&ctx.out);
            out.push_str(&format!(
                "    (本窗口节点数: {}{}{})\n\n",
                ctx.nodes,
                if ctx.truncated_depth { "，深度已截断" } else { "" },
                if ctx.truncated_nodes { "，节点数已截断" } else { "" }
            ));
        } else {
            out.push_str("    (非 mmui 根控件)\n\n");
        }
    }
}

fn collect_interesting_for_pid(
    automation: &IUIAutomation,
    walker: &IUIAutomationTreeWalker,
    pid: u32,
    out: &mut String,
) {
    let mut hwnds: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut hwnds as *mut Vec<HWND> as isize),
        );
    }
    let mut nodes = 0usize;
    let mut any = false;
    for hwnd in hwnds {
        let mut wpid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut wpid));
        }
        if wpid != pid {
            continue;
        }
        let class = window_class(hwnd);
        if class.to_ascii_lowercase().contains("shadow") {
            continue;
        }
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        let root = match unsafe { automation.ElementFromHandle(hwnd) } {
            Ok(r) => r,
            Err(_) => continue,
        };
        let root_class = unsafe {
            root.CurrentClassName()
                .map(|b| b.to_string())
                .unwrap_or_default()
        };
        if !root_class.starts_with("mmui::") && !visible {
            continue;
        }
        let mut hits = Vec::new();
        collect_search_related(walker, &root, 0, &mut nodes, &mut hits);
        if !hits.is_empty() {
            any = true;
            out.push_str(&format!(
                "  窗口 HWND=0x{:X} class=\"{}\" 相关控件:\n{}\n",
                hwnd.0 as usize,
                class,
                hits.join("\n")
            ));
        }
    }
    if !any {
        out.push_str("  （未匹配到搜索/弹层/Edit 相关控件）\n");
    }
}

fn run_search_probe(
    opts: &Options,
    main_hwnd: HWND,
    pid: u32,
    automation: &IUIAutomation,
    walker: &IUIAutomationTreeWalker,
    coverage: &mut Coverage,
    out: &mut String,
) {
    out.push_str("\n=== 搜索弹层探测 ===\n");
    let root = match unsafe { automation.ElementFromHandle(main_hwnd) } {
        Ok(r) => r,
        Err(err) => {
            out.push_str(&format!("[SEARCH] 获取主窗口 UIA 根节点失败: {:?}\n", err));
            return;
        }
    };
    let root_class = unsafe {
        root.CurrentClassName()
            .map(|b| b.to_string())
            .unwrap_or_default()
    };
    out.push_str(&format!(
        "[SEARCH] 主窗口 HWND=0x{:X} UIA root=\"{}\"\n",
        main_hwnd.0 as usize, root_class
    ));
    if !root_class.starts_with("mmui::") {
        out.push_str(
            "[SEARCH] UIA 树未激活（冷态），无法探测搜索弹层；请先加 --wake 或开启系统读屏标志后重启微信\n",
        );
        return;
    }
    let entry = match unsafe { find_search_entry(walker, &root, 0) } {
        Some(el) => el,
        None => {
            out.push_str("[SEARCH] 未找到搜索入口（mmui::XSearchField 或 Name=搜索 的 HBoxView）\n");
            return;
        }
    };
    let rect = match unsafe { entry.CurrentBoundingRectangle() } {
        Ok(r) => r,
        Err(err) => {
            out.push_str(&format!("[SEARCH] 搜索入口无有效矩形: {:?}\n", err));
            return;
        }
    };
    let (cx, cy) = ((rect.left + rect.right) / 2, (rect.top + rect.bottom) / 2);
    out.push_str(&format!(
        "[SEARCH] 搜索入口: {}\n",
        unsafe { element_summary(&entry) }
    ));
    out.push_str(&format!(
        "[SEARCH] 点击点: ({},{})\n",
        cx, cy
    ));

    let prev_fg = unsafe { GetForegroundWindow() };
    let activated = activate_window(main_hwnd);
    out.push_str(&format!("[SEARCH] 激活微信窗口: {}\n", activated));
    if !activated {
        out.push_str("[SEARCH] 未能把微信切到前台，终止点击（避免误点其他窗口）\n");
        return;
    }
    unsafe {
        click_screen(cx, cy);
    }
    thread::sleep(Duration::from_millis(600));

    out.push_str("\n--- 快照 1: 点击搜索入口后 ---\n");
    dump_pid_snapshot(automation, walker, pid, opts, coverage, out);
    let focused_after_click = unsafe { automation.GetFocusedElement().ok() };
    if let Some(el) = &focused_after_click {
        out.push_str(&format!(
            "[SEARCH] 点击后焦点元素: {}\n",
            unsafe { element_summary(el) }
        ));
    } else {
        out.push_str("[SEARCH] 点击后未能读取焦点元素\n");
    }

    if let Some(keyword) = opts.keyword.as_deref().filter(|s| !s.is_empty()) {
        let focus_ok = focused_after_click
            .as_ref()
            .map(|el| unsafe { is_search_focus(el) })
            .unwrap_or(false);
        out.push_str(&format!(
            "[SEARCH] 焦点是否在搜索输入区域: {}\n",
            focus_ok
        ));
        if focus_ok {
            let focused_el = focused_after_click.as_ref().unwrap();
            let mut entered = false;
            let mut method = "UIA ValuePattern.SetValue";
            let mut old_clip = String::new();

            match unsafe {
                focused_el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            } {
                Ok(pattern) => {
                    let value = BSTR::from(keyword);
                    match unsafe { pattern.SetValue(&value) } {
                        Ok(()) => {
                            entered = true;
                            out.push_str(&format!(
                                "[SEARCH] UIA ValuePattern.SetValue 写入成功: 「{}」\n",
                                keyword
                            ));
                        }
                        Err(err) => out.push_str(&format!(
                            "[SEARCH] UIA ValuePattern.SetValue 失败: {:?}\n",
                            err
                        )),
                    }
                }
                Err(_) => out.push_str("[SEARCH] 焦点控件不支持 ValuePattern\n"),
            }

            if !entered {
                method = "SendInput Ctrl+V";
                old_clip = clipboard_get_text();
                let clip_ok = clipboard_set_text(keyword);
                out.push_str(&format!(
                    "[SEARCH] 写入剪贴板: {}，准备 SendInput Ctrl+V\n",
                    clip_ok
                ));
                if clip_ok {
                    unsafe {
                        send_ctrl_v();
                    }
                    entered = true;
                }
            }

            if entered {
                thread::sleep(Duration::from_millis(900));
                out.push_str(&format!(
                    "\n--- 快照 2: 通过 {} 写入关键词「{}」后 ---\n",
                    method, keyword
                ));
                dump_pid_snapshot(automation, walker, pid, opts, coverage, out);
                if let Ok(el) = unsafe { automation.GetFocusedElement() } {
                    out.push_str(&format!(
                        "[SEARCH] 写入关键词后焦点元素: {}\n",
                        unsafe { element_summary(&el) }
                    ));
                }
                out.push_str("\n--- 搜索相关控件汇总 ---\n");
                collect_interesting_for_pid(automation, walker, pid, out);
            }
            unsafe {
                send_esc();
            }
            thread::sleep(Duration::from_millis(200));
            if !old_clip.is_empty() {
                let _ = clipboard_set_text(&old_clip);
            }
        } else {
            out.push_str("[SEARCH] 焦点不在搜索输入框，跳过粘贴关键词（避免误输入到聊天框）\n");
            unsafe {
                send_esc();
            }
        }
    } else {
        unsafe {
            send_esc();
        }
    }
    thread::sleep(Duration::from_millis(150));
    restore_foreground(prev_fg, main_hwnd);
}

fn run_gate(
    opts: &Options,
    main_hwnd: HWND,
    pid: u32,
    automation: &IUIAutomation,
    log: &mut String,
) -> bool {
    if opts.wake && !opts.off && unsafe { tree_materialized(automation, main_hwnd) } {
        log.push_str("[WAKE] 检测到 UIA 控件树已处于热态，跳过扫描与写入\n");
        return true;
    }
    log.push_str("[WAKE] 检测 Weixin.dll 模块...\n");
    let Some((base, dll_path)) = (unsafe { find_weixin_module(pid) }) else {
        log.push_str(&format!("[WAKE] 未在 PID {} 中找到 Weixin.dll，跳过\n", pid));
        return false;
    };
    log.push_str(&format!(
        "[WAKE] Weixin.dll base=0x{:X} path=\"{}\"\n",
        base, dll_path
    ));

    let rvas = if let Some(rva) = opts.rva {
        vec![rva]
    } else if opts.off {
        // --off 时也先扫描，找到后逐个还原
        scan_gate_rvas(&dll_path)
    } else {
        log.push_str("[WAKE] 扫描 Qt accessibility gate 特征（Weixin.dll 约 200MB，请稍候）...\n");
        scan_gate_rvas(&dll_path)
    };
    if rvas.is_empty() {
        log.push_str(
            "[WAKE] 未找到 gate 特征；可尝试开启 Windows“屏幕阅读器/讲述人”后重启微信，或手工指定 --rva\n",
        );
        return false;
    }
    log.push_str(&format!(
        "[WAKE] 候选 RVA: {}\n",
        rvas.iter()
            .map(|r| format!("0x{:X}", r))
            .collect::<Vec<_>>()
            .join(", ")
    ));

    let access = PROCESS_ACCESS_RIGHTS(
        PROCESS_VM_READ.0
            | PROCESS_VM_WRITE.0
            | PROCESS_VM_OPERATION.0
            | PROCESS_QUERY_INFORMATION.0,
    );
    let Ok(handle) = (unsafe { OpenProcess(access, false, pid) }) else {
        log.push_str(
            "[WAKE] OpenProcess 失败：请确保探测程序与微信处于同一权限级别（不要用管理员启动）\n",
        );
        return false;
    };

    let mut success = false;
    unsafe {
        if opts.off {
            for rva in &rvas {
                let address = base + *rva as usize;
                if let Some(cur) = read_process_u8(handle, address) {
                    if cur == 1 && write_process_u8(handle, address, 0) {
                        log.push_str(&format!("[OFF] Weixin.dll+0x{:X}: 1 -> 0\n", rva));
                    }
                }
            }
            log.push_str("[OFF] 已尝试关闭控件树\n");
        } else {
            for rva in &rvas {
                let address = base + *rva as usize;
                let Some(original) = read_process_u8(handle, address) else {
                    log.push_str(&format!("[WAKE] Weixin.dll+0x{:X} 读取失败，跳过\n", rva));
                    continue;
                };
                if original != 1 {
                    if !write_process_u8(handle, address, 1) {
                        log.push_str(&format!(
                            "[WAKE] Weixin.dll+0x{:X} 写入失败（内存保护？），跳过\n",
                            rva
                        ));
                        continue;
                    }
                    log.push_str(&format!(
                        "[WAKE] Weixin.dll+0x{:X}: {} -> 1\n",
                        rva, original
                    ));
                } else {
                    log.push_str(&format!("[WAKE] Weixin.dll+0x{:X} 已经是 1\n", rva));
                }

                let deadline = Instant::now() + Duration::from_secs(3);
                let mut hot = false;
                while Instant::now() < deadline {
                    if tree_materialized(automation, main_hwnd) {
                        hot = true;
                        break;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
                if hot {
                    log.push_str(&format!(
                        "[WAKE] 成功：UIA 控件树已物化（RVA 0x{:X}）\n",
                        rva
                    ));
                    success = true;
                    break;
                }
                if original != 1 {
                    let _ = write_process_u8(handle, address, original);
                    log.push_str(&format!(
                        "[WAKE] RVA 0x{:X} 写入后树未变化，已还原原值 {}\n",
                        rva, original
                    ));
                } else {
                    log.push_str(&format!(
                        "[WAKE] RVA 0x{:X} 已是 1 但树未物化，继续下一个候选\n",
                        rva
                    ));
                }
            }
        }
    }
    let _ = unsafe { CloseHandle(handle) };
    success
}

fn parse_args() -> Options {
    let mut opts = Options {
        max_depth: 28,
        max_nodes: 4000,
        out: None,
        all: false,
        wake: false,
        off: false,
        rva: None,
        search_probe: false,
        keyword: None,
    };
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--max-depth" => {
                if let Some(v) = args.next().and_then(|s| s.parse().ok()) {
                    opts.max_depth = v;
                }
            }
            "--max-nodes" => {
                if let Some(v) = args.next().and_then(|s| s.parse().ok()) {
                    opts.max_nodes = v;
                }
            }
            "--out" => {
                opts.out = args.next();
            }
            "--all" => opts.all = true,
            "--wake" => opts.wake = true,
            "--off" => opts.off = true,
            "--search-probe" => opts.search_probe = true,
            "--keyword" => {
                opts.keyword = args.next();
            }
            "--rva" => {
                if let Some(v) = args.next() {
                    let parsed = if let Some(hex) = v.strip_prefix("0x").or_else(|| v.strip_prefix("0X")) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        v.parse::<u32>().ok()
                    };
                    if parsed.is_none() {
                        eprintln!("无法解析 --rva 参数: {}", v);
                    }
                    opts.rva = parsed;
                }
            }
            "--help" | "-h" => {
                println!(
                    "uia_probe [--max-depth N] [--max-nodes N] [--out FILE] [--all]\n\
                     \x20         [--wake] [--off] [--rva 0xXXXX]\n\
                     \x20         [--search-probe] [--keyword \"关键词\"]\n\
                     --wake: 扫描 Weixin.dll 的 Qt accessibility gate 并写入 1 字节热激活 UIA 树\n\
                     --off : 把 gate 字节写回 0 关闭控件树\n\
                     --rva : 跳过扫描，直接指定 Weixin.dll 内的 RVA（十六进制或十进制）\n\
                     --search-probe: 点击搜索入口并按需粘贴关键词，输出搜索弹层控件树\n\
                     --keyword     : 配合 --search-probe，粘贴到搜索框的关键词（默认不输入）"
                );
                std::process::exit(0);
            }
            other => {
                eprintln!("忽略未知参数: {}", other);
            }
        }
    }
    opts
}

fn main() {
    let opts = parse_args();

    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }

    let automation: IUIAutomation =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }
            .expect("创建 IUIAutomation 失败");
    let walker = unsafe { automation.RawViewWalker() }.expect("获取 RawViewWalker 失败");

    let mut all_hwnds: Vec<HWND> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(enum_proc),
            LPARAM(&mut all_hwnds as *mut Vec<HWND> as isize),
        );
    }

    struct Candidate {
        hwnd: HWND,
        pid: u32,
        path: String,
        class: String,
        title: String,
        rect: RECT,
        visible: bool,
    }

    let mut candidates: Vec<Candidate> = Vec::new();
    let mut skipped = 0usize;
    for hwnd in all_hwnds {
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid == 0 {
            continue;
        }
        let path = process_path(pid);
        let exe = Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if exe != "weixin.exe" && exe != "wechat.exe" {
            continue;
        }
        let class = window_class(hwnd);
        let lower_class = class.to_ascii_lowercase();
        if lower_class.contains("shadow") {
            skipped += 1;
            continue;
        }
        let mut rect = RECT::default();
        if unsafe { GetWindowRect(hwnd, &mut rect) }.is_err() {
            skipped += 1;
            continue;
        }
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
        if w < 40 || h < 20 || (!visible && w < 100 && h < 100) {
            skipped += 1;
            continue;
        }
        let title = window_title(hwnd);
        candidates.push(Candidate {
            hwnd,
            pid,
            path,
            class,
            title,
            rect,
            visible,
        });
    }

    candidates.sort_by(|a, b| {
        let area_a = (a.rect.right - a.rect.left) as i64 * (a.rect.bottom - a.rect.top) as i64;
        let area_b = (b.rect.right - b.rect.left) as i64 * (b.rect.bottom - b.rect.top) as i64;
        area_b.cmp(&area_a)
    });

    let main_cand = candidates
        .iter()
        .find(|c| {
            c.visible
                && c.class.contains("QWindowIcon")
                && (c.title == "微信"
                    || c.title.eq_ignore_ascii_case("WeChat")
                    || c.title.eq_ignore_ascii_case("Weixin"))
        })
        .or_else(|| {
            candidates.iter().find(|c| {
                c.class.contains("QWindowIcon")
                    && (c.title == "微信"
                        || c.title.eq_ignore_ascii_case("WeChat")
                        || c.title.eq_ignore_ascii_case("Weixin"))
            })
        })
        .or_else(|| {
            candidates
                .iter()
                .find(|c| c.visible && c.class.contains("QWindowIcon"))
        });

    let mut wake_log = String::new();
    if opts.wake || opts.off {
        match main_cand {
            Some(c) => {
                run_gate(&opts, c.hwnd, c.pid, &automation, &mut wake_log);
            }
            None => wake_log.push_str("[WAKE] 未找到可见的微信主窗口，跳过 gate 操作\n"),
        }
    }

    if opts.search_probe {
        let mut search_out = String::new();
        search_out.push_str("=== 微信 UIA 搜索弹层探测 ===\n");
        search_out.push_str(&format!(
            "参数: max_depth={} max_nodes={} keyword={:?} wake={} off={}\n",
            opts.max_depth,
            opts.max_nodes,
            opts.keyword,
            opts.wake,
            opts.off
        ));
        search_out.push_str(&wake_log);
        let mut coverage = Coverage::new();
        match main_cand {
            Some(c) => {
                run_search_probe(
                    &opts,
                    c.hwnd,
                    c.pid,
                    &automation,
                    &walker,
                    &mut coverage,
                    &mut search_out,
                );
                search_out.push_str("\n=== 关键控件匹配检查 ===\n");
                for (key, found) in &coverage.flags {
                    let dynamic = key.contains("仅搜索时") || key.contains("仅右键时");
                    let tag = if *found {
                        "[OK]  "
                    } else if dynamic {
                        "[INFO]"
                    } else {
                        "[MISS]"
                    };
                    search_out.push_str(&format!("{} {}\n", tag, key));
                }
            }
            None => search_out.push_str("[SEARCH] 未找到可见的微信主窗口\n"),
        }
        if let Some(path) = &opts.out {
            if let Err(err) = fs::write(path, &search_out) {
                eprintln!("写入 {} 失败: {}", path, err);
            } else {
                println!("报告已写入: {}", path);
            }
        }
        print!("{}", search_out);
        return;
    }

    let mut out = String::new();
    out.push_str("=== 微信 UIA 控件树探测 ===\n");
    out.push_str(&format!(
        "参数: max_depth={} max_nodes={} all={} wake={} off={}\n",
        opts.max_depth, opts.max_nodes, opts.all, opts.wake, opts.off
    ));
    out.push_str(&wake_log);
    out.push_str(&format!(
        "候选顶层窗口: {} 个，跳过(阴影/空尺寸/隐藏小窗): {} 个\n\n",
        candidates.len(),
        skipped
    ));

    let mut coverage = Coverage::new();
    let mut windows_dumped = 0usize;
    let mut windows_seen = 0usize;

    for cand in candidates.iter() {
        let mut child_hwnds: Vec<HWND> = Vec::new();
        unsafe {
            let _ = EnumChildWindows(
                cand.hwnd,
                Some(enum_proc),
                LPARAM(&mut child_hwnds as *mut Vec<HWND> as isize),
            );
        }

        let mut child_entries: Vec<(HWND, String, String, RECT, bool)> = Vec::new();
        for ch in child_hwnds {
            if ch.0 == cand.hwnd.0 {
                continue;
            }
            let cclass = window_class(ch);
            if cclass.to_ascii_lowercase().contains("shadow") {
                continue;
            }
            let mut crect = RECT::default();
            if unsafe { GetWindowRect(ch, &mut crect) }.is_err() {
                continue;
            }
            let cw = crect.right - crect.left;
            let chh = crect.bottom - crect.top;
            if cw < 20 || chh < 20 {
                continue;
            }
            let ctitle = window_title(ch);
            let cvis = unsafe { IsWindowVisible(ch).as_bool() };
            child_entries.push((ch, cclass, ctitle, crect, cvis));
        }
        child_entries.sort_by(|a, b| {
            let area_a = (a.3.right - a.3.left) as i64 * (a.3.bottom - a.3.top) as i64;
            let area_b = (b.3.right - b.3.left) as i64 * (b.3.bottom - b.3.top) as i64;
            area_b.cmp(&area_a)
        });

        let mut entries: Vec<(bool, HWND, String, String, RECT, bool)> = Vec::new();
        entries.push((
            false,
            cand.hwnd,
            cand.class.clone(),
            cand.title.clone(),
            cand.rect,
            cand.visible,
        ));
        for (ch, cclass, ctitle, crect, cvis) in child_entries {
            entries.push((true, ch, cclass, ctitle, crect, cvis));
        }

        for (is_child, hwnd, class, title, rect, visible) in entries {
            windows_seen += 1;
            let root = match unsafe { automation.ElementFromHandle(hwnd) } {
                Ok(el) => el,
                Err(err) => {
                    out.push_str(&format!(
                        "--- 窗口 #{} {} HWND=0x{:X} PID={} winclass=\"{}\" title=\"{}\" UIA 获取失败: {:?}\n\n",
                        windows_seen,
                        if is_child { "[CHILD]" } else { "[TOP]" },
                        hwnd.0 as usize,
                        cand.pid,
                        class,
                        title,
                        err
                    ));
                    continue;
                }
            };
            let root_class = unsafe {
                root.CurrentClassName()
                    .map(|b| b.to_string())
                    .unwrap_or_default()
            };
            let root_name = unsafe {
                root.CurrentName()
                    .map(|b| b.to_string())
                    .unwrap_or_default()
            };
            out.push_str(&format!(
                "--- 窗口 #{} {} HWND=0x{:X} PID={} exe=\"{}\" winclass=\"{}\" title=\"{}\" visible={} rect=[{},{},{},{}]\n",
                windows_seen,
                if is_child { "[CHILD]" } else { "[TOP]" },
                hwnd.0 as usize,
                cand.pid,
                cand.path,
                class,
                title,
                visible,
                rect.left,
                rect.top,
                rect.right,
                rect.bottom,
            ));
            out.push_str(&format!(
                "    UIA root class=\"{}\" name=\"{}\"\n",
                clean(&root_class, 120),
                clean(&root_name, 120)
            ));

            let should_dump = opts.all || root_class.starts_with("mmui::");
            if should_dump {
                let mut ctx = DumpCtx {
                    walker: &walker,
                    coverage: &mut coverage,
                    max_depth: opts.max_depth,
                    max_nodes: opts.max_nodes,
                    nodes: 0,
                    out: String::new(),
                    truncated_depth: false,
                    truncated_nodes: false,
                };
                ctx.dump(&root, 0);
                out.push_str(&ctx.out);
                out.push_str(&format!(
                    "    (本窗口节点数: {}{}{})\n\n",
                    ctx.nodes,
                    if ctx.truncated_depth { "，深度已截断" } else { "" },
                    if ctx.truncated_nodes { "，节点数已截断" } else { "" }
                ));
                windows_dumped += 1;
            } else {
                out.push_str("    (非 mmui:: 根控件，已跳过遍历；加 --all 可强制输出)\n\n");
            }
        }
    }

    out.push_str("\n=== 关键控件匹配检查（对照 wxauto4 / 微信4.x 发送链路）===\n");
    for (key, found) in &coverage.flags {
        let dynamic = key.contains("仅搜索时") || key.contains("仅右键时");
        let tag = if *found {
            "[OK]  "
        } else if dynamic {
            "[INFO]"
        } else {
            "[MISS]"
        };
        out.push_str(&format!("{} {}\n", tag, key));
    }
    let mmui_found = coverage
        .flags
        .get("根窗口: mmui::MainWindow")
        .copied()
        .unwrap_or(false);
    if !mmui_found {
        out.push_str(
            "\n[诊断] 当前未发现 mmui:: 控件树，微信处于 UIA“冷态”（默认按需暴露）。\n\
             \x20       - 可加 --wake 热激活 Qt accessibility gate（写 Weixin.dll 内 1 字节，不注入 DLL）；\n\
             \x20       - 或开启 Windows“屏幕阅读器/讲述人”后重启微信再探测；\n\
             \x20       - 加 --all 可查看当前仅有的外层窗口树。\n",
        );
    }
    out.push_str(&format!(
        "\n共遍历窗口 {} 个；若关键控件为 MISS，请先确认已通过 --wake 或系统读屏标志物化 mmui:: 控件树。\n",
        windows_dumped
    ));

    if let Some(path) = &opts.out {
        if let Err(err) = fs::write(path, &out) {
            eprintln!("写入 {} 失败: {}", path, err);
        } else {
            println!("报告已写入: {}", path);
        }
    }
    print!("{}", out);
}
