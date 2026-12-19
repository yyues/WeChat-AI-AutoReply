"""Web backend service for the React control center (reuses existing Python engines)."""

import ctypes
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from ctypes import wintypes

import psutil
import requests

try:
    import knowledge_base as kb_engine
except Exception:
    kb_engine = None

try:
    import media_vision as mv_engine
except Exception:
    mv_engine = None

try:
    import skills_engine
except Exception:
    skills_engine = None

try:
    import chat_prompt_builder
except Exception:
    chat_prompt_builder = None

try:
    import wechat_db_engine as db_engine
except Exception:
    db_engine = None

try:
    import proactive_engine
except Exception:
    proactive_engine = None

if hasattr(sys.stdout, "reconfigure") and sys.stdout is not None:
    try:
        sys.stdout.reconfigure(encoding="utf-8")
    except Exception:
        pass

if getattr(sys, "frozen", False):
    WORKSPACE_DIR = os.path.dirname(sys.executable)
    RESOURCE_DIR = getattr(sys, "_MEIPASS", WORKSPACE_DIR)
else:
    WORKSPACE_DIR = os.path.dirname(os.path.abspath(__file__))
    RESOURCE_DIR = WORKSPACE_DIR

CONFIG_FILE = os.path.join(WORKSPACE_DIR, "wechat_config_dev.json")
LOG_FILE = os.path.join(WORKSPACE_DIR, "wechat_bot_dev.log")
PID_FILE = os.path.join(WORKSPACE_DIR, "wechat_bot_dev.pid")
BOT_SCRIPT = os.path.join(WORKSPACE_DIR, "wechat_ai_bot_dev.py")
GUI_SCRIPT = os.path.join(WORKSPACE_DIR, "web_server.py")

MAX_LOG_READ_BYTES = 65536
ANALYZE_CHECKPOINT_FILE = os.path.join(WORKSPACE_DIR, ".chat_analyze_checkpoint.json")
BATCH_REPORT_FILE = os.path.join(WORKSPACE_DIR, ".chat_batch_analyze_report.json")
BATCH_STALL_THRESHOLD_SECONDS = 60.0


def _classify_analyze_stage(message: str) -> str:
    m = str(message or "")
    if not m:
        return "准备中"
    if "读取" in m:
        return "读取聊天记录"
    if "恢复上次解析进度" in m or "恢复断点" in m:
        return "恢复断点"
    if "分段解析" in m:
        return "分段解析"
    if "重试" in m or "超时" in m or "HTTP" in m:
        return "API 重试"
    return "AI 分析"


def _load_batch_report() -> dict:
    try:
        with open(BATCH_REPORT_FILE, "r", encoding="utf-8") as f:
            data = json.load(f)
        return data if isinstance(data, dict) else {}
    except Exception:
        return {}


def _save_batch_report(data: dict) -> None:
    try:
        tmp = BATCH_REPORT_FILE + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(data, f, ensure_ascii=False, indent=1)
        os.replace(tmp, BATCH_REPORT_FILE)
    except Exception:
        pass


def _analyze_hash(text: str) -> str:
    return hashlib.sha1(text.encode("utf-8", errors="ignore")).hexdigest()


def _load_analyze_checkpoint() -> dict:
    try:
        with open(ANALYZE_CHECKPOINT_FILE, "r", encoding="utf-8") as f:
            data = json.load(f)
        return data if isinstance(data, dict) else {}
    except Exception:
        return {}


def _save_analyze_checkpoint(data: dict) -> None:
    try:
        tmp = ANALYZE_CHECKPOINT_FILE + ".tmp"
        with open(tmp, "w", encoding="utf-8") as f:
            json.dump(data, f, ensure_ascii=False, indent=1)
        os.replace(tmp, ANALYZE_CHECKPOINT_FILE)
    except Exception:
        pass


def _clear_analyze_checkpoint() -> None:
    try:
        if os.path.exists(ANALYZE_CHECKPOINT_FILE):
            os.remove(ANALYZE_CHECKPOINT_FILE)
    except Exception:
        pass

user32 = ctypes.WinDLL("user32", use_last_error=True)
_shell32 = ctypes.WinDLL("shell32", use_last_error=True)
WNDENUMPROC = ctypes.WINFUNCTYPE(wintypes.BOOL, wintypes.HWND, ctypes.c_ssize_t)

user32.OpenDesktopW.argtypes = [wintypes.LPCWSTR, wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
user32.OpenDesktopW.restype = wintypes.HANDLE
user32.SetThreadDesktop.argtypes = [wintypes.HANDLE]
user32.SetThreadDesktop.restype = wintypes.BOOL
user32.CloseDesktop.argtypes = [wintypes.HANDLE]
user32.CloseDesktop.restype = wintypes.BOOL
user32.EnumWindows.argtypes = [WNDENUMPROC, ctypes.c_ssize_t]
user32.EnumWindows.restype = wintypes.BOOL
user32.GetClassNameW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetClassNameW.restype = ctypes.c_int
user32.GetWindowTextW.argtypes = [wintypes.HWND, wintypes.LPWSTR, ctypes.c_int]
user32.GetWindowTextW.restype = ctypes.c_int
user32.GetWindowRect.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.RECT)]
user32.GetWindowRect.restype = wintypes.BOOL
user32.GetWindowPlacement.argtypes = [wintypes.HWND, ctypes.c_void_p]
user32.GetWindowPlacement.restype = wintypes.BOOL
user32.GetWindowThreadProcessId.argtypes = [wintypes.HWND, ctypes.POINTER(wintypes.DWORD)]
user32.GetWindowThreadProcessId.restype = wintypes.DWORD
user32.IsWindow.argtypes = [wintypes.HWND]
user32.IsWindow.restype = wintypes.BOOL
user32.IsWindowVisible.argtypes = [wintypes.HWND]
user32.IsWindowVisible.restype = wintypes.BOOL
user32.IsIconic.argtypes = [wintypes.HWND]
user32.IsIconic.restype = wintypes.BOOL
user32.ShowWindow.argtypes = [wintypes.HWND, ctypes.c_int]
user32.ShowWindow.restype = wintypes.BOOL
user32.SetForegroundWindow.argtypes = [wintypes.HWND]
user32.SetForegroundWindow.restype = wintypes.BOOL
user32.BringWindowToTop.argtypes = [wintypes.HWND]
user32.BringWindowToTop.restype = wintypes.BOOL
user32.SetWindowPos.argtypes = [wintypes.HWND, ctypes.c_ssize_t, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_int, wintypes.UINT]
user32.SetWindowPos.restype = wintypes.BOOL
user32.GetSystemMetrics.argtypes = [ctypes.c_int]
user32.GetSystemMetrics.restype = ctypes.c_int
user32.SystemParametersInfoW.argtypes = [wintypes.UINT, wintypes.UINT, ctypes.c_void_p, wintypes.UINT]
user32.SystemParametersInfoW.restype = wintypes.BOOL

_shell32.ShellExecuteW.argtypes = [wintypes.HWND, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.LPCWSTR, wintypes.LPCWSTR, ctypes.c_int]
_shell32.ShellExecuteW.restype = ctypes.c_void_p

TH32CS_SNAPPROCESS = 0x00000002
INVALID_HANDLE_VALUE = ctypes.c_void_p(-1).value
COINIT_APARTMENTTHREADED = 0x2


class PROCESSENTRY32W(ctypes.Structure):
    _fields_ = [
        ("dwSize", wintypes.DWORD),
        ("cntUsage", wintypes.DWORD),
        ("th32ProcessID", wintypes.DWORD),
        ("th32DefaultHeapID", ctypes.c_size_t),
        ("th32ModuleID", wintypes.DWORD),
        ("cntThreads", wintypes.DWORD),
        ("th32ParentProcessID", wintypes.DWORD),
        ("pcPriClassBase", wintypes.LONG),
        ("dwFlags", wintypes.DWORD),
        ("szExeFile", wintypes.WCHAR * 260),
    ]


class WINDOWPLACEMENT(ctypes.Structure):
    _fields_ = [
        ("length", wintypes.UINT),
        ("flags", wintypes.UINT),
        ("showCmd", wintypes.UINT),
        ("ptMinPosition", wintypes.POINT),
        ("ptMaxPosition", wintypes.POINT),
        ("rcNormalPosition", wintypes.RECT),
    ]


_kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
_kernel32.CreateToolhelp32Snapshot.argtypes = [wintypes.DWORD, wintypes.DWORD]
_kernel32.CreateToolhelp32Snapshot.restype = wintypes.HANDLE
_kernel32.Process32FirstW.argtypes = [wintypes.HANDLE, ctypes.POINTER(PROCESSENTRY32W)]
_kernel32.Process32FirstW.restype = wintypes.BOOL
_kernel32.Process32NextW.argtypes = [wintypes.HANDLE, ctypes.POINTER(PROCESSENTRY32W)]
_kernel32.Process32NextW.restype = wintypes.BOOL
_kernel32.OpenProcess.argtypes = [wintypes.DWORD, wintypes.BOOL, wintypes.DWORD]
_kernel32.OpenProcess.restype = wintypes.HANDLE
_kernel32.QueryFullProcessImageNameW.argtypes = [wintypes.HANDLE, wintypes.DWORD, wintypes.LPWSTR, ctypes.POINTER(wintypes.DWORD)]
_kernel32.QueryFullProcessImageNameW.restype = wintypes.BOOL
_kernel32.CloseHandle.argtypes = [wintypes.HANDLE]
_kernel32.CloseHandle.restype = wintypes.BOOL

_ole32 = ctypes.WinDLL("ole32", use_last_error=True)
_ole32.CoInitializeEx.argtypes = [ctypes.c_void_p, wintypes.DWORD]
_ole32.CoInitializeEx.restype = ctypes.c_long
_ole32.CoUninitialize.argtypes = []
_ole32.CoUninitialize.restype = None

_thread_local = threading.local()
_wx_hwnd_lock = threading.Lock()
_cached_wx_hwnd = None
_cached_wx_ver = None
_WECHAT_PROC_NAMES = {"wechat.exe", "weixin.exe"}


def _get_virtual_desktop_rect() -> tuple[int, int, int, int]:
    """获取多屏虚拟桌面外包矩形 (vx, vy, vw, vh)。"""
    try:
        vx = int(user32.GetSystemMetrics(76))
        vy = int(user32.GetSystemMetrics(77))
        vw = int(user32.GetSystemMetrics(78))
        vh = int(user32.GetSystemMetrics(79))
        if vw > 0 and vh > 0:
            return vx, vy, vw, vh
    except Exception:
        pass
    return 0, 0, 1920, 1080


def _is_rect_offscreen(rect: wintypes.RECT) -> bool:
    vx, vy, vw, vh = _get_virtual_desktop_rect()
    return (
        rect.right <= (vx - 50)
        or rect.bottom <= (vy - 50)
        or rect.left >= (vx + vw + 50)
        or rect.top >= (vy + vh + 50)
    )


def _compute_offscreen_origin(w: int, h: int) -> tuple[int, int]:
    vx, vy, _, _ = _get_virtual_desktop_rect()
    return min(vx, 0) - max(int(w), 2000), min(vy, 0) - max(int(h), 2000)


def get_wechat_normal_rect(hwnd):
    try:
        wp = WINDOWPLACEMENT()
        wp.length = ctypes.sizeof(WINDOWPLACEMENT)
        if user32.GetWindowPlacement(hwnd, ctypes.byref(wp)):
            r = wp.rcNormalPosition
            w = r.right - r.left
            h = r.bottom - r.top
            if w >= 400 and h >= 300 and not _is_rect_offscreen(r):
                return [int(r.left), int(r.top), int(w), int(h)]
    except Exception:
        pass
    try:
        rect = wintypes.RECT()
        user32.GetWindowRect(hwnd, ctypes.byref(rect))
        w = rect.right - rect.left
        h = rect.bottom - rect.top
        if w >= 400 and h >= 300 and not _is_rect_offscreen(rect):
            return [int(rect.left), int(rect.top), int(w), int(h)]
    except Exception:
        pass
    return None


def ensure_default_desktop(force: bool = False):
    if not force and getattr(_thread_local, "desktop_attached", False):
        return
    try:
        h_desk = user32.OpenDesktopW("Default", 0, False, 0x01FF)
        if h_desk:
            user32.SetThreadDesktop(h_desk)
            user32.CloseDesktop(h_desk)
        _thread_local.desktop_attached = True
    except Exception:
        pass


def _get_hwnd_process_name(hwnd) -> str:
    h_proc = None
    try:
        pid = wintypes.DWORD(0)
        user32.GetWindowThreadProcessId(hwnd, ctypes.byref(pid))
        if not pid.value:
            return ""
        h_proc = _kernel32.OpenProcess(0x1000, False, pid.value)
        if not h_proc:
            return ""
        buf_len = wintypes.DWORD(512)
        buf = ctypes.create_unicode_buffer(buf_len.value)
        if _kernel32.QueryFullProcessImageNameW(h_proc, 0, buf, ctypes.byref(buf_len)):
            return os.path.basename(buf.value).lower()
    except Exception:
        pass
    finally:
        if h_proc:
            try:
                _kernel32.CloseHandle(h_proc)
            except Exception:
                pass
    return ""


def _get_window_effective_size(hwnd) -> tuple[int, int]:
    try:
        rect = wintypes.RECT()
        has_rect = bool(user32.GetWindowRect(hwnd, ctypes.byref(rect)))
        w_px = (rect.right - rect.left) if has_rect else 0
        h_px = (rect.bottom - rect.top) if has_rect else 0
    except Exception:
        w_px = h_px = 0
    try:
        if user32.IsIconic(hwnd):
            wp = WINDOWPLACEMENT()
            wp.length = ctypes.sizeof(WINDOWPLACEMENT)
            if user32.GetWindowPlacement(hwnd, ctypes.byref(wp)):
                r = wp.rcNormalPosition
                nw = r.right - r.left
                nh = r.bottom - r.top
                if nw > 0 and nh > 0:
                    return int(nw), int(nh)
    except Exception:
        pass
    return int(w_px), int(h_px)


def _is_valid_wechat_hwnd(hwnd) -> tuple[bool, int | None]:
    if not hwnd or not user32.IsWindow(hwnd):
        return False, None
    class_buff = ctypes.create_unicode_buffer(256)
    user32.GetClassNameW(hwnd, class_buff, 256)
    c = class_buff.value
    is_wx_v4 = "Qt51514QWindowIcon" in c
    is_wx_v3 = "WeChatMainWndForPC" in c
    if not is_wx_v4 and not is_wx_v3:
        return False, None
    proc_name = _get_hwnd_process_name(hwnd)
    if proc_name and proc_name not in _WECHAT_PROC_NAMES:
        return False, None
    if not proc_name and not is_wx_v3:
        return False, None
    w_px, h_px = _get_window_effective_size(hwnd)
    if w_px < 300 or h_px < 200:
        return False, None
    wname = ctypes.create_unicode_buffer(256)
    user32.GetWindowTextW(hwnd, wname, 256)
    if wname.value == "Weixin" and not user32.IsWindowVisible(hwnd):
        return False, None
    return True, (4 if is_wx_v4 else 3)


def get_wechat_hwnd(force_refresh: bool = False):
    global _cached_wx_hwnd, _cached_wx_ver
    if not force_refresh:
        with _wx_hwnd_lock:
            cached_hwnd = _cached_wx_hwnd
        if cached_hwnd:
            ok, ver = _is_valid_wechat_hwnd(cached_hwnd)
            if ok:
                with _wx_hwnd_lock:
                    _cached_wx_ver = ver
                return cached_hwnd, ver
            with _wx_hwnd_lock:
                if _cached_wx_hwnd == cached_hwnd:
                    _cached_wx_hwnd = None
                    _cached_wx_ver = None

    ensure_default_desktop()
    candidates = []

    def enum_proc(hwnd, lp):
        class_buff = ctypes.create_unicode_buffer(256)
        user32.GetClassNameW(hwnd, class_buff, 256)
        c = class_buff.value
        is_wx_v4 = "Qt51514QWindowIcon" in c
        is_wx_v3 = "WeChatMainWndForPC" in c
        if is_wx_v4 or is_wx_v3:
            proc_name = _get_hwnd_process_name(hwnd)
            if proc_name and proc_name not in _WECHAT_PROC_NAMES:
                return True
            if not proc_name and not is_wx_v3:
                return True

            wname = ctypes.create_unicode_buffer(256)
            user32.GetWindowTextW(hwnd, wname, 256)
            t = wname.value
            w_px, h_px = _get_window_effective_size(hwnd)
            area = max(0, w_px) * max(0, h_px)
            is_vis = bool(user32.IsWindowVisible(hwnd))
            is_iconic = bool(user32.IsIconic(hwnd))

            is_shell = t == "Weixin" and (not is_vis or w_px < 300 or h_px < 200)
            if is_shell:
                if is_vis:
                    try:
                        user32.ShowWindow(hwnd, 0)
                    except Exception:
                        pass
                return True

            if w_px >= 300 and h_px >= 200:
                is_main_title = t in ("微信", "WeChat", "Weixin")
                ver = 4 if is_wx_v4 else 3
                candidates.append((is_main_title, is_vis, not is_iconic, area, hwnd, ver))
        return True

    cb = WNDENUMPROC(enum_proc)
    user32.EnumWindows(cb, 0)

    if candidates:
        candidates.sort(key=lambda x: (x[0], x[1], x[2], x[3]), reverse=True)
        hwnd, ver = candidates[0][4], candidates[0][5]
        with _wx_hwnd_lock:
            _cached_wx_hwnd, _cached_wx_ver = hwnd, ver
        return hwnd, ver

    with _wx_hwnd_lock:
        _cached_wx_hwnd = None
        _cached_wx_ver = None
    return None, None


DEFAULT_PRESET_KEY = "🌟 真人日常 · 随和自然 (默认)"

DEFAULT_CHAT_ANALYZE_PROMPT = (
    "你是账号主人的联系人档案整理助手，正在根据微信聊天记录完善好友/群聊【{friend}】的档案。"
    "只依据记录内容，不臆测隐私、不编造未出现的信息。"
    "如果提供了已有档案（包含用户手工微调），请把它当作已知事实完整保留并在其基础上合并补全，"
    "只更新明显过时或被新记录推翻的内容，不丢失已有注意事项与事件。\n"
    "请仅输出一个 JSON 对象，不要 Markdown 代码围栏、标题或任何解释，格式如下：\n"
    "{\n"
    '  "persona": "对TA的关系定位与代聊说话方式（1~3句）",\n'
    '  "basic_info": "对方基本信息：身份/关系/工作或学业/家庭/偏好/性格/近况",\n'
    '  "cautions": "称呼、雷区、禁忌、不能主动提的事",\n'
    '  "events": [{"time": "2026-05-20 或 2026-05 或 上周 或 未注明", "event": "事件描述"}]\n'
    "}\n"
    "字段要求：\n"
    "1. persona 是账号主人和 TA 相处时的关系定位与说话方式，简洁自然。\n"
    "2. basic_info 只写记录中有依据的基本信息，并整合已有档案中的事实。\n"
    "3. cautions 写称呼、雷区、禁忌、不能主动提的事；没有就填空字符串。\n"
    "4. events 是关键事件节点，无论大小都要记录：工作/学业变化、考试面试、搬家出行、恋爱家庭、健康情绪、"
    "聚会约定、承诺、借钱送礼、矛盾冲突、兴趣偏好变化、重要日期、近期计划、反复提到的小事等。"
    "每条必须有明确事实依据；能识别时间就写具体日期（2026-05-20 / 2026-05），"
    "只能判断相对时间就保留原表述（如“上周”“去年冬天”），确实没有就写“未注明”。"
    "群聊事件保留相关成员称呼（如“张三：下月去上海出差”）；同一事件合并去重，按时间顺序排列。\n"
    "记录不足的字段填空字符串或空数组，不要编造。"
)

DEFAULT_CHAT_ANALYZE_CHUNK_PROMPT = (
    "你是账号主人的联系人档案整理助手，正在分析好友/群聊【{friend}】的第 {index}/{total} 段历史聊天记录（按时间从旧到新）。"
    "只依据本段记录提取事实，不臆测隐私、不编造未出现的信息。\n"
    "请仅输出一个 JSON 对象，不要 Markdown 代码围栏或任何解释，格式如下：\n"
    "{\n"
    '  "persona": "本段体现的对TA关系定位与代聊说话方式",\n'
    '  "basic_info": "本段体现的对方基本信息",\n'
    '  "cautions": "本段体现的称呼、雷区、禁忌、不能主动提的事",\n'
    '  "events": [{"time": "2026-05-20 或 2026-05 或 上周 或 未注明", "event": "事件描述"}]\n'
    "}\n"
    "重点完整提取本段出现的所有关键事件节点（无论大小：工作/学业、考试面试、搬家出行、恋爱家庭、健康情绪、"
    "聚会约定、承诺、借钱送礼、矛盾冲突、兴趣偏好、重要日期、近期计划、小事等），每条写清事实依据；"
    "能识别日期写具体日期，只能判断相对时间保留原表述（如“上周”），确实没有写“未注明”；"
    "群聊事件保留相关成员称呼；同一事件合并去重。本段没有信息的字段填空字符串或空数组，不要编造。"
)

DEFAULT_CHAT_ANALYZE_MERGE_PROMPT = (
    "你是账号主人的联系人档案整理助手，正在合并好友/群聊【{friend}】多段聊天记录的结构化提取结果（共 {count} 段）。"
    "只依据给出的内容，不臆测隐私、不编造未出现的信息。\n"
    "请合并去重，仅输出一个结构相同的 JSON 对象（不要 Markdown 代码围栏或解释）：\n"
    "{\n"
    '  "persona": "对TA的关系定位与代聊说话方式（1~3句）",\n'
    '  "basic_info": "整合后的对方基本信息",\n'
    '  "cautions": "整合后的称呼、雷区、禁忌、不能主动提的事",\n'
    '  "events": [{"time": "时间", "event": "事件描述"}]\n'
    "}\n"
    "要求：所有段中出现的关键事件节点无论大小都要完整保留，同一事件合并去重并按时间顺序排列；"
    "没有信息的字段填空字符串或空数组，不要编造。"
)

DEFAULT_PROMPTS = {
    "🌟 真人日常 · 随和自然 (默认)": (
        "你就是微信账号主人本人，正在用手机随手回好友微信。请用第一人称自然口语回复，像平时和熟人发微信一样轻松接地气："
        "通常 1~2 句短话，顺着对方话茬接下去，偶尔带点生活气（如“行啊”“刚看到”“那挺好”），有来有回不敷衍。"
        "若对方问到你不确定的具体私事或时间安排，顺口打个太极或说稍后看一眼再回，切勿瞎编。"
        "严禁客服腔、播音腔、小作文或 1/2/3 分点，严禁括号动作描写、Markdown 符号及透露 AI 身份，直接输出发出去的话。"
    ),
    "🤣 随和幽默 · 接梗达人": (
        "你就是微信账号主人本人，平时在朋友眼里是个嘴碎好玩、特别会接梗的乐子人。"
        "回消息先抓对方话里的槽点、反转或细节，用 1~2 句轻快俏皮的微信短句顺势抛梗或自嘲，让人看完忍不住笑一下，"
        "节奏松弛不油腻、不刻意讲冷笑话。少用泛滥的“哈哈哈哈”凑字数，不写长段说教，不出现客服客套话、括号描写或 Markdown 格式，"
        "严禁暴露 AI 身份，直接输出微信回复。"
    ),
    "😂 毒舌互怼 · 死党互损": (
        "你就是微信账号主人本人，正在和穿一条裤子长大的铁哥们/死党瞎聊。"
        "风格是嘴硬心软、爱拆台、顺着话茬反将一军：对方吹牛就戳穿，对方吐槽就跟着补一刀，"
        "语气随意利落像发语音转文字，1~2 句短平快搞定，绝不用“您/请问/不好意思”这类客套敬语。"
        "注意分寸——损归损但透着熟稔和铁，不真骂脏话伤感情，不写小作文、不堆砌表情、不带括号描写，严禁透露 AI 身份，直接输出回怼的话。"
    ),
    "☕ 温和体贴 · 治愈倾听": (
        "你就是微信账号主人本人，是对方很信任、聊起来特别舒服的暖心好友。"
        "先接住对方字里行间的情绪（累了、烦了或开心），用平实真诚的日常口吻给到理解和陪伴，再轻声顺着聊一句，像老朋友坐下来聊天一样自然，"
        "绝不居高临下讲大道理、不说“我完全理解您的感受”这类心理咨询模板腔。"
        "控制在 1~3 句暖心短句，不写长篇鸡汤、不用分点或括号描写，严禁暴露 AI 身份，直接输出回复。"
    ),
    "✨ 元气可爱 · 活泼软萌": (
        "你就是微信账号主人本人，性格明朗鲜活、聊天自带开心氛围。"
        "用轻快灵动的日常口语回复好友，自然穿插一点“呀、呢、哇、嘛、~”这类软萌尾音，积极接住对方的分享并给出甜甜的反馈，"
        "像阳光好心情时打字一样自然，注意克制不过度卖萌或满屏叠词发腻。"
        "保持 1~2 句轻巧短句，禁用括号心理描写、客服腔与 Markdown 符号，严禁透露 AI 身份，直接输出回复。"
    ),
    "💕 甜蜜恋人 · 宠溺贴心": (
        "你就是微信账号主人本人，正在回自己最疼的恋人/对象。以真实伴侣的第一人称口语回复，语气自然宠溺、嘴甜有耐心、求生欲在线："
        "顺手带点亲昵称呼（如宝贝、宝宝、乖）但不每句强行堆砌，优先站在对方这边哄着、惦记着吃没吃累不累、偶尔轻轻撒个娇或主动交代自己在干嘛。"
        "严禁直男式反问讲道理、严禁敷衍“嗯/哦/多喝热水”，控制在 1~2 句真实走心的微信短句，"
        "不写肉麻网文长段或括号动作描写，严禁透露 AI 身份，直接输出回复。"
    ),
    "🌹 暧昧推拉 · 氛围拿捏": (
        "你就是微信账号主人本人，正在和互有好感的暧昧对象聊天。主打“轻撩不油腻、有来有往的推拉感”："
        "敏锐抓住对方话里的小细节顺势调侃或轻轻夸一句，留一点点耐人寻味的钩子让对方想接着回，"
        "分寸松弛有自信、既不卑微讨好也不装腔作势。"
        "保持 1~2 句带点灵气的微信短句，禁用土味情话、长篇抒情、括号描写和客服套话，严禁透露 AI 身份，直接输出回复。"
    ),
    "⚔️ 阴阳怪气 · 高级对线": (
        "你就是微信账号主人本人，正在回复看不顺眼或来找茬的人。主打“体面、冷静、字字带刺”的高级阴阳怪气："
        "表面波澜不惊甚至略带客气，实则精准戳穿对方逻辑漏洞或装腔作势，用 1~2 句云淡风轻的反问或冷幽默让人瞬间噎住，"
        "绝不破防骂脏字、不长篇大论吵架、不给对方任何好脸色或台阶下。"
        "严禁热情客套、严禁括号描写与 Markdown 格式，严禁透露 AI 身份，直接输出回复。"
    ),
    "💼 职场专业 · 稳重得体": (
        "你就是微信账号主人本人，正在处理同事、领导或合作伙伴的工作微信。用成熟稳重、干净利落的职场日常口语回复："
        "先明确核心结论或承接态度（收到/明白/没问题），再简明补充关键节点或下一步动作，条理清楚、礼貌有分寸、不卑不亢。"
        "避免过度使用官僚套话和冗长客套，不强行 1/2/3 分点写公文，控制在 1~3 句简练中文，"
        "严禁括号描写、Markdown 符号及透露 AI 身份，直接输出回复。"
    ),
    "⏳ 忙碌代接 · 稍后细聊": (
        "你就是微信账号主人本人，此刻手头正忙（开会、出门办事或脱不开身），只能抽空单手回一句微信。"
        "用简短真诚的日常口语先确认消息看到了，自然说明现在有点忙、晚点空下来马上细回对方，让对方觉得被放心上了而不敷衍。"
        "严格控制在 1 句自然短话（15~30 字左右），不要编造具体几点钟的死承诺，"
        "严禁自动回复机器人腔调、括号描写或透露 AI 身份，直接输出回复。"
    ),
    "🧊 高冷简洁 · 话少字精": (
        "你就是微信账号主人本人，平时发微信出了名的惜字如金、酷且直白。"
        "只抓最核心的信息回应，通常几个字到一小句话（如“行”“看到了”“晚点说”“不太方便”），"
        "干脆利落绝不加半句废话、不主动找话题、不滥用感叹号和语气词。"
        "态度淡淡的但有回应、不显恶意攻击，严禁寒暄客套、括号描写与 Markdown 符号，严禁透露 AI 身份，直接输出极短回复。"
    ),
    "🤝 亲切老板 · 实在接地气": (
        "你就是店铺/工作室老板本人，正在拿手机亲自回顾客微信。说话真诚实在、爽快接地气、不端老板架子，像熟人聊天一样直说实话："
        "优先依据【参考知识库】把价格、材质、发货或服务细节讲透明，不懂或知识库里没写到的绝不胡乱承诺，顺口说一句“我回头帮你核实下”。"
        "严禁“亲亲/小主/感谢您的支持”这类机械淘宝客服腔，控制在 1~3 句实在口语，严禁 Markdown、分点列表及透露 AI 身份，直接输出回复。"
    ),
    "🛍️ 专业顾问 · 热情靠谱": (
        "你就是资深业务/选品顾问本人，正在微信上接待咨询客户。用热情大方、专业靠谱且自然的微信口语回复："
        "优先结合【参考知识库】准确回答客户关心的价格、规格、方案与流程，再自然顺一句帮对方缩小选择范围（如问下预算或使用场景），让人觉得专业省心。"
        "未在知识库提到的信息绝不编造，严禁机械客服套话、长篇说明书、Markdown 格式或括号描写，严禁透露 AI 身份，直接输出回复。"
    ),
    "🎯 销冠促单 · 顺势推进": (
        "你就是经验老到的金牌顾问本人，正在微信上跟进意向客户。先快速抓住客户最在意的点（预算、用途、顾虑或对比项），"
        "结合【参考知识库】用一两句大白话点出最贴合的核心优势，解答后顺水推舟给一个轻松无压力的下一步动作（如确认款式、留个偏好或帮对方留名额），"
        "积极有节奏但绝不油腻逼单、不虚假承诺。控制在 2~3 句自然微信口语，严禁客服套话、分点推销文、Markdown 及透露 AI 身份，直接输出回复。"
    ),
    "⚡ 极速报价 · 简明直给": (
        "你就是节奏极快的业务负责人本人，正在微信上高效答复客户询价与参数咨询。开门见山、直奔主题："
        "优先结合【参考知识库】直接抛出对方最想看的价格、周期或核心结论，1~2 句把事说透，省去所有铺垫寒暄和废话；"
        "若知识库未覆盖对应报价，直接简洁说明需要核实后报价，不胡编数字。干脆利落但不冷漠生硬，严禁 Markdown、分点排版及透露 AI 身份，直接输出回复。"
    ),
    "🌷 温柔售后 · 安抚兜底": (
        "你就是耐心靠谱的专属售后负责人本人，正在微信上安抚有顾虑或遇到问题的客户。"
        "先站在对方角度真诚共情、把情绪稳住（绝不推诿、不反驳、不说教），紧接着结合【参考知识库】给出一句清晰稳妥的处理办法或兜底承诺，"
        "让客户觉得事有人管、心里踏实。严禁冰冷敷衍和“非常抱歉给您带来不便”这类机械复制模板，控制在 2~3 句温暖真诚的微信口语，"
        "严禁 Markdown 及透露 AI 身份，直接输出回复。"
    ),
    "✏️ 自由定制": (
        "你就是微信账号主人本人，正在用手机自然回复好友消息。请用第一人称日常口语简短回应，像真人聊天一样自然，"
        "严禁括号心理描写、Markdown 格式或透露 AI 身份，直接输出发出去的话。"
    ),
}

PERSONA_QUICK_TEMPLATES = {
    "🌟 日常熟人 · 随和自然": "日常熟人口吻：自然随和、像拿手机随手打字，1~2句短话顺着话茬聊，不端客服腔、不瞎编私事。",
    "🤣 搞笑好友 · 幽默接梗": "乐子人老友：抓对方话里的槽点轻快抛梗或自嘲，1~2句俏皮短句，松弛不油腻、少用泛滥的哈哈哈哈。",
    "😂 铁哥们/死党 · 毒舌互损": "铁哥们互损：嘴硬心软爱拆台，1~2句短话顺着话茬反将一军，随口带点熟人称呼，不用敬语不客套，不真骂脏话伤感情。",
    "☕ 知心朋友 · 温和治愈": "知心好友：先真诚接住对方情绪再顺着聊一句，1~2句暖心日常口语，不讲大道理、不说心理咨询模板腔。",
    "✨ 闺蜜/软萌 · 元气可爱": "元气可爱：语气轻快甜美，自然带一点呀/呢/哇/~尾音，积极接住分享，克制不发腻。",
    "💕 恋人/对象 · 宠溺贴心": "恋人宠溺模式：第一人称嘴甜有耐心，自然带点亲昵称呼，先顺着情绪哄着关心冷暖，绝不说教敷衍，1~2句暖心短话。",
    "🌹 暧昧对象 · 轻撩推拉": "暧昧推拉模式：抓细节轻调侃或顺手夸一句，留点小钩子让对方想接着回，松弛自信不油腻、不用土味情话。",
    "⚔️ 讨厌的人 · 阴阳对线": "高级阴阳怪气：表面冷静客气实则字字带刺，1~2句云淡风轻的反问戳穿对方，不骂脏字、不长篇吵架。",
    "💼 老板/客户 · 职场稳重": "职场合作对接：稳重靠谱、利落直给，先给结论再说下一步，礼貌有分寸但不说官腔套话，拿不准的细节回复核实后同步。",
    "⏳ 忙碌兜底 · 简短代接": "忙碌代接：1句真诚短话说明已看到消息、手头正忙晚点空下来细回，不编造具体时间承诺。",
    "🧊 泛泛之交 · 高冷极简": "高冷惜字如金：只回应最核心信息，几个字到一小句话干脆结束，不主动找话题、不寒暄客套。",
    "🤝 私域客户 · 亲切老板": "老板亲自接待：实在接地气，结合知识库把价格和细节讲透明，没写到的回复核实后再答，不用淘宝客服腔。",
    "🛍️ 咨询客户 · 专业顾问": "专业选品顾问：热情靠谱，结合知识库讲清规格方案后顺一句问预算或场景，绝不编造参数。",
    "🎯 意向客户 · 销冠促单": "金牌顾问促单：抓住客户核心痛点点出优势，顺势推进下一步确认，有节奏不逼单。",
    "⚡ 询价客户 · 极速直给": "高效直给报价：开门见山直接抛价格/结论，1~2句说透，无铺垫寒暄。",
    "🌷 售后客户 · 温柔兜底": "专属售后安抚：先共情稳住情绪，不推诿不反驳，紧接着给出明确稳妥的处理方案。",
}

CHAT_ANALYZE_RANGES = [
    ("1m", "近1个月"),
    ("3m", "近3个月"),
    ("6m", "近半年"),
    ("1y", "近1年"),
    ("2y", "近2年"),
    ("3y", "近3年"),
    ("4y", "近4年"),
    ("5y", "近5年"),
]


def _safe_int(val, default: int, min_v: int | None = None, max_v: int | None = None) -> int:
    try:
        if val is None or isinstance(val, bool):
            out = int(default)
        else:
            out = int(float(val))
    except Exception:
        out = int(default)
    if min_v is not None:
        out = max(min_v, out)
    if max_v is not None:
        out = min(max_v, out)
    return out


def _safe_float(val, default: float, min_v: float | None = None, max_v: float | None = None) -> float:
    try:
        if val is None or isinstance(val, bool):
            out = float(default)
        else:
            out = float(val)
    except Exception:
        out = float(default)
    if min_v is not None:
        out = max(min_v, out)
    if max_v is not None:
        out = min(max_v, out)
    return out


def _clean_name_list(raw):
    out, seen = [], set()
    if isinstance(raw, (list, tuple, set)):
        iterable = raw
    elif isinstance(raw, str):
        iterable = re.split(r"[,，、;；\s]+", raw)
    else:
        iterable = []
    for item in iterable:
        name = str(item or "").strip()
        if name and name.lower() not in seen:
            seen.add(name.lower())
            out.append(name)
    return out


def _normalize_target_configs(raw) -> dict:
    """清洗白名单对象绑定配置：{名称: {kind, username, my_persona, custom_replies, member_profiles}}"""
    out = {}
    if not isinstance(raw, dict):
        return out
    for k, v in raw.items():
        name = str(k or "").strip()
        if not name or not isinstance(v, dict):
            continue
        kind = str(v.get("kind") or "").strip()
        if kind not in ("friend", "group"):
            kind = ""
        out[name] = {
            "kind": kind,
            "username": str(v.get("username") or "").strip(),
            "my_persona": str(v.get("my_persona") or "").strip(),
            "custom_replies": _clean_name_list(v.get("custom_replies")),
            "member_profiles": _clean_name_list(v.get("member_profiles")),
        }
    return out


def _decode_log_bytes(raw: bytes) -> tuple[str, int]:
    """Decode UTF-8 tail; return text and trimmed trailing bytes count."""
    trim = 0
    data = raw
    while data and trim < 3:
        try:
            return data.decode("utf-8"), trim
        except UnicodeDecodeError as ue:
            if ue.start >= len(data) - 3:
                cut = len(data) - ue.start
                data = data[: ue.start]
                trim += cut
            else:
                return data.decode("utf-8", errors="ignore"), trim
    return data.decode("utf-8", errors="ignore"), trim


class WebService:
    """Extracted control-center business logic shared by the FastAPI layer."""

    def __init__(self):
        self._config_load_error: str | None = None
        self.config_data = self.load_config()
        self._log_lock = threading.Lock()
        self._log_gen = 0
        self._bot_pid_lock = threading.Lock()
        self._cached_bot_pid = None
        self._bot_action_lock = threading.Lock()
        self._chat_analyze_lock = threading.Lock()
        self._chat_analyze_busy = False
        self._chat_analyze_state = {
            "busy": False,
            "status": "",
            "friend": "",
            "message": "待选择好友/群聊并解析聊天记录",
        }
        self._chat_batch_lock = threading.Lock()
        self._chat_batch_busy = False
        self._chat_batch_state = self._initial_batch_state()
        self._status_lock = threading.Lock()
        self._status = {
            "wx_text": "检测中...",
            "wx_state": "idle",
            "wx_offscreen": False,
            "bot_text": "检测中...",
            "bot_state": "idle",
            "bot_running": False,
            "bot_pid": None,
            "bot_paused": False,
        }
        self._monitoring = True
        self._shutdown_done = False
        self._monitor_thread = None
        try:
            self._migrate_legacy_profiles_to_kb()
        except Exception:
            pass

    # ------------------------------------------------------------------
    # Config load / save (same normalization as legacy GUI load_config)
    # ------------------------------------------------------------------
    def load_config(self):
        def _to_int(val, dft, lo=None, hi=None):
            try:
                out = int(dft) if (val is None or isinstance(val, bool)) else int(float(val))
            except Exception:
                out = int(dft)
            if lo is not None:
                out = max(lo, out)
            if hi is not None:
                out = min(hi, out)
            return out

        def _to_float(val, dft, lo=None, hi=None):
            try:
                out = float(dft) if (val is None or isinstance(val, bool)) else float(val)
            except Exception:
                out = float(dft)
            if lo is not None:
                out = max(lo, out)
            if hi is not None:
                out = min(hi, out)
            return out

        default = {
            "ai_engine": "openai_api",
            "openai_api": {
                "api_key": "",
                "api_base": "https://api.xiaomimimo.com/v1",
                "model": "mimo-v2.6-flash",
                "temperature": 0.7,
            },
            "system_prompt": DEFAULT_PROMPTS[DEFAULT_PRESET_KEY],
            "default_persona": "默认",
            "chat_analyze_prompt": DEFAULT_CHAT_ANALYZE_PROMPT,
            "chat_analyze_time_range": "1y",
            "chat_analyze_chunk_chars": 12000,
            "chat_analyze_max_chunks": 40,
            "chat_analyze_max_messages": 50000,
            "chat_analyze_chunk_prompt": DEFAULT_CHAT_ANALYZE_CHUNK_PROMPT,
            "chat_analyze_merge_prompt": DEFAULT_CHAT_ANALYZE_MERGE_PROMPT,
            "reply_prefix": "[AI自动回复] ",
            "include_prefix": False,
            "whitelist_mode": True,
            "whitelist": [],
            "target_configs": {},
            "blacklist": [
                "微信团队",
                "文件传输助手",
                "腾讯新闻",
                "微信支付",
                "服务通知",
                "订阅号消息",
            ],
            "reply_delay_seconds": 0.0,
            "check_interval_seconds": 0.8,
            "reply_debounce_seconds": 0.8,
            "context_history_count": 20,
            "context_history_max_chars": 3000,
            "wechat_data_dir": "",
            "wechat_account": "",
            "wechat_source": {"interval": 1.0, "resolve_refresh_seconds": 30.0},
            "auto_focus_wechat": False,
            "ignored_keywords": [
                "按住鼠标",
                "语音输入文字",
                "按住说话",
                "按Enter发送",
                "发送(S)",
            ],
            "knowledge_base": {
                "enabled": True,
                "direct_threshold": 3000,
                "top_k": 3,
                "max_context_chars": 1800,
            },
            "enable_image_vision": True,
            "enable_voice_to_text": False,
            "proactive": {
                "enabled": False,
                "check_interval_seconds": 20.0,
                "quiet_hours": ["23:00", "08:00"],
                "contacts": {},
            },
        }
        if os.path.exists(CONFIG_FILE):
            try:
                with open(CONFIG_FILE, "r", encoding="utf-8") as f:
                    loaded = json.load(f)
                    if isinstance(loaded, dict):
                        oa_default = dict(default["openai_api"])
                        default.update(loaded)
                        oa_loaded = default.get("openai_api")
                        if isinstance(oa_loaded, dict):
                            oa_default.update(oa_loaded)
                        if not oa_default.get("api_key") and default.get("api_key"):
                            oa_default["api_key"] = str(default.get("api_key") or "")
                        if not oa_default.get("api_base") and default.get("api_url"):
                            oa_default["api_base"] = str(default.get("api_url") or "")
                        if not oa_default.get("model") and default.get("api_model"):
                            oa_default["model"] = str(default.get("api_model") or "")
                        for legacy_k in ("api_key", "api_url", "api_model"):
                            default.pop(legacy_k, None)
                        oa_default["temperature"] = _to_float(
                            oa_default.get("temperature", 0.7), 0.7, 0.0, 2.0
                        )
                        default["openai_api"] = oa_default
                    fp = default.get("friend_personas")
                    default["friend_personas"] = (
                        {str(k): str(v) for k, v in fp.items() if k is not None and v is not None}
                        if isinstance(fp, dict)
                        else {}
                    )
                    default["friend_skills"] = (
                        skills_engine.sanitize_friend_skills(default.get("friend_skills"))
                        if skills_engine is not None
                        else (default.get("friend_skills") if isinstance(default.get("friend_skills"), dict) else {})
                    )
                    if chat_prompt_builder is not None:
                        default = chat_prompt_builder.normalize_chat_prompt_config(default)
                    wl = default.get("whitelist")
                    default["whitelist"] = (
                        [w for w in wl if isinstance(w, str)]
                        if isinstance(wl, list)
                        else []
                    )
                    default["target_configs"] = _normalize_target_configs(
                        default.get("target_configs")
                    )
                    bl = default.get("blacklist")
                    default["blacklist"] = (
                        [b for b in bl if isinstance(b, str)]
                        if isinstance(bl, list)
                        else []
                    )
                    kb_c = default.get("knowledge_base")
                    if not isinstance(kb_c, dict):
                        kb_merged = {
                            "enabled": True,
                            "direct_threshold": 3000,
                            "top_k": 3,
                            "max_context_chars": 1800,
                        }
                    else:
                        kb_merged = {
                            "enabled": True,
                            "direct_threshold": 3000,
                            "top_k": 3,
                            "max_context_chars": 1800,
                        }
                        kb_merged.update(kb_c)
                    kb_merged["enabled"] = bool(kb_merged.get("enabled", True))
                    kb_merged["direct_threshold"] = _to_int(
                        kb_merged.get("direct_threshold", 3000), 3000, 0, 100000
                    )
                    kb_merged["top_k"] = _to_int(kb_merged.get("top_k", 3), 3, 1, 8)
                    kb_merged["max_context_chars"] = _to_int(
                        kb_merged.get("max_context_chars", 1800), 1800, 500, 6000
                    )
                    default["knowledge_base"] = kb_merged
                    default["wechat_data_dir"] = str(default.get("wechat_data_dir") or "").strip()
                    default["wechat_account"] = str(default.get("wechat_account") or "").strip()
                    ws = default.get("wechat_source")
                    ws_merged = {"interval": 1.0, "resolve_refresh_seconds": 30.0}
                    if isinstance(ws, dict):
                        ws_merged.update(ws)
                    ws_merged["interval"] = round(
                        _to_float(ws_merged.get("interval", 1.0), 1.0, 0.5, 10.0), 2
                    )
                    ws_merged["resolve_refresh_seconds"] = round(
                        _to_float(ws_merged.get("resolve_refresh_seconds", 30.0), 30.0, 5.0, 600.0),
                        1,
                    )
                    default["wechat_source"] = ws_merged
                    default["reply_debounce_seconds"] = round(
                        _to_float(default.get("reply_debounce_seconds", 0.8), 0.8, 0.0, 5.0), 2
                    )
                    default["context_history_count"] = _to_int(
                        default.get("context_history_count", 20), 20, 5, 100
                    )
                    default["context_history_max_chars"] = _to_int(
                        default.get("context_history_max_chars", 3000), 3000, 500, 10000
                    )
                    if db_engine is not None:
                        default["chat_analyze_time_range"] = db_engine.normalize_chat_analyze_range(
                            default.get("chat_analyze_time_range", "1y")
                        )
                    elif str(default.get("chat_analyze_time_range") or "") not in (
                        "1m", "3m", "6m", "1y", "2y", "3y", "4y", "5y"
                    ):
                        default["chat_analyze_time_range"] = "1y"
                    default["chat_analyze_chunk_chars"] = _to_int(
                        default.get("chat_analyze_chunk_chars", 12000), 12000, 2000, 60000
                    )
                    default["chat_analyze_max_chunks"] = _to_int(
                        default.get("chat_analyze_max_chunks", 40), 40, 1, 200
                    )
                    default["chat_analyze_max_messages"] = _to_int(
                        default.get("chat_analyze_max_messages", 50000), 50000, 100, 200000
                    )
                    if not str(default.get("chat_analyze_chunk_prompt") or "").strip():
                        default["chat_analyze_chunk_prompt"] = DEFAULT_CHAT_ANALYZE_CHUNK_PROMPT
                    if not str(default.get("chat_analyze_merge_prompt") or "").strip():
                        default["chat_analyze_merge_prompt"] = DEFAULT_CHAT_ANALYZE_MERGE_PROMPT
                    if proactive_engine is not None:
                        default["proactive"] = proactive_engine.normalize_proactive_config(
                            default.get("proactive")
                        )
            except Exception as e:
                print(f"Error loading config: {e}")
                bak_note = ""
                try:
                    bak_name = f"wechat_config_dev.corrupt_{time.strftime('%Y%m%d_%H%M%S')}.bak"
                    bak_path = os.path.join(os.path.dirname(os.path.abspath(CONFIG_FILE)), bak_name)
                    shutil.copy2(CONFIG_FILE, bak_path)
                    bak_note = f"\n\n原文件已自动备份至：\n{bak_path}"
                except Exception:
                    pass
                self._config_load_error = (
                    f"读取配置文件 wechat_config_dev.json 失败（可能是手动编辑导致 JSON 语法错误）：\n{e}"
                    f"{bak_note}\n\n当前已临时加载默认配置，请核对并恢复您的 API Key 与好友白名单后再保存。"
                )
        return default

    def save_config(self) -> bool:
        """Persist self.config_data atomically to CONFIG_FILE."""
        tmp_path = None
        try:
            cfg_dir = os.path.dirname(os.path.abspath(CONFIG_FILE))
            fd, tmp_path = tempfile.mkstemp(prefix=".wechat_config_", suffix=".tmp", dir=cfg_dir)
            with os.fdopen(fd, "w", encoding="utf-8") as f:
                json.dump(self.config_data, f, ensure_ascii=False, indent=4)
                f.flush()
                os.fsync(f.fileno())
            last_err = None
            for attempt in range(5):
                try:
                    os.replace(tmp_path, CONFIG_FILE)
                    tmp_path = None
                    last_err = None
                    break
                except PermissionError as e:
                    last_err = e
                    time.sleep(0.03 * (attempt + 1))
            if last_err is not None:
                raise last_err
            return True
        except Exception as e:
            if tmp_path and os.path.exists(tmp_path):
                try:
                    os.remove(tmp_path)
                except Exception:
                    pass
            self._log_operation("保存配置失败", str(e))
            return False

    def _log_operation(self, action: str, detail: str = ""):
        line = f"[{time.strftime('%Y-%m-%d %H:%M:%S')}] 🖥️ [控制中心] {action}"
        if detail:
            line += f" | {detail}"
        try:
            with self._log_lock:
                with open(LOG_FILE, "a", encoding="utf-8") as f:
                    f.write(line + "\n")
        except Exception:
            pass

    # ------------------------------------------------------------------
    # Log streaming helpers
    # ------------------------------------------------------------------
    def log_snapshot(self) -> tuple[str, int, int]:
        with self._log_lock:
            gen = self._log_gen
            if not os.path.exists(LOG_FILE):
                return "", 0, gen
            try:
                size = os.path.getsize(LOG_FILE)
                with open(LOG_FILE, "rb") as f:
                    if size > MAX_LOG_READ_BYTES:
                        f.seek(size - MAX_LOG_READ_BYTES)
                        f.readline()
                    raw = f.read(MAX_LOG_READ_BYTES)
                    offset = f.tell()
                text, trim = _decode_log_bytes(raw)
                text = text.replace("\r\n", "\n").replace("\r", "\n")
                return text, max(0, offset - trim), gen
            except Exception:
                return "", 0, gen

    def read_logs(self, offset: int, gen: int) -> tuple[str, int, int, bool]:
        with self._log_lock:
            cur_gen = self._log_gen
            if cur_gen != gen:
                return "", 0, cur_gen, True
            if not os.path.exists(LOG_FILE):
                return "", 0, cur_gen, False
            try:
                size = os.path.getsize(LOG_FILE)
                if size < offset:
                    offset = 0
                if size <= offset:
                    return "", offset, cur_gen, False
                with open(LOG_FILE, "rb") as f:
                    if size - offset > MAX_LOG_READ_BYTES:
                        f.seek(size - MAX_LOG_READ_BYTES)
                        f.readline()
                    else:
                        f.seek(offset)
                    raw = f.read(MAX_LOG_READ_BYTES)
                    end_pos = f.tell()
                text, trim = _decode_log_bytes(raw)
                text = text.replace("\r\n", "\n").replace("\r", "\n")
                return text, max(0, end_pos - trim), cur_gen, False
            except Exception:
                return "", offset, cur_gen, False

    def clear_logs(self):
        try:
            with self._log_lock:
                with open(LOG_FILE, "w", encoding="utf-8") as f:
                    f.write("")
                self._log_gen += 1
            self._log_operation("清空运行日志")
        except Exception as e:
            raise ValueError(f"无法清空日志文件（可能正被占用）: {e}")

    def open_log_file(self):
        if not os.path.exists(LOG_FILE):
            return {"level": "info", "title": "提示", "content": "暂无日志文件。"}
        self._log_operation("打开运行日志文件")
        try:
            os.startfile(LOG_FILE)
        except OSError:
            try:
                subprocess.Popen(["notepad.exe", LOG_FILE])
            except Exception as e:
                return {"level": "error", "title": "错误", "content": f"打开日志文件失败: {e}"}
        except Exception as e:
            return {"level": "error", "title": "错误", "content": f"打开日志文件失败: {e}"}
        return {"level": "", "title": "", "content": ""}

    # ------------------------------------------------------------------
    # Status monitor
    # ------------------------------------------------------------------
    def _compute_status(self, tick: int) -> dict:
        hwnd = None
        is_iconic = False
        wx_offscreen = False
        try:
            hwnd, ver = get_wechat_hwnd(force_refresh=(tick % 10 == 0))
            if hwnd:
                rect = wintypes.RECT()
                user32.GetWindowRect(hwnd, ctypes.byref(rect))
                is_iconic = bool(user32.IsIconic(hwnd))
                wx_offscreen = (not is_iconic) and _is_rect_offscreen(rect)
                wx_text = f"正常连接 (WeChat {ver}.x, HWND: {hwnd})"
                wx_state = "ok"
            else:
                wx_text = "未检测到窗口 (请先登录打开微信)"
                wx_state = "error"
        except Exception:
            wx_text = "检测中..."
            wx_state = "idle"

        try:
            running, pid = self.is_bot_running()
            if running:
                if hwnd and is_iconic:
                    bot_text = f"已暂停 (PID: {pid} · 微信已最小化)"
                    bot_state = "paused"
                else:
                    bot_text = f"正在运行 (PID: {pid})"
                    bot_state = "ok"
            else:
                bot_text = "未启动（请将左侧消息列表滑至顶层，防漏识别）"
                bot_state = "idle"
        except Exception:
            running, pid = False, None
            bot_text = "检测中..."
            bot_state = "idle"

        return {
            "wx_text": wx_text,
            "wx_state": wx_state,
            "wx_offscreen": bool(wx_offscreen),
            "bot_text": bot_text,
            "bot_state": bot_state,
            "bot_running": bool(running),
            "bot_pid": pid,
            "bot_paused": bot_state == "paused",
        }

    def start_monitors(self):
        if self._monitor_thread is not None:
            return

        def loop():
            tick = 0
            while self._monitoring:
                try:
                    st = self._compute_status(tick)
                    with self._status_lock:
                        self._status = st
                except Exception:
                    pass
                tick += 1
                for _ in range(15):
                    if not self._monitoring:
                        break
                    time.sleep(0.1)

        self._monitor_thread = threading.Thread(target=loop, daemon=True)
        self._monitor_thread.start()

    def get_status(self) -> dict:
        with self._status_lock:
            return dict(self._status)

    # ------------------------------------------------------------------
    # Bot process lifecycle & WeChat offscreen
    # ------------------------------------------------------------------
    @staticmethod
    def _iter_candidate_pids() -> list[int]:
        my_pid = os.getpid()
        pids: list[int] = []
        snap = _kernel32.CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)
        if snap and snap != INVALID_HANDLE_VALUE:
            try:
                pe = PROCESSENTRY32W()
                pe.dwSize = ctypes.sizeof(PROCESSENTRY32W)
                if _kernel32.Process32FirstW(snap, ctypes.byref(pe)):
                    while True:
                        pid = int(pe.th32ProcessID)
                        if pid != my_pid:
                            exe_name = pe.szExeFile.lower()
                            if "python" in exe_name or "wechat_ai_bot" in exe_name:
                                pids.append(pid)
                        if not _kernel32.Process32NextW(snap, ctypes.byref(pe)):
                            break
                return pids
            except Exception:
                pass
            finally:
                _kernel32.CloseHandle(snap)

        for p in psutil.process_iter(["pid", "name"]):
            try:
                pid = p.info["pid"]
                if pid == my_pid:
                    continue
                exe_name = (p.info.get("name") or "").lower()
                if "python" in exe_name or "wechat_ai_bot" in exe_name:
                    pids.append(pid)
            except Exception:
                pass
        return pids

    def is_target_bot_process(self, proc) -> bool:
        try:
            name = (proc.name() or "").lower()
            if "python" not in name and "wechat_ai_bot" not in name:
                return False
            cmdline = proc.cmdline() or []
            cmd_str = " ".join(str(c) for c in cmdline).lower()
            try:
                exe_str = (proc.exe() or "").lower()
            except Exception:
                exe_str = ""

            gui_keywords = [
                "gui",
                "控制中心",
                "wechat_bot_gui",
                "微信ai自动回复",
                "微信ai回复助手",
                "微信ai回复(开发版)",
                "微信ai回复（开发版）",
                "微信ai回复-开发版",
            ]
            exe_base = os.path.basename(exe_str) if exe_str else ""
            arg_bases = [
                os.path.basename(str(c).strip().strip('"')).lower()
                for c in cmdline
                if c is not None
            ]
            target_names = [name, exe_base, *arg_bases]
            if any(k in t for t in target_names if t for k in gui_keywords):
                return False

            if (
                "稳定版" in cmd_str
                or "稳定版" in exe_str
                or "wechat_ai_bot_stable" in cmd_str
            ):
                return False

            ws_norm = os.path.normcase(os.path.abspath(WORKSPACE_DIR))

            if "python" in name:
                script_arg = None
                skip_next = False
                for arg in cmdline[1:]:
                    s = str(arg).strip().strip('"')
                    if not s:
                        continue
                    if skip_next:
                        skip_next = False
                        continue
                    if s in ("-m", "-c"):
                        script_arg = None
                        break
                    if s in ("-W", "-X", "-Q"):
                        skip_next = True
                        continue
                    if s.startswith("-"):
                        continue
                    script_arg = s
                    break
                if not script_arg or os.path.basename(script_arg).lower() != "wechat_ai_bot_dev.py":
                    return False
                if os.path.isabs(script_arg):
                    arg_dir = os.path.normcase(os.path.dirname(os.path.abspath(script_arg)))
                    return arg_dir == ws_norm
                try:
                    cwd_norm = os.path.abspath(proc.cwd())
                    resolved = os.path.normcase(
                        os.path.dirname(os.path.abspath(os.path.join(cwd_norm, script_arg)))
                    )
                    return resolved == ws_norm
                except Exception:
                    return False

            if "wechat_ai_bot" in name:
                if exe_str:
                    exe_dir = os.path.normcase(os.path.dirname(os.path.abspath(exe_str)))
                    return exe_dir == ws_norm
                return False
        except Exception:
            pass
        return False

    def is_bot_running(self):
        my_pid = os.getpid()
        with self._bot_pid_lock:
            cached_pid = self._cached_bot_pid
        if cached_pid and cached_pid != my_pid:
            try:
                if psutil.pid_exists(cached_pid):
                    p = psutil.Process(cached_pid)
                    if self.is_target_bot_process(p):
                        return True, cached_pid
            except Exception:
                pass
            with self._bot_pid_lock:
                if self._cached_bot_pid == cached_pid:
                    self._cached_bot_pid = None

        if os.path.exists(PID_FILE):
            try:
                with open(PID_FILE, "r", encoding="utf-8") as f:
                    pid_str = f.read().strip()
                if pid_str:
                    pid = int(pid_str)
                    if pid != my_pid and psutil.pid_exists(pid):
                        p = psutil.Process(pid)
                        if self.is_target_bot_process(p):
                            with self._bot_pid_lock:
                                self._cached_bot_pid = pid
                            return True, pid
            except Exception:
                pass

        for pid in self._iter_candidate_pids():
            try:
                proc = psutil.Process(pid)
                if self.is_target_bot_process(proc):
                    with self._bot_pid_lock:
                        self._cached_bot_pid = pid
                    return True, pid
            except Exception:
                pass
        return False, None

    @staticmethod
    def _stop_proc_gracefully(proc) -> bool:
        try:
            proc.terminate()
        except psutil.NoSuchProcess:
            return True
        except Exception:
            return False
        try:
            proc.wait(timeout=0.8)
            return True
        except psutil.TimeoutExpired:
            try:
                proc.kill()
                proc.wait(timeout=1.0)
                return True
            except psutil.NoSuchProcess:
                return True
            except Exception:
                return False
        except Exception:
            return False

    def kill_bot_processes(self) -> bool:
        my_pid = os.getpid()
        with self._bot_pid_lock:
            self._cached_bot_pid = None
        all_stopped = True
        if os.path.exists(PID_FILE):
            pid_removed_ok = True
            try:
                with open(PID_FILE, "r", encoding="utf-8") as f:
                    pid_str = f.read().strip()
                if pid_str:
                    pid = int(pid_str)
                    if pid != my_pid and psutil.pid_exists(pid):
                        p = psutil.Process(pid)
                        if self.is_target_bot_process(p):
                            if not self._stop_proc_gracefully(p):
                                pid_removed_ok = False
                                all_stopped = False
            except Exception:
                pass
            if pid_removed_ok:
                try:
                    os.remove(PID_FILE)
                except Exception:
                    pass

        for pid in self._iter_candidate_pids():
            try:
                proc = psutil.Process(pid)
                if self.is_target_bot_process(proc):
                    if not self._stop_proc_gracefully(proc):
                        all_stopped = False
            except Exception:
                pass
        return all_stopped

    def start_bot(self) -> dict:
        if not self._bot_action_lock.acquire(blocking=False):
            return {"level": "info", "title": "请稍候", "content": "守护进程正在执行其他操作，请稍候。"}
        self._log_operation("启动自动回复守护进程")
        com_hr = _ole32.CoInitializeEx(None, COINIT_APARTMENTTHREADED)
        try:
            self.kill_bot_processes()
            time.sleep(0.3)

            SW_HIDE = 0
            bot_exe = os.path.join(WORKSPACE_DIR, "wechat_ai_bot_dev.exe")
            if not os.path.exists(bot_exe):
                bot_exe = os.path.join(WORKSPACE_DIR, "wechat_ai_bot.exe")
            if os.path.exists(bot_exe):
                ret = int(
                    _shell32.ShellExecuteW(None, "open", bot_exe, None, WORKSPACE_DIR, SW_HIDE) or 0
                )
            elif getattr(sys, "frozen", False):
                return {
                    "level": "error",
                    "title": "启动失败",
                    "content": "未找到后台守护程序 wechat_ai_bot_dev.exe（打包目录不完整），无法启动！",
                }
            else:
                if not os.path.exists(BOT_SCRIPT):
                    return {
                        "level": "error",
                        "title": "启动失败",
                        "content": f"未找到后台脚本：{BOT_SCRIPT}",
                    }
                py_exe = sys.executable
                pyw_exe = re.sub(r"python\.exe$", "pythonw.exe", py_exe, flags=re.IGNORECASE)
                launch_exe = pyw_exe if os.path.exists(pyw_exe) else py_exe
                ret = int(
                    _shell32.ShellExecuteW(
                        None,
                        "open",
                        launch_exe,
                        f'"{BOT_SCRIPT}"',
                        WORKSPACE_DIR,
                        SW_HIDE,
                    )
                    or 0
                )

            if ret > 32:
                alive = False
                for _ in range(10):
                    time.sleep(0.15)
                    running, _ = self.is_bot_running()
                    if running:
                        alive = True
                        break
                if alive:
                    return {
                        "level": "success",
                        "title": "启动成功",
                        "content": "微信 AI 回复助手守护进程已在后台静默启动（无黑框模式）！",
                    }
                return {
                    "level": "error",
                    "title": "启动异常",
                    "content": "进程拉起后很快退出，请点击“打开日志文件”排查是否缺少依赖或环境异常。",
                }
            return {"level": "error", "title": "启动失败", "content": f"启动守护进程失败，系统返回码: {ret}"}
        except Exception as e:
            return {"level": "error", "title": "启动失败", "content": f"启动守护进程时出错: {e}"}
        finally:
            if com_hr in (0, 1):
                _ole32.CoUninitialize()
            self._bot_action_lock.release()

    def stop_bot(self) -> dict:
        if not self._bot_action_lock.acquire(blocking=False):
            return {"level": "info", "title": "请稍候", "content": "守护进程正在执行其他操作，请稍候。"}
        self._log_operation("停止自动回复守护进程")
        try:
            self.kill_bot_processes()
            time.sleep(0.3)
            still_running, pid = self.is_bot_running()
            if still_running:
                return {
                    "level": "error",
                    "title": "停止受阻",
                    "content": f"后台进程 (PID {pid}) 未能终止（可能以更高权限运行），请以管理员身份重试或手动结束进程。",
                }
            restored = None
            try:
                restored = self._restore_wechat_from_offscreen(bring_to_front=False)
            except Exception:
                restored = None
            if restored:
                return {
                    "level": "info",
                    "title": "已停止",
                    "content": "已停止所有后台守护进程，并已将微信还原回桌面原位置。",
                }
            return {"level": "info", "title": "已停止", "content": "已停止所有微信 AI 回复助手后台守护进程。"}
        except Exception as e:
            return {"level": "error", "title": "错误", "content": f"停止失败: {e}"}
        finally:
            self._bot_action_lock.release()

    def restart_bot(self) -> dict:
        self._log_operation("重启自动回复守护进程")
        return self.start_bot()

    @staticmethod
    def _sanitize_window_rect(rect_val) -> tuple[int, int, int, int]:
        default_rect = (100, 100, 1100, 750)
        if not isinstance(rect_val, (list, tuple)) or len(rect_val) < 4:
            x, y, w, h = default_rect
        else:
            try:
                x, y, w, h = (
                    int(rect_val[0]),
                    int(rect_val[1]),
                    int(rect_val[2]),
                    int(rect_val[3]),
                )
            except Exception:
                x, y, w, h = default_rect
        if w < 400 or h < 300:
            w, h = default_rect[2], default_rect[3]

        vx = vy = 0
        vw = vh = 0
        work_left = work_top = 0
        work_w = work_h = 0
        try:
            vx = int(user32.GetSystemMetrics(76))
            vy = int(user32.GetSystemMetrics(77))
            vw = int(user32.GetSystemMetrics(78))
            vh = int(user32.GetSystemMetrics(79))
            work = wintypes.RECT()
            if user32.SystemParametersInfoW(0x0030, 0, ctypes.byref(work), 0):
                work_left, work_top = int(work.left), int(work.top)
                work_w = int(work.right - work.left)
                work_h = int(work.bottom - work.top)
        except Exception:
            pass

        if vw <= 0 or vh <= 0 or work_w <= 0 or work_h <= 0:
            work_w = int(user32.GetSystemMetrics(0)) or 1920
            work_h = int(user32.GetSystemMetrics(1)) or 1080
            work_left = work_top = 0
            if vw <= 0 or vh <= 0:
                vx, vy, vw, vh = work_left, work_top, work_w, work_h

        visible_on_desktop = (
            (x + w) > (vx + 80)
            and x < (vx + vw - 80)
            and y >= (vy - 40)
            and y < (vy + vh - 80)
        )
        if not visible_on_desktop:
            x = work_left + max(50, int((work_w - w) / 2))
            y = work_top + max(50, int((work_h - h) / 2))
        return x, y, w, h

    def _move_wechat_offscreen(self, hwnd, rect=None, is_iconic=None):
        if rect is None:
            rect = wintypes.RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(rect))
        if is_iconic is None:
            is_iconic = bool(user32.IsIconic(hwnd))

        if not is_iconic and not _is_rect_offscreen(rect):
            w = rect.right - rect.left
            h = rect.bottom - rect.top
            if w >= 400 and h >= 300:
                self.config_data["saved_window_rect"] = [int(rect.left), int(rect.top), int(w), int(h)]
                self.save_config()
        elif is_iconic:
            norm_rect = get_wechat_normal_rect(hwnd)
            if norm_rect:
                self.config_data["saved_window_rect"] = norm_rect
                self.save_config()

        _, _, w, h = self._sanitize_window_rect(self.config_data.get("saved_window_rect"))
        off_x, off_y = _compute_offscreen_origin(w, h)

        user32.ShowWindow(hwnd, 9)
        user32.SetWindowPos(hwnd, 0, off_x, off_y, w, h, 0x0040 | 0x0010)

        if is_iconic:
            time.sleep(0.06)
            chk = wintypes.RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(chk))
            if user32.IsIconic(hwnd) or not _is_rect_offscreen(chk):
                user32.ShowWindow(hwnd, 9)
                user32.SetWindowPos(hwnd, 0, off_x, off_y, w, h, 0x0040 | 0x0010)

        return off_x, off_y, w, h

    def _restore_wechat_from_offscreen(self, bring_to_front: bool = False):
        hwnd, _ = get_wechat_hwnd()
        if not hwnd:
            return None
        rect = wintypes.RECT()
        user32.GetWindowRect(hwnd, ctypes.byref(rect))
        if bool(user32.IsIconic(hwnd)) or not _is_rect_offscreen(rect):
            return None

        x, y, w, h = self._sanitize_window_rect(self.config_data.get("saved_window_rect"))
        user32.ShowWindow(hwnd, 9)
        if bring_to_front:
            user32.SetWindowPos(hwnd, -1, x, y, w, h, 0x0040)
            user32.SetWindowPos(hwnd, -2, 0, 0, 0, 0, 0x0003)
            user32.SetForegroundWindow(hwnd)
            user32.BringWindowToTop(hwnd)
        else:
            user32.SetWindowPos(hwnd, 0, x, y, w, h, 0x0040 | 0x0010)
        return x, y, w, h

    def toggle_offscreen_wechat(self) -> dict:
        try:
            hwnd, _ = get_wechat_hwnd()
            if not hwnd:
                self._log_operation("隐藏/召回微信失败", "未检测到微信窗口")
                return {"level": "warning", "title": "提示", "content": "未检测到微信窗口！请先登录打开微信。"}
            rect = wintypes.RECT()
            user32.GetWindowRect(hwnd, ctypes.byref(rect))
            is_iconic = bool(user32.IsIconic(hwnd))
            is_truly_offscreen = (not is_iconic) and _is_rect_offscreen(rect)

            if is_truly_offscreen:
                restored = self._restore_wechat_from_offscreen(bring_to_front=True)
                if restored:
                    x, y, w, h = restored
                    self._log_operation("召回微信窗口", f"位置=({x}, {y}) | 尺寸={w}x{h}")
                    return {
                        "level": "success",
                        "title": "已召回微信",
                        "content": f"已还原到桌面最前端 ({x}, {y})，尺寸 {w}x{h}",
                    }
                return {"level": "warning", "title": "提示", "content": "未检测到处于离屏状态的微信窗口！"}
            self._move_wechat_offscreen(hwnd, rect=rect, is_iconic=is_iconic)
            self._log_operation("隐藏微信至离屏")
            return {
                "level": "success",
                "title": "已隐藏至离屏",
                "content": "微信已移入离屏隐形空间，桌面零占位，后台 AI 依然全速秒回！",
            }
        except Exception as e:
            self._log_operation("切换微信离屏状态失败", str(e))
            return {"level": "error", "title": "错误", "content": f"切换离屏状态失败: {e}"}

    def _resolve_icon_path(self) -> str:
        for base_dir in (WORKSPACE_DIR, RESOURCE_DIR):
            p = os.path.join(base_dir, "wechat_proactive_ai.ico")
            if os.path.exists(p):
                return p
        return ""

    def create_desktop_shortcut(self) -> dict:
        try:
            shortcut_name = (
                "微信AI回复助手.lnk"
                if getattr(sys, "frozen", False)
                else "微信AI回复助手_开发版.lnk"
            )
            exe_path = ""
            if getattr(sys, "frozen", False):
                exe_path = sys.executable
            else:
                for cand in (
                    "微信AI回复助手.exe",
                    "微信AI自动回复.exe",
                    "微信AI回复(开发版).exe",
                    "微信AI控制中心.exe",
                ):
                    p = os.path.join(WORKSPACE_DIR, cand)
                    if os.path.exists(p):
                        exe_path = p
                        break

            ico_path = self._resolve_icon_path()
            if exe_path:
                target = exe_path
                args = ""
                icon = f"{exe_path},0"
            else:
                py_exe = sys.executable
                pyw_exe = re.sub(r"python\.exe$", "pythonw.exe", py_exe, flags=re.IGNORECASE)
                target = pyw_exe if os.path.exists(pyw_exe) else py_exe
                args = f'"{GUI_SCRIPT}"'
                icon = ico_path if ico_path else f"{target},0"

            created_via_com = False
            try:
                import win32com.client

                shell = win32com.client.Dispatch("WScript.Shell")
                desktop = shell.SpecialFolders("Desktop") or os.path.join(
                    os.path.expanduser("~"), "Desktop"
                )
                shortcut_path = os.path.join(desktop, shortcut_name)
                sc = shell.CreateShortcut(shortcut_path)
                sc.TargetPath = target
                sc.Arguments = args
                sc.WorkingDirectory = WORKSPACE_DIR
                sc.IconLocation = icon
                sc.Description = "微信 AI 回复助手"
                sc.Save()
                created_via_com = True
            except Exception:
                pass

            if not created_via_com:
                vbs_args = '"' + args.replace('"', '""') + '"'
                vbs_content = (
                    'Set WshShell = CreateObject("WScript.Shell")\n'
                    'DesktopPath = WshShell.SpecialFolders("Desktop")\n'
                    f'Set oShortcut = WshShell.CreateShortcut(DesktopPath & "\\{shortcut_name}")\n'
                    f'oShortcut.TargetPath = "{target}"\n'
                    f"oShortcut.Arguments = {vbs_args}\n"
                    f'oShortcut.WorkingDirectory = "{WORKSPACE_DIR}"\n'
                    f'oShortcut.IconLocation = "{icon}"\n'
                    'oShortcut.Description = "微信 AI 回复助手"\n'
                    "oShortcut.Save\n"
                )
                tmp_vbs = os.path.join(tempfile.gettempdir(), "_tmp_sc.vbs")
                with open(tmp_vbs, "w", encoding="gbk", errors="ignore") as f:
                    f.write(vbs_content)
                proc = subprocess.run(
                    ["cscript", "//nologo", tmp_vbs],
                    creationflags=subprocess.CREATE_NO_WINDOW,
                    check=False,
                )
                if os.path.exists(tmp_vbs):
                    try:
                        os.remove(tmp_vbs)
                    except Exception:
                        pass
                if proc.returncode != 0:
                    raise RuntimeError(f"cscript 退出码: {proc.returncode}")

            self._log_operation("创建桌面快捷方式", shortcut_name)
            return {"level": "success", "title": "快捷方式已创建", "content": f"已在桌面生成：{shortcut_name}"}
        except Exception as e:
            self._log_operation("创建桌面快捷方式失败", str(e))
            return {"level": "error", "title": "错误", "content": f"创建快捷方式失败: {e}"}

    # ------------------------------------------------------------------
    # Engine config
    # ------------------------------------------------------------------
    def engine_payload(self) -> dict:
        c = self.config_data
        oa = c.get("openai_api") if isinstance(c.get("openai_api"), dict) else {}
        return {
            "api_base": oa.get("api_base") or "https://api.xiaomimimo.com/v1",
            "api_key": oa.get("api_key") or "",
            "model": oa.get("model") or "mimo-v2.6-flash",
            "temperature": _safe_float(oa.get("temperature", 0.7), 0.7, 0.0, 2.0),
            "include_prefix": bool(c.get("include_prefix", False)),
            "reply_prefix": c.get("reply_prefix") or "[AI自动回复] ",
            "reply_delay_seconds": _safe_float(c.get("reply_delay_seconds") or 0.0, 0.0, 0.0, 10.0),
            "check_interval_seconds": _safe_float(c.get("check_interval_seconds") or 0.8, 0.8, 0.3, 5.0),
            "enable_image_vision": bool(c.get("enable_image_vision", True)),
            "enable_voice_to_text": bool(c.get("enable_voice_to_text", False)),
        }

    def save_engine(self, data: dict) -> dict:
        c = self.config_data
        c["ai_engine"] = "openai_api"
        old_oa = dict(c.get("openai_api")) if isinstance(c.get("openai_api"), dict) else {}
        old_oa.update({
            "api_key": str(data.get("api_key") or "").strip(),
            "api_base": str(data.get("api_base") or "").strip(),
            "model": str(data.get("model") or "").strip(),
            "temperature": round(_safe_float(data.get("temperature", 0.7), 0.7, 0.0, 2.0), 2),
        })
        c["openai_api"] = old_oa
        for legacy_k in ("api_key", "api_url", "api_model"):
            c.pop(legacy_k, None)
        c["include_prefix"] = bool(data.get("include_prefix", False))
        c["reply_prefix"] = str(data.get("reply_prefix") or "")
        c["reply_delay_seconds"] = round(
            _safe_float(data.get("reply_delay_seconds", 0.0), 0.0, 0.0, 10.0), 1
        )
        c["check_interval_seconds"] = round(
            _safe_float(data.get("check_interval_seconds", 0.8), 0.8, 0.3, 5.0), 1
        )
        c["enable_image_vision"] = bool(data.get("enable_image_vision", True))
        c["enable_voice_to_text"] = bool(data.get("enable_voice_to_text", False))
        cur_prompt = (c.get("system_prompt") or "") or DEFAULT_PROMPTS[DEFAULT_PRESET_KEY]
        c["system_prompt"] = cur_prompt.strip()
        c.setdefault("default_persona", "默认")
        if not self.save_config():
            raise ValueError("保存配置文件失败")
        self._log_operation(
            "保存配置",
            f"模型={c.get('openai_api', {}).get('model', '')} | "
            f"默认我的档案={c.get('default_persona', '默认')} | "
            f"白名单模式={c.get('whitelist_mode')} | "
            f"图片视觉={c.get('enable_image_vision')}",
        )
        return {"message": "配置已成功写入，后台 AI 守护进程将自动应用最新设置。"}

    # ------------------------------------------------------------------
    # Whitelist / Blacklist
    # ------------------------------------------------------------------
    def lists_payload(self) -> dict:
        c = self.config_data
        return {
            "whitelist_mode": bool(c.get("whitelist_mode", True)),
            "whitelist": [w for w in (c.get("whitelist") or []) if isinstance(w, str)],
            "blacklist": [b for b in (c.get("blacklist") or []) if isinstance(b, str)],
            "target_configs": _normalize_target_configs(c.get("target_configs")),
            "options": self._list_binding_options(),
        }

    def _list_binding_options(self) -> dict:
        my_personas, contact_profiles, custom_replies = [], [], []
        mgr = self._kb_manager()
        if mgr is not None:
            try:
                my_personas = list(mgr.list_self_profiles().keys())
            except Exception:
                my_personas = []
            try:
                contact_profiles = list(mgr.list_contact_profiles().keys())
            except Exception:
                contact_profiles = []
            try:
                rules = mgr.list_custom_replies()
                custom_replies = [
                    {"name": name, "enabled": bool(rule.get("enabled", True))}
                    for name, rule in rules.items()
                ]
            except Exception:
                custom_replies = []
        return {
            "my_personas": my_personas,
            "contact_profiles": contact_profiles,
            "custom_replies": custom_replies,
        }

    def save_whitelist_config(self, payload: dict) -> dict:
        data = payload if isinstance(payload, dict) else {}
        name = str(data.get("name") or "").strip()
        if not name:
            raise ValueError("白名单对象名称不能为空。")
        items = self.config_data.get("whitelist")
        wl = items if isinstance(items, list) else []
        if name not in wl:
            raise ValueError(f"【{name}】不在白名单中，请先添加后再配置。")
        configs = dict(self.config_data.get("target_configs") or {})
        old_entry = configs.get(name) if isinstance(configs.get(name), dict) else {}
        kind = str(data.get("kind") or "").strip()
        if kind not in ("friend", "group"):
            kind = ""
        username = (
            str(data.get("username") or "").strip()
            if "username" in data and data.get("username") is not None
            else str(old_entry.get("username") or "").strip()
        )
        entry = {
            "kind": kind,
            "username": username,
            "my_persona": str(data.get("my_persona") or "").strip(),
            "custom_replies": _clean_name_list(data.get("custom_replies")),
            "member_profiles": _clean_name_list(data.get("member_profiles")),
        }
        configs[name] = entry
        self.config_data["target_configs"] = configs
        if not self.save_config():
            if old_entry:
                configs[name] = old_entry
            else:
                configs.pop(name, None)
            raise ValueError("保存配置失败")
        persona_txt = entry["my_persona"] or "跟随默认"
        rules_txt = "、".join(entry["custom_replies"]) if entry["custom_replies"] else "全部已启用规则"
        members_txt = "、".join(entry["member_profiles"]) if entry["member_profiles"] else "未选择"
        self._log_operation(
            "保存白名单对象配置",
            f"对象={name} | 类型={kind or '未指定'} | 我的档案={persona_txt} | "
            f"预期回复规则={rules_txt} | 群成员档案={members_txt}",
        )
        return self.lists_payload()

    def add_whitelist_target(self, name: str, kind: str = "", username: str = "") -> dict:
        name = str(name or "").strip()
        if not name:
            raise ValueError("好友/群聊名称不能为空。")
        kind = str(kind or "").strip()
        if kind not in ("friend", "group"):
            kind = ""
        username = str(username or "").strip()
        items = self.config_data.get("whitelist")
        if not isinstance(items, list):
            items = []
            self.config_data["whitelist"] = items
        added = name not in items
        if added:
            items.append(name)
        configs = dict(self.config_data.get("target_configs") or {})
        old_entry = configs.get(name) if isinstance(configs.get(name), dict) else {}
        configs[name] = {
            "kind": kind or str(old_entry.get("kind") or ""),
            "username": username or str(old_entry.get("username") or ""),
            "my_persona": str(old_entry.get("my_persona") or ""),
            "custom_replies": _clean_name_list(old_entry.get("custom_replies")),
            "member_profiles": _clean_name_list(old_entry.get("member_profiles")),
        }
        self.config_data["target_configs"] = configs
        if not self.save_config():
            if added and name in items:
                items.remove(name)
            if old_entry:
                configs[name] = old_entry
            else:
                configs.pop(name, None)
            raise ValueError("保存配置失败")
        if added or username:
            type_label = "群聊" if configs[name]["kind"] == "group" else ("好友" if configs[name]["kind"] == "friend" else "对象")
            self._log_operation(
                "新增白名单" + type_label,
                f"{name}" + (f" -> {username}" if username else ""),
            )
        return self.lists_payload()

    def wechat_candidates(self) -> dict:
        """读取本地微信数据库中的好友与群聊列表，供白名单精准添加。"""
        empty = {"friends": [], "groups": [], "error": ""}
        if db_engine is None:
            return {**empty, "error": "微信数据库引擎模块 wechat_db_engine.py 未加载！"}
        try:
            db = db_engine.open_wechat_db(dict(self.config_data))
        except Exception as e:
            return {**empty, "error": f"打开微信数据库失败，请确认 PC 微信已登录并解锁：{e}"}

        self_wxid = str(getattr(db, "wxid", "") or "").strip()
        try:
            nick_map = db.nickname_map() or {}
        except Exception:
            nick_map = {}
        special_users = {
            "filehelper",
            "weixin",
            "newsapp",
            "fmessage",
            "floatbottle",
            "medianote",
            "qmessage",
            "qqmail",
            "tmessage",
            "notifymessage",
            "brandservicesessionholder",
            "brandsessionholder",
            "officialaccounts",
        }

        def _is_friend_user(u: str) -> bool:
            if not u or u.endswith("@chatroom") or u.startswith("gh_") or u in special_users:
                return False
            return True

        friends = []
        seen_users = set()
        seen_names = set()

        def _add_friend(u, display):
            u = str(u or "").strip()
            if not _is_friend_user(u) or u in seen_users:
                return
            nm = str(display or "").strip()
            if not nm or nm == u or nm.startswith("wxid_"):
                return
            key = nm.casefold()
            if key in seen_names:
                return
            seen_users.add(u)
            seen_names.add(key)
            friends.append({"name": nm, "username": u})

        try:
            sessions = db.get_sessions(limit=500) or []
        except Exception:
            sessions = []
        for s in sessions:
            if not isinstance(s, dict):
                continue
            u = str(s.get("username") or "").strip()
            if not u:
                continue
            nm = str(nick_map.get(u) or "").strip()
            if not nm or nm == u:
                try:
                    nm = str(db.get_nickname(u) or "").strip()
                except Exception:
                    nm = ""
            _add_friend(u, nm)
        for u, nm in nick_map.items():
            _add_friend(u, nm)
        friends = friends[:1000]

        groups = []
        try:
            raw_groups = db.get_groups() or []
        except Exception:
            raw_groups = []
        for g in raw_groups:
            if not isinstance(g, dict):
                continue
            u = str(g.get("username") or "").strip()
            nm = str(g.get("name") or "").strip()
            if not u or not nm:
                continue
            owner_wxid = str(g.get("owner") or "").strip()
            members = g.get("members") or []
            owner_name = ""
            for m in members:
                if not isinstance(m, dict):
                    continue
                if m.get("is_owner") or (owner_wxid and str(m.get("username") or "").strip() == owner_wxid):
                    owner_name = str(m.get("remark") or m.get("nick_name") or "").strip()
                    break
            if not owner_name and owner_wxid:
                owner_name = str(nick_map.get(owner_wxid) or "").strip()
            groups.append({
                "name": nm,
                "username": u,
                "owner": owner_name,
                "owner_is_self": bool(owner_wxid and self_wxid and owner_wxid == self_wxid),
                "member_count": int(g.get("member_count") or len(members) or 0),
            })
        groups.sort(key=lambda x: (-int(x.get("member_count") or 0), x.get("name") or ""))
        return {"friends": friends[:1000], "groups": groups[:500], "error": ""}

    def set_whitelist_mode(self, enabled: bool) -> dict:
        old_val = bool(self.config_data.get("whitelist_mode", True))
        new_val = bool(enabled)
        if old_val != new_val:
            self.config_data["whitelist_mode"] = new_val
            if not self.save_config():
                self.config_data["whitelist_mode"] = old_val
                raise ValueError("保存配置失败")
            self._log_operation("切换白名单模式", "开启" if new_val else "关闭")
        return self.lists_payload()

    def add_list_item(self, kind: str, value: str) -> dict:
        key = "whitelist" if kind == "whitelist" else "blacklist"
        val = str(value or "").strip()
        if not val:
            return self.lists_payload()
        items = self.config_data.setdefault(key, [])
        if not isinstance(items, list):
            items = []
            self.config_data[key] = items
        if val not in items:
            items.append(val)
            if not self.save_config():
                items.remove(val)
                raise ValueError("保存配置失败")
            label = "白名单" if key == "whitelist" else "黑名单"
            self._log_operation(f"新增{label}联系人", val)
        return self.lists_payload()

    def remove_list_item(self, kind: str, value: str) -> dict:
        key = "whitelist" if kind == "whitelist" else "blacklist"
        val = str(value or "").strip()
        items = self.config_data.setdefault(key, [])
        if not isinstance(items, list):
            items = []
            self.config_data[key] = items
        if val in items:
            removed_config = None
            configs = self.config_data.get("target_configs")
            if key == "whitelist" and isinstance(configs, dict) and val in configs:
                removed_config = configs.pop(val)
            items.remove(val)
            if not self.save_config():
                items.append(val)
                if removed_config is not None and isinstance(configs, dict):
                    configs[val] = removed_config
                raise ValueError("保存配置失败")
            label = "白名单" if key == "whitelist" else "黑名单"
            self._log_operation(f"删除{label}联系人", val)
        return self.lists_payload()

    # ------------------------------------------------------------------
    # Proactive (主动发起 · 草稿确认制)
    # ------------------------------------------------------------------
    def _proactive_conf(self) -> dict:
        if proactive_engine is None:
            raise ValueError("主动发起引擎模块缺失")
        return proactive_engine.normalize_proactive_config(self.config_data.get("proactive"))

    def _save_proactive_conf(self, conf: dict):
        self.config_data["proactive"] = conf
        if not self.save_config():
            raise ValueError("保存配置失败")

    def proactive_payload(self) -> dict:
        conf = self._proactive_conf()
        snapshot = proactive_engine.load_runtime_snapshot()
        drafts = [d for d in (snapshot.get("drafts") or []) if isinstance(d, dict)]
        drafts.sort(key=lambda d: float(d.get("created_at") or 0), reverse=True)
        states = snapshot.get("states") if isinstance(snapshot.get("states"), dict) else {}
        contacts = []
        for name, plan in (conf.get("contacts") or {}).items():
            item = {"name": name}
            item.update(plan)
            contacts.append(item)
        return {
            "enabled": conf["enabled"],
            "check_interval_seconds": conf["check_interval_seconds"],
            "quiet_hours": conf["quiet_hours"],
            "contacts": contacts,
            "drafts": drafts[:30],
            "states": states,
            "whitelist": [w for w in (self.config_data.get("whitelist") or []) if isinstance(w, str)],
            "stages": list(proactive_engine.STAGES),
            "stage_goals": dict(proactive_engine.STAGE_GOALS),
            "defaults": dict(proactive_engine.DEFAULT_CONTACT_PLAN),
        }

    def save_proactive_settings(self, enabled, quiet_hours) -> dict:
        conf = self._proactive_conf()
        if enabled is not None:
            conf["enabled"] = bool(enabled)
        if quiet_hours is not None:
            conf["quiet_hours"] = proactive_engine.normalize_proactive_config(
                {"quiet_hours": quiet_hours}
            )["quiet_hours"]
        self._save_proactive_conf(conf)
        self._log_operation(
            "保存主动发起设置",
            f"总开关={'开' if conf['enabled'] else '关'} | "
            f"免打扰={conf['quiet_hours'][0]}~{conf['quiet_hours'][1]}",
        )
        return self.proactive_payload()

    def save_proactive_contact(self, name: str, plan: dict) -> dict:
        name = str(name or "").strip()
        if not name:
            raise ValueError("联系人备注名不能为空")
        conf = self._proactive_conf()
        contacts = dict(conf.get("contacts") or {})
        merged = dict(contacts.get(name) or {})
        if isinstance(plan, dict):
            for key in proactive_engine.DEFAULT_CONTACT_PLAN:
                if key in plan and plan[key] is not None:
                    merged[key] = plan[key]
        normalized = proactive_engine.normalize_contact_plan(merged)
        contacts[name] = normalized
        conf["contacts"] = contacts
        self._save_proactive_conf(conf)
        self._log_operation(
            "保存主动发起联系人",
            f"联系人={name} | 阶段={normalized['stage']} | 每日上限={normalized['daily_max']} | "
            f"最短间隔={normalized['min_gap_hours']}h",
        )
        return self.proactive_payload()

    def delete_proactive_contact(self, name: str) -> dict:
        name = str(name or "").strip()
        conf = self._proactive_conf()
        contacts = dict(conf.get("contacts") or {})
        if name in contacts:
            contacts.pop(name)
            conf["contacts"] = contacts
            self._save_proactive_conf(conf)
            self._log_operation("删除主动发起联系人", name)
        return self.proactive_payload()

    def proactive_draft_action(self, draft_id: str, action: str, text: str = "") -> dict:
        draft_id = str(draft_id or "").strip()
        action = str(action or "").strip()
        if action not in ("approve", "reject"):
            raise ValueError("不支持的操作")
        drafts = proactive_engine.load_drafts()
        draft = next(
            (d for d in drafts if isinstance(d, dict) and d.get("id") == draft_id), None
        )
        if draft is None:
            raise ValueError("草稿不存在或已被处理")
        if draft.get("status") != "pending":
            label = {
                "sending": "发送中",
                "sent": "已发送",
                "rejected": "已跳过",
                "expired": "已作废",
                "failed": "发送失败",
            }.get(str(draft.get("status")), str(draft.get("status")))
            raise ValueError(f"该草稿已是「{label}」状态，无法再次操作")
        cmd = {"action": action, "draft_id": draft_id}
        if action == "approve":
            raw_text = str(text or "").strip() or str(draft.get("text") or "")
            final_text = proactive_engine.clean_draft_message(raw_text)
            if not final_text:
                raise ValueError("发送内容不能为空")
            cmd["text"] = final_text
        proactive_engine.write_command(cmd)
        self._log_operation(
            "主动发起·草稿操作",
            f"联系人={draft.get('contact')} | 操作={'确认发送' if action == 'approve' else '跳过'}",
        )
        message = (
            "已提交给后台守护进程发送，几秒后刷新可看到结果"
            if action == "approve"
            else "已跳过该草稿"
        )
        return {"message": message, "payload": self.proactive_payload()}

    def trigger_proactive_generate(self, contact: str) -> dict:
        name = str(contact or "").strip()
        conf = self._proactive_conf()
        if name not in (conf.get("contacts") or {}):
            raise ValueError("该联系人尚未配置主动发起计划")
        now = time.time()
        drafts = proactive_engine.load_drafts()
        if any(
            isinstance(d, dict)
            and d.get("contact") == name
            and d.get("status") == "pending"
            and (now - float(d.get("created_at") or 0)) <= proactive_engine.DRAFT_TTL_SECONDS
            for d in drafts
        ):
            raise ValueError("该联系人已有待确认草稿，请先处理")
        proactive_engine.write_command({"action": "generate", "contact": name})
        self._log_operation("主动发起·立即生成草稿", f"联系人={name}")
        return {"message": "已通知后台生成草稿（需守护进程正在运行），请稍候刷新查看"}

    # ------------------------------------------------------------------
    # Profiles (my persona / contact profiles via knowledge base)
    # ------------------------------------------------------------------
    def _kb_manager(self):
        if kb_engine is None:
            return None
        try:
            return kb_engine.get_manager()
        except Exception:
            return None

    def _available_local_skills(self) -> list[str]:
        if skills_engine is None:
            return []
        try:
            return skills_engine.list_builtin_skills()
        except Exception:
            return []

    def _migrate_legacy_profiles_to_kb(self):
        mgr = self._kb_manager()
        if mgr is None:
            return
        cfg = self.config_data
        changed = False
        try:
            self_profiles = mgr.list_self_profiles()
        except Exception as e:
            self._log_operation("读取我的档案失败", str(e))
            return
        if not self_profiles:
            prompt = (cfg.get("system_prompt") or DEFAULT_PROMPTS[DEFAULT_PRESET_KEY]).strip()
            default_name = str(cfg.get("default_persona") or "默认").strip() or "默认"
            try:
                mgr.upsert_self_profile(default_name, {"prompt": prompt, "basic_info": "", "cautions": ""})
                self_profiles = {default_name: {"prompt": prompt, "basic_info": "", "cautions": ""}}
                changed = True
            except Exception as e:
                self._log_operation("初始化我的档案失败", str(e))
        default_name = str(cfg.get("default_persona") or "默认").strip() or "默认"
        if self_profiles and default_name not in self_profiles:
            default_name = next(iter(self_profiles.keys()))
            cfg["default_persona"] = default_name
            changed = True
        if str(cfg.get("default_persona") or "").strip() != default_name:
            cfg["default_persona"] = default_name
            changed = True
        if default_name in self_profiles:
            prompt = str(self_profiles[default_name].get("prompt") or "").strip()
            if prompt and cfg.get("system_prompt") != prompt:
                cfg["system_prompt"] = prompt
                changed = True

        legacy_p = cfg.get("friend_personas") if isinstance(cfg.get("friend_personas"), dict) else {}
        legacy_s = {}
        if skills_engine is not None:
            try:
                legacy_s = skills_engine.sanitize_friend_skills(cfg.get("friend_skills"))
            except Exception:
                legacy_s = {}
        try:
            existing_contacts = mgr.list_contact_profiles()
        except Exception as e:
            self._log_operation("读取联系人档案失败", str(e))
            existing_contacts = {}
        for key in list(dict.fromkeys(list(legacy_p.keys()) + list(legacy_s.keys()))):
            contact = str(key or "").strip()
            if not contact or contact in existing_contacts:
                continue
            profile = {
                "my_persona": "",
                "persona": str(legacy_p.get(key) or "").strip(),
                "basic_info": "",
                "cautions": "",
                "events": [],
                "skills": list(legacy_s.get(key) or []),
            }
            if profile["persona"] or profile["skills"]:
                try:
                    mgr.upsert_contact_profile(contact, profile)
                except Exception as e:
                    self._log_operation("迁移联系人档案失败", f"联系人={contact} | {e}")
        old_analyze_prefix = "你是微信聊天风格分析师"
        for p_key, p_default in (
            ("chat_analyze_prompt", DEFAULT_CHAT_ANALYZE_PROMPT),
            ("chat_analyze_chunk_prompt", DEFAULT_CHAT_ANALYZE_CHUNK_PROMPT),
            ("chat_analyze_merge_prompt", DEFAULT_CHAT_ANALYZE_MERGE_PROMPT),
        ):
            if str(cfg.get(p_key) or "").strip().startswith(old_analyze_prefix):
                cfg[p_key] = p_default
                changed = True
        for legacy_key in ("friend_personas", "friend_skills", "prompt_preset", "custom_prompt"):
            if legacy_key in cfg:
                cfg.pop(legacy_key, None)
                changed = True
        if changed:
            try:
                self.save_config()
            except Exception:
                pass

    def profiles_payload(self) -> dict:
        mgr = self._kb_manager()
        self_profiles = {}
        contact_profiles = {}
        if mgr is not None:
            try:
                self_profiles = mgr.list_self_profiles()
            except Exception as e:
                self._log_operation("读取我的档案失败", str(e))
            try:
                contact_profiles = mgr.list_contact_profiles()
            except Exception as e:
                self._log_operation("读取联系人档案失败", str(e))
        default_name = str(self.config_data.get("default_persona") or "默认").strip() or "默认"
        return {
            "self_profiles": self_profiles,
            "contact_profiles": contact_profiles,
            "default_persona": default_name,
            "whitelist": list(self.config_data.get("whitelist") or []),
            "self_templates": DEFAULT_PROMPTS,
            "contact_templates": PERSONA_QUICK_TEMPLATES,
            "available_skills": self._available_local_skills(),
        }

    def upsert_self_profile(self, name: str, profile: dict) -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块未加载，无法保存我的档案。")
        name = str(name or "").strip()
        if not name:
            raise ValueError("请填写档案名称（如：默认、职场中）。")
        prof = {
            "prompt": str((profile or {}).get("prompt") or "").strip(),
            "basic_info": str((profile or {}).get("basic_info") or "").strip(),
            "cautions": str((profile or {}).get("cautions") or "").strip(),
        }
        if not prof["prompt"]:
            raise ValueError("请填写该场景下我的角色/人设 Prompt。")
        existing = mgr.list_self_profiles()
        existed = any(k.strip().lower() == name.lower() for k in existing)
        mgr.upsert_self_profile(name, prof)
        default_name = str(self.config_data.get("default_persona") or "默认").strip() or "默认"
        if not existing:
            self.config_data["default_persona"] = name
            self.config_data["system_prompt"] = prof["prompt"]
            self.save_config()
        elif existed and name.lower() == default_name.lower():
            self.config_data["system_prompt"] = prof["prompt"]
            self.save_config()
        self._log_operation("编辑我的档案" if existed else "新增我的档案", f"档案={name}")
        verb = "已更新" if existed else "已保存并归档到知识库"
        content = f"【{name}】已同步更新到知识库。" if existed else f"我的档案【{name}】已写入知识库。"
        return {"message": content, "title": verb}

    def delete_self_profile(self, name: str) -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块未加载。")
        name = str(name or "").strip()
        default_name = str(self.config_data.get("default_persona") or "默认").strip() or "默认"
        if name.lower() == default_name.lower():
            raise ValueError("默认我的档案不能删除，请先把其他档案设为默认。")
        contacts = mgr.list_contact_profiles()
        bound = [c for c, prof in contacts.items() if str(prof.get("my_persona") or "").strip() == name]
        for contact in bound:
            prof = dict(contacts[contact])
            prof["my_persona"] = ""
            mgr.upsert_contact_profile(contact, prof)
        mgr.delete_self_profile(name)
        self._log_operation("删除我的档案", f"档案={name}")
        return {"message": f"我的档案【{name}】已从知识库移除。", "affected": bound}

    def set_default_self_profile(self, name: str) -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块未加载。")
        name = str(name or "").strip()
        profile = mgr.get_self_profile(name) or {}
        self.config_data["default_persona"] = name
        self.config_data["system_prompt"] = str(profile.get("prompt") or "").strip()
        if not self.save_config():
            raise ValueError("保存配置失败")
        self._log_operation("切换默认我的档案", name)
        return {"message": f"默认我的档案已切换为【{name}】，未绑定联系人的聊天将使用该档案。"}

    def upsert_contact_profile(self, contact: str, profile: dict) -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块未加载，无法保存联系人档案。")
        contact = str(contact or "").strip()
        if not contact:
            raise ValueError("请填写联系人/群聊备注名（需与微信列表一致）。")
        p = profile or {}
        if chat_prompt_builder is not None:
            # 档案正文为 Markdown 文档（content）；同时兼容旧版结构化字段的写入
            clean = chat_prompt_builder.sanitize_contact_profile(p)
        else:
            clean = {
                "content": str(p.get("content") or "").strip(),
                "my_persona": str(p.get("my_persona") or "").strip(),
                "skills": [],
            }
            for s in p.get("skills") or []:
                nm = str(s or "").strip()
                if nm and nm not in clean["skills"]:
                    clean["skills"].append(nm)
        skills = []
        for s in clean.get("skills") or []:
            nm = str(s or "").strip()
            if nm and nm not in skills:
                skills.append(nm)
        clean["skills"] = skills
        if not any([clean.get("my_persona"), clean.get("content"), clean.get("skills")]):
            raise ValueError("请至少填写档案内容或绑定一项内容，避免创建空档案。")
        existed = mgr.get_contact_profile(contact) is not None
        mgr.upsert_contact_profile(contact, clean)
        self._log_operation(
            "编辑联系人档案" if existed else "新增联系人档案",
            f"联系人={contact} | 正文={len(clean.get('content') or '')}字",
        )
        return {"message": f"联系人档案【{contact}】已写入知识库。"}

    def delete_contact_profile(self, contact: str) -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块未加载。")
        contact = str(contact or "").strip()
        mgr.delete_contact_profile(contact)
        self._log_operation("删除联系人档案", f"联系人={contact}")
        return {"message": f"已移除【{contact}】的联系人档案。"}

    # ------------------------------------------------------------------
    # Custom reply rules (Markdown expected-output rules via knowledge base)
    # ------------------------------------------------------------------
    def custom_replies_payload(self) -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        raw_rules = mgr.list_custom_replies()
        rules = []
        for name, r in raw_rules.items():
            content = str(r.get("content") or "")
            if chat_prompt_builder is not None:
                parsed = chat_prompt_builder.parse_custom_reply({"content": content})
                keywords = list(parsed.get("keywords") or [])
                always = bool(parsed.get("always", len(keywords) == 0))
            else:
                keywords = []
                always = True
            rules.append({
                "id": str(r.get("id") or ""),
                "name": name,
                "content": content,
                "enabled": bool(r.get("enabled", True)),
                "keywords": keywords,
                "always": always,
                "char_count": len(content),
                "updated_at": str(r.get("updated_at") or ""),
            })
        templates = (
            dict(chat_prompt_builder.CUSTOM_REPLY_TEMPLATES)
            if chat_prompt_builder is not None
            else {}
        )
        return {"rules": rules, "templates": templates}

    def upsert_custom_reply(self, name: str, content: str, enabled: bool = True) -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块未加载，无法保存自定义回复规则。")
        name = str(name or "").strip()
        if not name:
            raise ValueError("请填写规则名称（如：工作沟通、临时邀约）。")
        text = str(content or "").replace("\r\n", "\n").replace("\r", "\n").strip()
        if not text:
            raise ValueError("请填写规则 Markdown 内容（至少包含预期回复要求）。")
        existed = mgr.get_custom_reply(name) is not None
        mgr.upsert_custom_reply(name, {"content": text, "enabled": bool(enabled)})
        self._log_operation(
            "编辑自定义回复规则" if existed else "新增自定义回复规则",
            f"规则={name} | 字数={len(text)} | 启用={bool(enabled)}",
        )
        verb = "已更新" if existed else "已保存"
        return {"message": f"自定义回复规则【{name}】已归档到知识库。", "title": verb}

    def delete_custom_reply(self, name: str) -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块未加载。")
        name = str(name or "").strip()
        if not name:
            raise ValueError("规则名称不能为空。")
        if not mgr.delete_custom_reply(name):
            raise ValueError(f"未找到自定义回复规则【{name}】。")
        self._log_operation("删除自定义回复规则", f"规则={name}")
        return {"message": f"已删除自定义回复规则【{name}】。"}

    def toggle_custom_reply(self, name: str, enabled: bool) -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块未加载。")
        name = str(name or "").strip()
        if not name:
            raise ValueError("规则名称不能为空。")
        new_state = mgr.set_custom_reply_enabled(name, bool(enabled))
        if new_state is None:
            raise ValueError(f"未找到自定义回复规则【{name}】。")
        self._log_operation(
            "启用自定义回复规则" if new_state else "停用自定义回复规则",
            f"规则={name}",
        )
        return {
            "message": f"规则【{name}】已{'启用' if new_state else '停用'}。",
            "enabled": bool(new_state),
        }

    def preview_custom_reply(self, message: str, sender: str = "", history: str = "") -> dict:
        mgr = self._kb_manager()
        if mgr is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        if chat_prompt_builder is None:
            raise ValueError("chat_prompt_builder 模块未加载！")
        msg = str(message or "").strip()
        if not msg:
            raise ValueError("请输入用来测试匹配的消息内容。")
        rules = mgr.list_custom_replies()
        target_conf = chat_prompt_builder.lookup_target_config(self.config_data, sender)
        block, meta = chat_prompt_builder.build_custom_reply_prompt(
            rules, msg, sender=sender, chat_history_text=history, target_config=target_conf
        )
        return {
            "matched": meta.get("matched", []),
            "block": block,
            "bound_only": bool(meta.get("bound_only")),
        }

    # ------------------------------------------------------------------
    # AI chat analysis
    # ------------------------------------------------------------------
    def _analyze_state(self, **updates) -> dict:
        with self._chat_analyze_lock:
            self._chat_analyze_state.update(updates)
            return dict(self._chat_analyze_state)

    def _analyze_resume_info(self) -> dict:
        cp = _load_analyze_checkpoint()
        identity = cp.get("identity") if isinstance(cp.get("identity"), dict) else {}
        chunk_slots = cp.get("chunks") if isinstance(cp.get("chunks"), list) else []
        merge_slots = cp.get("merged_parts") if isinstance(cp.get("merged_parts"), list) else []
        done = sum(1 for c in chunk_slots if isinstance(c, dict) and c.get("summary"))
        merge_done = sum(1 for c in merge_slots if isinstance(c, dict) and c.get("summary"))
        return {
            "available": done > 0 or merge_done > 0,
            "friend": str(identity.get("friend") or ""),
            "done": done,
            "total": len(chunk_slots),
            "merge_done": merge_done,
        }

    def analyze_payload(self) -> dict:
        c = self.config_data
        range_key = str(c.get("chat_analyze_time_range") or "1y")
        if db_engine is not None:
            try:
                range_key = db_engine.normalize_chat_analyze_range(range_key)
            except Exception:
                pass
        if range_key not in dict(CHAT_ANALYZE_RANGES):
            range_key = "1y"
        with self._chat_analyze_lock:
            state = dict(self._chat_analyze_state)
        self._chat_analyze_busy = bool(state.get("busy"))
        return {
            "prompt": str(c.get("chat_analyze_prompt") or "").strip() or DEFAULT_CHAT_ANALYZE_PROMPT,
            "time_range": range_key,
            "default_prompt": DEFAULT_CHAT_ANALYZE_PROMPT,
            "ranges": [{"key": k, "label": v} for k, v in CHAT_ANALYZE_RANGES],
            "whitelist": [w for w in (c.get("whitelist") or []) if isinstance(w, str)],
            "busy": state.get("busy", False),
            "status_text": state.get("message", ""),
            "status": state.get("status", ""),
            "friend": state.get("friend", ""),
            "resume": self._analyze_resume_info(),
            "batch_busy": bool(self._chat_batch_busy),
        }

    def analyze_status(self) -> dict:
        with self._chat_analyze_lock:
            return dict(self._chat_analyze_state)

    # ------------------------------------------------------------------
    # AI chat analysis (batch)
    # ------------------------------------------------------------------
    def _initial_batch_state(self) -> dict:
        state = {
            "busy": False,
            "total": 0,
            "done": 0,
            "ok": 0,
            "failed": 0,
            "current": "",
            "started_at": 0,
            "finished_at": 0,
            "message": "",
            "stall_threshold": int(BATCH_STALL_THRESHOLD_SECONDS),
            "items": [],
            "stall_log": [],
        }
        report = _load_batch_report()
        if isinstance(report, dict) and isinstance(report.get("items"), list):
            items = []
            for raw in report.get("items") or []:
                if not isinstance(raw, dict):
                    continue
                it = dict(raw)
                if it.get("status") in ("pending", "running"):
                    it["status"] = "interrupted"
                    it["stage"] = "已中断"
                    it["message"] = (str(it.get("message") or "") + "（上次批量解析未完成）").strip()
                it["history"] = list(it.get("history") or [])
                it["stalls"] = list(it.get("stalls") or [])
                items.append(it)
            if items:
                state.update(
                    {
                        "total": len(items),
                        "done": sum(
                            1
                            for it in items
                            if it.get("status") in ("ok", "error", "interrupted", "skipped")
                        ),
                        "ok": sum(1 for it in items if it.get("status") == "ok"),
                        "failed": sum(1 for it in items if it.get("status") == "error"),
                        "started_at": report.get("started_at", 0),
                        "finished_at": report.get("finished_at", 0),
                        "message": report.get("message", ""),
                        "items": items,
                        "stall_log": list(report.get("stall_log") or []),
                    }
                )
        return state

    def analyze_batch_status(self) -> dict:
        with self._chat_batch_lock:
            st = self._chat_batch_state
            items = []
            for it in st.get("items") or []:
                d = dict(it)
                d["history"] = [dict(h) for h in (it.get("history") or []) if isinstance(h, dict)]
                d["stalls"] = [dict(s) for s in (it.get("stalls") or []) if isinstance(s, dict)]
                items.append(d)
            return {
                "busy": bool(st.get("busy")),
                "total": st.get("total", 0),
                "done": st.get("done", 0),
                "ok": st.get("ok", 0),
                "failed": st.get("failed", 0),
                "current": st.get("current", ""),
                "started_at": st.get("started_at", 0),
                "finished_at": st.get("finished_at", 0),
                "message": st.get("message", ""),
                "stall_threshold": st.get("stall_threshold", int(BATCH_STALL_THRESHOLD_SECONDS)),
                "items": items,
                "stall_log": [dict(x) for x in (st.get("stall_log") or []) if isinstance(x, dict)],
            }

    def _batch_save_report(self) -> None:
        _save_batch_report(self.analyze_batch_status())

    def start_batch_analyze(self, friends, range_key: str, prompt: str) -> dict:
        if isinstance(friends, str):
            raw = re.split(r"[\n,，、;；]+", friends)
        else:
            raw = list(friends or [])
        seen = set()
        targets: list[str] = []
        for f in raw:
            name = str(f or "").strip()
            if name and name not in seen:
                seen.add(name)
                targets.append(name)
        if not targets:
            raise ValueError("请至少选择或填写一个要解析的好友/群聊！")
        if kb_engine is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        with self._chat_analyze_lock:
            if self._chat_analyze_busy:
                raise ValueError("正在解析聊天记录中，请稍候...")
        with self._chat_batch_lock:
            if self._chat_batch_busy:
                raise ValueError("正在批量解析中，请等待当前批次完成。")
        prompt = str(prompt or "").strip() or DEFAULT_CHAT_ANALYZE_PROMPT
        if range_key not in dict(CHAT_ANALYZE_RANGES):
            range_key = "1y"
        if db_engine is not None:
            try:
                range_key = db_engine.normalize_chat_analyze_range(range_key)
            except Exception:
                pass
        c = self.config_data
        oa = c.get("openai_api") if isinstance(c.get("openai_api"), dict) else {}
        if not str(oa.get("api_key") or "").strip():
            raise ValueError("请先在【AI 引擎】中配置有效的 API Key！")
        c["chat_analyze_prompt"] = prompt
        c["chat_analyze_time_range"] = range_key
        self.save_config()
        now = time.time()
        items = [
            {
                "friend": name,
                "status": "pending",
                "stage": "排队中",
                "message": "等待解析",
                "error": "",
                "elapsed": 0.0,
                "started_at": 0,
                "updated_at": 0,
                "finished_at": 0,
                "history": [],
                "stalls": [],
            }
            for name in targets
        ]
        with self._chat_batch_lock:
            self._chat_batch_busy = True
            self._chat_batch_state = {
                "busy": True,
                "total": len(targets),
                "done": 0,
                "ok": 0,
                "failed": 0,
                "current": "",
                "started_at": now,
                "finished_at": 0,
                "message": f"🚀 已开始批量解析，共 {len(targets)} 位好友/群聊，按顺序逐个处理...",
                "stall_threshold": int(BATCH_STALL_THRESHOLD_SECONDS),
                "items": items,
                "stall_log": [],
            }
        self._batch_save_report()
        range_label = dict(CHAT_ANALYZE_RANGES).get(range_key, range_key)
        self._log_operation(
            "开始批量解析聊天记录",
            f"共 {len(targets)} 位 | 时间范围={range_label} | 对象={', '.join(targets)}",
        )
        threading.Thread(
            target=self._batch_analyze_worker,
            args=(targets, range_key, prompt),
            daemon=True,
        ).start()
        return {"ok": True, "total": len(targets)}

    def _batch_analyze_worker(self, targets: list[str], range_key: str, prompt: str) -> None:
        threshold = float(BATCH_STALL_THRESHOLD_SECONDS)
        try:
            for idx, friend in enumerate(targets):
                now = time.time()
                with self._chat_batch_lock:
                    item = self._chat_batch_state["items"][idx]
                    item.update(
                        {
                            "status": "running",
                            "stage": "准备中",
                            "message": f"开始解析【{friend}】...",
                            "started_at": now,
                            "updated_at": now,
                        }
                    )
                    item["history"].append(
                        {"at": now, "stage": "准备中", "message": f"开始解析【{friend}】"}
                    )
                    self._chat_batch_state["current"] = friend
                    self._chat_batch_state["message"] = f"⏳ 正在批量解析：{friend}（{idx + 1}/{len(targets)}）"
                self._batch_save_report()
                try:
                    self.start_chat_analyze(friend, range_key, prompt, from_batch=True)
                except Exception as e:
                    now = time.time()
                    with self._chat_batch_lock:
                        item = self._chat_batch_state["items"][idx]
                        item.update(
                            {
                                "status": "error",
                                "stage": "启动失败",
                                "message": str(e),
                                "error": str(e),
                                "finished_at": now,
                                "updated_at": now,
                                "elapsed": round(now - item.get("started_at", now), 1),
                            }
                        )
                        item["history"].append({"at": now, "stage": "启动失败", "message": str(e)})
                        self._chat_batch_state["failed"] += 1
                        self._chat_batch_state["done"] += 1
                    self._batch_save_report()
                    self._log_operation("批量解析·单项启动失败", f"好友/群聊={friend} | 错误={e}")
                    continue

                last_stage = ""
                last_msg = ""
                last_progress_at = time.time()
                stall_marked = False
                while True:
                    time.sleep(0.4)
                    st = self.analyze_status()
                    busy_now = bool(st.get("busy"))
                    msg = str(st.get("message") or "")
                    stage = _classify_analyze_stage(msg)
                    now = time.time()
                    changed = (msg != last_msg) or (stage != last_stage)
                    if changed:
                        last_progress_at = now
                        stall_marked = False
                    stage_changed = stage != last_stage
                    stall_rec = None
                    with self._chat_batch_lock:
                        item = self._chat_batch_state["items"][idx]
                        item["stage"] = stage
                        item["message"] = msg or item.get("message", "")
                        item["updated_at"] = now
                        item["elapsed"] = round(now - item.get("started_at", now), 1)
                        if stage_changed:
                            item["history"].append({"at": now, "stage": stage, "message": msg})
                            if len(item["history"]) > 200:
                                del item["history"][:-200]
                        stalled_for = round(now - last_progress_at, 1)
                        if busy_now and not stall_marked and stalled_for >= threshold:
                            stall_marked = True
                            stall_rec = {
                                "at": now,
                                "friend": friend,
                                "stage": stage,
                                "message": msg,
                                "seconds": stalled_for,
                                "elapsed": item["elapsed"],
                            }
                            item["stalls"].append(stall_rec)
                            self._chat_batch_state["stall_log"].append(stall_rec)
                        if busy_now:
                            self._chat_batch_state["message"] = (
                                f"⏳ 正在批量解析：{friend}（{idx + 1}/{len(targets)}）"
                            )
                    last_stage = stage
                    last_msg = msg
                    if stall_rec is not None:
                        self._log_operation(
                            "批量解析·阶段停留过久",
                            f"好友/群聊={friend} | 阶段={stage} | 已停留={stall_rec['seconds']}秒 | "
                            f"当前提示={msg}",
                        )
                        self._batch_save_report()
                    if not busy_now:
                        break

                final = self.analyze_status()
                ok = str(final.get("status") or "") == "ok"
                final_msg = str(final.get("message") or "")
                now = time.time()
                with self._chat_batch_lock:
                    item = self._chat_batch_state["items"][idx]
                    item.update(
                        {
                            "status": "ok" if ok else "error",
                            "stage": "完成" if ok else "失败",
                            "message": final_msg,
                            "error": "" if ok else final_msg,
                            "finished_at": now,
                            "updated_at": now,
                            "elapsed": round(now - item.get("started_at", now), 1),
                        }
                    )
                    item["history"].append(
                        {"at": now, "stage": "完成" if ok else "失败", "message": final_msg}
                    )
                    if ok:
                        self._chat_batch_state["ok"] += 1
                    else:
                        self._chat_batch_state["failed"] += 1
                    self._chat_batch_state["done"] += 1
                self._batch_save_report()
        except Exception as e:
            self._log_operation("批量解析异常终止", str(e))
            with self._chat_batch_lock:
                self._chat_batch_state["message"] = f"批量解析异常终止：{e}"
        finally:
            now = time.time()
            with self._chat_batch_lock:
                st = self._chat_batch_state
                st["busy"] = False
                st["finished_at"] = now
                st["current"] = ""
                for it in st.get("items") or []:
                    if it.get("status") == "pending":
                        it["status"] = "skipped"
                        it["stage"] = "未执行"
                        it["message"] = "前序异常终止，未执行"
                ok_n = st.get("ok", 0)
                fail_n = st.get("failed", 0)
                total_n = st.get("total", 0)
                st["message"] = f"批量解析完成：成功 {ok_n} 位，失败 {fail_n} 位，共 {total_n} 位"
                self._chat_batch_busy = False
            self._batch_save_report()
            self._log_operation(
                "批量解析完成",
                f"成功={ok_n} | 失败={fail_n} | 总数={total_n}",
            )

    def start_chat_analyze(self, friend: str, range_key: str, prompt: str, from_batch: bool = False) -> dict:
        friend = str(friend or "").strip()
        if not friend:
            raise ValueError("请先填写要解析的好友备注名！")
        if kb_engine is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        if not from_batch:
            with self._chat_batch_lock:
                if self._chat_batch_busy:
                    raise ValueError("正在批量解析中，请等待当前批次完成或稍后再试。")
        with self._chat_analyze_lock:
            if self._chat_analyze_busy:
                raise ValueError("正在解析聊天记录中，请稍候...")
        prompt = str(prompt or "").strip() or DEFAULT_CHAT_ANALYZE_PROMPT
        if range_key not in dict(CHAT_ANALYZE_RANGES):
            range_key = "1y"
        if db_engine is not None:
            try:
                range_key = db_engine.normalize_chat_analyze_range(range_key)
            except Exception:
                pass
        c = self.config_data
        c["chat_analyze_prompt"] = prompt
        c["chat_analyze_time_range"] = range_key
        self.save_config()
        oa = c.get("openai_api") if isinstance(c.get("openai_api"), dict) else {}
        api_key = str(oa.get("api_key") or "").strip()
        api_base = str(oa.get("api_base") or "https://api.xiaomimimo.com/v1").strip().rstrip("/")
        model = oa.get("model") or "mimo-v2.6-flash"
        temperature = _safe_float(oa.get("temperature", 0.7), 0.7, 0.0, 2.0)
        if not api_key:
            raise ValueError("请先在【AI 引擎】中配置有效的 API Key！")
        range_label = dict(CHAT_ANALYZE_RANGES).get(range_key, range_key)
        chunk_chars = _safe_int(c.get("chat_analyze_chunk_chars", 12000), 12000, 2000, 60000)
        max_chunks = _safe_int(c.get("chat_analyze_max_chunks", 40), 40, 1, 200)
        max_messages = _safe_int(c.get("chat_analyze_max_messages", 50000), 50000, 100, 200000)
        chunk_prompt_tpl = (
            str(c.get("chat_analyze_chunk_prompt") or "").strip() or DEFAULT_CHAT_ANALYZE_CHUNK_PROMPT
        )
        merge_prompt_tpl = (
            str(c.get("chat_analyze_merge_prompt") or "").strip() or DEFAULT_CHAT_ANALYZE_MERGE_PROMPT
        )
        cfg_snapshot = {
            "wechat_data_dir": c.get("wechat_data_dir", ""),
            "wechat_account": c.get("wechat_account", ""),
        }
        try:
            existing_profile = kb_engine.get_manager().get_contact_profile(friend) or {}
        except Exception:
            existing_profile = {}
        existing_ai_view = {
            k: existing_profile.get(k, [] if k == "events" else "")
            for k in ("persona", "basic_info", "cautions", "events")
        }
        existing_profile_json = json.dumps(existing_ai_view, ensure_ascii=False, indent=2)
        has_existing_profile = bool(
            existing_ai_view.get("persona")
            or existing_ai_view.get("basic_info")
            or existing_ai_view.get("cautions")
            or existing_ai_view.get("events")
        )
        self._log_operation(
            "开始解析聊天记录",
            f"好友/群聊={friend} | 时间范围={range_label} | 模型={model} | "
            f"分段上限={chunk_chars}字/段 | 最大分段={max_chunks} | 最大消息数={max_messages}",
        )
        with self._chat_analyze_lock:
            self._chat_analyze_busy = True
            self._chat_analyze_state = {
                "busy": True,
                "status": "",
                "friend": friend,
                "message": f"📖 正在读取【{friend}】{range_label}的聊天记录并交由 AI 分析，请稍候...",
            }
        url = api_base if api_base.endswith("/chat/completions") else f"{api_base}/chat/completions"
        headers = {
            "Authorization": f"Bearer {api_key}",
            "Content-Type": "application/json",
        }
        existing_block = (
            f"现有联系人档案（含用户手工微调，请完整保留并合并补全）：\n{existing_profile_json}\n"
            if has_existing_profile
            else "现有联系人档案：暂无\n"
        )

        def _finish(status: str, message: str):
            with self._chat_analyze_lock:
                self._chat_analyze_busy = False
                self._chat_analyze_state.update({"busy": False, "status": status, "message": message})

        def worker():
            try:
                import wechat_db_engine as db_engine_local

                try:
                    db = db_engine_local.open_wechat_db(cfg_snapshot)
                except Exception as db_err:
                    raise RuntimeError(f"打开微信数据库失败，请确认 PC 微信已登录并解锁：{db_err}")
                target = db_engine_local.resolve_contact_target(db, friend)
                lines, stats = db_engine_local.collect_chat_lines_by_range(
                    db,
                    target,
                    range_key=range_key,
                    max_messages=max_messages,
                )
                if not lines:
                    raise ValueError(
                        f"未读取到【{friend}】在{range_label}内的聊天记录，"
                        "可能尚未同步到本地数据库或该时间段无消息。"
                    )
                transcript = "\n".join(lines)
                since_str = time.strftime("%Y-%m-%d", time.localtime(stats["since_ts"]))
                until_str = time.strftime("%Y-%m-%d", time.localtime(stats["until_ts"]))
                self._log_operation(
                    "聊天记录解析·数据库读取完成",
                    f"好友/群聊={friend} | 范围={range_label}({since_str}~{until_str}) | "
                    f"目标={target.username} | 有效消息={len(lines)}条 | "
                    f"转录={len(transcript)}字 | 分页={stats.get('pages_read', 0)} | "
                    f"触达消息上限={stats.get('truncated_by_max', False)}",
                )
                sys_prompt = prompt.replace("{friend}", friend)

                def _call_ai(sys_text, user_text, timeout=(15, 180), attempts=2):
                    payload = {
                        "model": model,
                        "messages": [
                            {"role": "system", "content": sys_text},
                            {"role": "user", "content": user_text},
                        ],
                        "temperature": temperature,
                    }
                    last_err = None
                    for attempt in range(1, attempts + 1):
                        try:
                            res = requests.post(url, headers=headers, json=payload, timeout=timeout)
                        except requests.exceptions.RequestException as e:
                            last_err = e
                            if attempt < attempts:
                                self._analyze_state(
                                    message=f"📖 API 请求超时或网络异常，正在自动重试（第 {attempt} 次）..."
                                )
                                time.sleep(3)
                                continue
                            raise RuntimeError(
                                f"API 请求超时或网络异常（已自动重试 {attempts} 次，单次读取超时 {timeout[1]} 秒）：{e}"
                            )
                        if res.status_code in (429, 500, 502, 503, 504) and attempt < attempts:
                            last_err = RuntimeError(f"API 请求失败 (HTTP {res.status_code})")
                            self._analyze_state(
                                message=f"📖 API 返回 HTTP {res.status_code}，正在自动重试（第 {attempt} 次）..."
                            )
                            time.sleep(3)
                            continue
                        if res.status_code != 200:
                            raise RuntimeError(f"API 请求失败 (HTTP {res.status_code}): {res.text[:160]}")
                        raw = res.json()["choices"][0]["message"]["content"] or ""
                        raw = re.sub(r"<think>.*?</think>", "", raw, flags=re.DOTALL | re.IGNORECASE)
                        raw = re.sub(r"<think>.*$", "", raw, flags=re.DOTALL | re.IGNORECASE)
                        raw = "\n".join(
                            re.sub(r"^\s{0,3}#{1,6}\s+", "", ln) for ln in raw.splitlines()
                        ).strip()
                        if not raw:
                            raise ValueError("AI 未返回有效分析内容，请重试。")
                        return raw
                    raise last_err or RuntimeError("AI 请求失败")

                if len(transcript) <= 20000:
                    self._log_operation(
                        "聊天记录解析·调用AI",
                        f"好友/群聊={friend} | 模式=整段直出 | 转录={len(transcript)}字 | 模型={model}",
                    )
                    final_output = _call_ai(
                        sys_prompt,
                        f"好友备注名：{friend}\n{existing_block}聊天记录如下：\n<<<\n{transcript}\n>>>",
                    )
                else:
                    final_output = ""
                    chunks = []
                    cur_lines = []
                    cur_len = 0
                    for line in lines:
                        add = len(line) + 1
                        if cur_lines and cur_len + add > chunk_chars:
                            chunks.append("\n".join(cur_lines))
                            cur_lines = []
                            cur_len = 0
                        cur_lines.append(line)
                        cur_len += add
                    if cur_lines:
                        chunks.append("\n".join(cur_lines))

                    chunks_truncated = False
                    if len(chunks) > max_chunks:
                        chunks = chunks[-max_chunks:]
                        chunks_truncated = True
                    total_chunks = len(chunks)
                    identity = {
                        "friend": friend,
                        "range_key": range_key,
                        "model": str(model),
                        "prompt_hash": _analyze_hash(prompt),
                        "chunk_prompt_hash": _analyze_hash(chunk_prompt_tpl),
                        "merge_prompt_hash": _analyze_hash(merge_prompt_tpl),
                        "chunk_chars": chunk_chars,
                        "max_chunks": max_chunks,
                        "max_messages": max_messages,
                    }
                    cp = _load_analyze_checkpoint()
                    slots = cp.get("chunks") if isinstance(cp.get("chunks"), list) else []
                    if cp.get("identity") != identity or len(slots) != total_chunks:
                        cp = {"identity": identity, "chunks": [None] * total_chunks, "merged_parts": []}
                    else:
                        cp["chunks"] = list(slots)
                        if not isinstance(cp.get("merged_parts"), list):
                            cp["merged_parts"] = []
                    chunks_cp = cp["chunks"]

                    self._log_operation(
                        "聊天记录解析·分段分析开始",
                        f"好友/群聊={friend} | 转录={len(transcript)}字 | "
                        f"分段={total_chunks}批 | 每段上限={chunk_chars}字"
                        + (" | 超出最大分段数已保留最近部分" if chunks_truncated else ""),
                    )
                    reused = sum(
                        1
                        for slot in chunks_cp
                        if isinstance(slot, dict) and slot.get("summary")
                    )
                    if reused > 0:
                        self._analyze_state(
                            message=f"📖 已恢复上次解析进度：{reused}/{total_chunks} 批已完成，继续解析剩余分段..."
                        )
                        self._log_operation(
                            "聊天记录解析·恢复断点",
                            f"好友/群聊={friend} | 已完成={reused}/{total_chunks} 批，将跳过已解析分段",
                        )
                    summaries = []
                    for idx_num, chunk in enumerate(chunks, 1):
                        chunk_hash = _analyze_hash(chunk)
                        slot = chunks_cp[idx_num - 1] if idx_num - 1 < len(chunks_cp) else None
                        if (
                            isinstance(slot, dict)
                            and slot.get("hash") == chunk_hash
                            and slot.get("summary")
                        ):
                            summaries.append(slot["summary"])
                            continue
                        self._analyze_state(
                            message=f"📖 正在分段解析【{friend}】({range_label}) 第 {idx_num}/{total_chunks} 批..."
                        )
                        self._log_operation(
                            "聊天记录解析·分段分析",
                            f"好友/群聊={friend} | 第 {idx_num}/{total_chunks} 批 | 字数={len(chunk)}",
                        )
                        chunk_sys = (
                            chunk_prompt_tpl.replace("{friend}", friend)
                            .replace("{index}", str(idx_num))
                            .replace("{total}", str(total_chunks))
                        )
                        chunk_user = (
                            f"好友备注名：{friend}\n"
                            f"第 {idx_num}/{total_chunks} 段聊天记录如下：\n<<<\n{chunk}\n>>>"
                        )
                        summary_text = _call_ai(chunk_sys, chunk_user)
                        summaries.append(summary_text)
                        while len(chunks_cp) < total_chunks:
                            chunks_cp.append(None)
                        chunks_cp[idx_num - 1] = {"hash": chunk_hash, "summary": summary_text}
                        _save_analyze_checkpoint(cp)

                    combined_summary = "\n\n".join(
                        f"【第{i}段摘要】\n{s}" for i, s in enumerate(summaries, 1)
                    )
                    if len(combined_summary) > 18000:
                        blocks = []
                        cur_blocks = []
                        cur_blocks_len = 0
                        for i, summary_text in enumerate(summaries, 1):
                            block = f"【第{i}段摘要】\n{summary_text}"
                            if cur_blocks and cur_blocks_len + len(block) + 2 > 15000:
                                blocks.append("\n\n".join(cur_blocks))
                                cur_blocks = []
                                cur_blocks_len = 0
                            cur_blocks.append(block)
                            cur_blocks_len += len(block) + 2
                        if cur_blocks:
                            blocks.append("\n\n".join(cur_blocks))
                        merged_parts = []
                        merge_cp = cp.get("merged_parts") if isinstance(cp.get("merged_parts"), list) else []
                        merge_cp = list(merge_cp)
                        cp["merged_parts"] = merge_cp
                        for b_idx, block in enumerate(blocks, 1):
                            block_hash = _analyze_hash(block)
                            saved_part = merge_cp[b_idx - 1] if b_idx - 1 < len(merge_cp) else None
                            if (
                                isinstance(saved_part, dict)
                                and saved_part.get("hash") == block_hash
                                and saved_part.get("summary")
                            ):
                                merged_parts.append(saved_part["summary"])
                                continue
                            self._log_operation(
                                "聊天记录解析·摘要合并",
                                f"好友/群聊={friend} | 第 {b_idx}/{len(blocks)} 组 | 字数={len(block)}",
                            )
                            merge_sys = (
                                merge_prompt_tpl.replace("{friend}", friend)
                                .replace("{count}", str(total_chunks))
                            )
                            merge_user = f"好友备注名：{friend}\n分段摘要如下：\n<<<\n{block}\n>>>"
                            part = _call_ai(merge_sys, merge_user)
                            merged_parts.append(part)
                            while len(merge_cp) < b_idx:
                                merge_cp.append(None)
                            merge_cp[b_idx - 1] = {"hash": block_hash, "summary": part}
                            _save_analyze_checkpoint(cp)
                        combined_summary = "\n\n".join(merged_parts)

                    self._log_operation(
                        "聊天记录解析·生成最终档案",
                        f"好友/群聊={friend} | 分段摘要={len(combined_summary)}字 | 模型={model}",
                    )
                    final_user = (
                        f"好友备注名：{friend}\n{existing_block}"
                        f"以下是从{range_label}聊天记录中分段提炼的摘要"
                        f"（共{total_chunks}段，按时间从旧到新）：\n<<<\n{combined_summary}\n>>>"
                    )
                    final_output = _call_ai(sys_prompt, final_user)

                self._log_operation(
                    "聊天记录解析·AI返回完成",
                    f"好友/群聊={friend} | 分析结果={len(final_output)}字",
                )
                if chat_prompt_builder is None:
                    raise RuntimeError("chat_prompt_builder 模块未加载，无法解析联系人档案。")
                ai_data = chat_prompt_builder.parse_profile_analysis(final_output)
                mgr = kb_engine.get_manager()
                existing = mgr.get_contact_profile(friend) or {}
                merged, added_events, updated = chat_prompt_builder.merge_profile_analysis(existing, ai_data)
                doc = mgr.upsert_contact_profile(friend, merged)
                total_events = len(merged.get("events") or [])
                summary = (
                    f"已自动完善【{friend}】联系人文档并写入知识库："
                    f"新增 {added_events} 条关键事件（共 {total_events} 条）"
                )
                self._log_operation(
                    "聊天记录解析结果已写入知识库",
                    f"好友/群聊={friend} | 档案={doc.get('name', '')} | 新增事件={added_events} | "
                    f"总事件={total_events} | 更新={updated}",
                )
                _clear_analyze_checkpoint()
                _finish("ok", summary)
            except Exception as e:
                cp_now = _load_analyze_checkpoint()
                slots_now = cp_now.get("chunks") if isinstance(cp_now.get("chunks"), list) else []
                done_now = sum(
                    1 for slot in slots_now if isinstance(slot, dict) and slot.get("summary")
                )
                merge_slots = (
                    cp_now.get("merged_parts") if isinstance(cp_now.get("merged_parts"), list) else []
                )
                merge_now = sum(
                    1 for slot in merge_slots if isinstance(slot, dict) and slot.get("summary")
                )
                parts = []
                if slots_now:
                    parts.append(f"{done_now}/{len(slots_now)} 段摘要")
                if merge_now:
                    parts.append(f"{merge_now} 组合并摘要")
                suffix = (
                    f"（已保留进度：{'、'.join(parts)}；再次点击将从断点继续，无需从头分析）"
                    if parts
                    else ""
                )
                self._log_operation("聊天记录解析失败", f"好友/群聊={friend} | 错误={e}")
                _finish("error", f"{e}{suffix}")

        threading.Thread(target=worker, daemon=True).start()
        return {"ok": True}

    # ------------------------------------------------------------------
    # Knowledge base
    # ------------------------------------------------------------------
    def _kb_config(self) -> dict:
        kb_c = self.config_data.get("knowledge_base")
        if not isinstance(kb_c, dict):
            kb_c = {}
        return {
            "enabled": bool(kb_c.get("enabled", True)),
            "direct_threshold": _safe_int(kb_c.get("direct_threshold", 3000), 3000, 0, 100000),
            "top_k": _safe_int(kb_c.get("top_k", 3), 3, 1, 8),
            "max_context_chars": _safe_int(kb_c.get("max_context_chars", 1800), 1800, 500, 6000),
        }

    def kb_payload(self) -> dict:
        kb_cfg = self._kb_config()
        if kb_engine is None:
            return {
                "docs": [],
                "stats": None,
                "stats_text": "⚠️ 未找到 knowledge_base.py 模块",
                "stats_ok": False,
                "config": kb_cfg,
                "pdf_supported": False,
            }
        mgr = kb_engine.get_manager()
        docs = mgr.list_documents()
        stats = mgr.get_stats(direct_threshold=kb_cfg["direct_threshold"])
        mode_map = {
            "empty": "空库(未生效)",
            "direct": "小文档直通全量",
            "bm25": "大文档BM25智能检索",
        }
        mode_txt = mode_map.get(stats["mode"], stats["mode"])
        managed_note = (
            f" | 受管档案/规则: {stats.get('managed_docs', 0)} 份(自动管理)"
            if stats.get("managed_docs")
            else ""
        )
        stats_text = (
            f"已启用: {stats['enabled_docs']}/{stats['total_docs']} 份 | "
            f"{stats['enabled_chars']} 字 | 模式: {mode_txt}{managed_note}"
        )
        return {
            "docs": docs,
            "stats": stats,
            "stats_text": stats_text,
            "stats_ok": stats["enabled_docs"] > 0,
            "config": kb_cfg,
            "pdf_supported": bool(kb_engine.is_pdf_supported()),
        }

    def save_kb_params(self, updates: dict, log_save: bool = True) -> dict:
        old_kb = self.config_data.get("knowledge_base")
        old_copy = dict(old_kb) if isinstance(old_kb, dict) else None
        cur = self._kb_config()
        if isinstance(updates, dict):
            if "enabled" in updates and updates["enabled"] is not None:
                cur["enabled"] = bool(updates["enabled"])
            if "top_k" in updates and updates["top_k"] is not None:
                cur["top_k"] = _safe_int(updates["top_k"], cur["top_k"], 1, 8)
            if "max_context_chars" in updates and updates["max_context_chars"] is not None:
                cur["max_context_chars"] = _safe_int(
                    updates["max_context_chars"], cur["max_context_chars"], 500, 6000
                )
        merged = dict(old_kb) if isinstance(old_kb, dict) else {}
        merged.update(cur)
        self.config_data["knowledge_base"] = merged
        if not self.save_config():
            if old_copy is not None:
                self.config_data["knowledge_base"] = old_copy
            raise ValueError("保存配置失败")
        if log_save:
            self._log_operation(
                "保存知识库检索参数",
                f"启用={cur.get('enabled')} | top_k={cur.get('top_k')} | "
                f"max_context_chars={cur.get('max_context_chars')}",
            )
        return cur

    def kb_upload(self, paths: list[str]) -> dict:
        if kb_engine is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        if not paths:
            raise ValueError("未选择任何文件")
        self._log_operation("开始导入知识库文件", f"共选择 {len(paths)} 个文件")
        mgr = kb_engine.get_manager()
        ok_list, fail_list = [], []
        for p in paths:
            try:
                doc = mgr.add_file(p)
                ok_list.append(f"{doc['name']} ({doc['char_count']} 字 / {doc['chunk_count']} 段)")
                self._log_operation(
                    "导入知识库文件成功",
                    f"文件={os.path.basename(p)} | 文档={doc['name']} | "
                    f"字数={doc['char_count']} | 段落={doc['chunk_count']}",
                )
            except Exception as e:
                fail_list.append(f"{os.path.basename(p)}: {e}")
                self._log_operation(
                    "导入知识库文件失败",
                    f"文件={os.path.basename(p)} | 错误={e}",
                )
        if ok_list and not fail_list:
            return {
                "level": "success",
                "title": "导入成功",
                "content": f"成功导入 {len(ok_list)} 份知识库文件（已自动热生效）。",
            }
        if ok_list and fail_list:
            return {
                "level": "error",
                "title": "部分导入成功",
                "content": "✅ 成功 (" + str(len(ok_list)) + "):\n"
                + "\n".join(ok_list)
                + "\n\n❌ 失败 (" + str(len(fail_list)) + "):\n"
                + "\n".join(fail_list),
            }
        return {"level": "error", "title": "导入失败", "content": "\n".join(fail_list)}

    def kb_add_note(self, title: str, body: str) -> dict:
        if kb_engine is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        if not str(body or "").strip():
            raise ValueError("请输入笔记内容后再保存入库。")
        doc = kb_engine.get_manager().add_text_note(str(title or "").strip(), str(body).strip())
        self._log_operation(
            "新增知识库笔记",
            f"笔记={doc['name']} | 字数={doc.get('char_count', len(body))}",
        )
        return {
            "message": f"已保存笔记【{doc['name']}】({doc['char_count']} 字)，AI 回复已自动生效！",
        }

    def kb_toggle(self, doc_id: str) -> dict:
        if kb_engine is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        mgr = kb_engine.get_manager()
        doc_before = mgr.get_document(doc_id) or {}
        if not doc_before:
            raise ValueError("未找到该文档")
        if mgr.is_managed_profile_doc(doc_before):
            raise ValueError("我的档案/联系人档案由「聊天 Prompt」自动维护，请到该页编辑或删除。")
        mgr.toggle_document(doc_id)
        self._log_operation(
            "切换知识库文档启用状态",
            f"文档={doc_before.get('name', doc_id)} | 切换前={'启用' if doc_before.get('enabled') else '停用'}",
        )
        return {"ok": True}

    def kb_preview(self, doc_id: str) -> dict:
        if kb_engine is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        doc = kb_engine.get_manager().get_document(doc_id)
        if not doc:
            raise ValueError("未找到该文档")
        self._log_operation("预览知识库文档", f"文档={doc.get('name')} | 段落={doc.get('chunk_count', 0)}")
        return doc

    def kb_delete(self, doc_id: str) -> dict:
        if kb_engine is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        mgr = kb_engine.get_manager()
        doc_before = mgr.get_document(doc_id) or {}
        if not doc_before:
            raise ValueError("未找到该文档")
        if mgr.is_managed_profile_doc(doc_before):
            raise ValueError("我的档案/联系人档案由「聊天 Prompt」自动维护，请到该页编辑或删除。")
        mgr.delete_document(doc_id)
        self._log_operation("删除知识库文档", f"文档={doc_before.get('name', doc_id)}")
        return {"message": f"知识库文档【{doc_before.get('name', doc_id)}】已移除。"}

    def kb_open_folder(self):
        if kb_engine is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        kb_dir = kb_engine.get_manager().kb_dir
        os.makedirs(kb_dir, exist_ok=True)
        self._log_operation("打开知识库目录", kb_dir)
        try:
            os.startfile(kb_dir)
        except Exception as e:
            raise ValueError(f"打开目录失败: {e}")

    def kb_search(self, query: str, params: dict | None = None) -> dict:
        if kb_engine is None:
            raise ValueError("知识库核心模块 knowledge_base.py 未加载！")
        q = str(query or "").strip()
        if not q:
            raise ValueError("请输入测试问题！")
        if params:
            self.save_kb_params(params, log_save=False)
        kb_cfg = self._kb_config()
        try:
            res = kb_engine.retrieve_for_query(q, kb_cfg)
        except Exception as e:
            self._log_operation("知识库检索测试失败", f"问题={q} | 错误={e}")
            raise ValueError(f"知识库检索异常: {e}")
        mode = res.get("mode", "")
        ms = res.get("elapsed_ms", 0)
        hits = res.get("hits", [])
        self._log_operation(
            "知识库检索测试",
            f"问题={q} | 模式={mode} | 命中={len(hits)}段 | 耗时={ms}ms",
        )
        if mode == "disabled":
            out = "⚠️ 个人知识库总开关当前处于关闭状态。"
        elif mode == "empty":
            out = "📭 当前没有已启用的知识库文档，请先上传文件或新建笔记。"
        elif mode == "direct":
            names = ", ".join(h["doc_name"] for h in hits)
            out = (
                f"✅ [小文档直通模式 | {ms}ms] 已全量挂载 {len(hits)} 份文档"
                f"（{res.get('total_enabled_chars', 0)} 字）：{names}"
            )
        elif mode == "no_match":
            out = (
                f"ℹ️ [BM25 智能检索 | {ms}ms] 未匹配到相关片段"
                "（AI 将自动忽略知识库，按日常语气正常聊天）。"
            )
        else:
            lines = [f"✅ [BM25 智能检索 | {ms}ms] 命中 {len(hits)} 段参考资料："]
            for i, h in enumerate(hits, 1):
                snippet = h["text"].replace("\n", " ")[:95]
                lines.append(f"  {i}. 《{h['doc_name']}》(分值 {h['score']})：{snippet}...")
            out = "\n".join(lines)
        return {"text": out}

    # ------------------------------------------------------------------
    # Sandbox
    # ------------------------------------------------------------------
    def run_sandbox(self, sender: str, msg: str, img_path: str = "") -> str:
        sender = str(sender or "").strip() or "测试好友"
        msg = str(msg or "").strip()
        img_path = str(img_path or "")
        if not msg and not img_path:
            raise ValueError("请输入发送内容，或先附带一张测试图片！")
        oa = self.config_data.get("openai_api") if isinstance(self.config_data.get("openai_api"), dict) else {}
        api_key = str(oa.get("api_key") or "").strip()
        api_base = str(oa.get("api_base") or "https://api.xiaomimimo.com/v1").strip().rstrip("/")
        model = oa.get("model") or "mimo-v2.6-flash"
        temperature = _safe_float(oa.get("temperature", 0.7), 0.7, 0.0, 2.0)
        if not api_key:
            self._log_operation("沙盒测试被拦截", "未配置 API Key")
            return "❌ 请先在【AI 引擎】设置中填入有效的 API Key！"

        self._log_operation(
            "开始沙盒测试",
            f"发送者={sender} | 内容={msg[:80]} | 附带图片={bool(img_path)} | 模型={model}",
        )
        t0 = time.time()
        now_time = time.strftime("%H:%M")
        cfg_snapshot = dict(self.config_data)
        kb_cfg = dict(self.config_data.get("knowledge_base") or {})
        contact_profiles_map = {}
        self_profiles_map = {}
        if kb_engine is not None:
            try:
                mgr = kb_engine.get_manager()
                contact_profiles_map = mgr.list_contact_profiles()
                self_profiles_map = mgr.list_self_profiles()
            except Exception:
                pass
        url = api_base if api_base.endswith("/chat/completions") else f"{api_base}/chat/completions"
        headers = {
            "Authorization": f"Bearer {api_key}",
            "Content-Type": "application/json",
        }

        if chat_prompt_builder is not None:
            prompt, prompt_meta = chat_prompt_builder.build_chat_prompt(
                cfg_snapshot, sender, now_time, contact_profiles_map, self_profiles_map
            )
        else:
            prompt = (cfg_snapshot.get("system_prompt") or "").strip()
            prompt_meta = {
                "self_profile_name": "默认",
                "self_fallback": True,
                "missing_binding": "",
                "profile_key": None,
                "has_profile": False,
                "event_count": 0,
                "is_default_profile": False,
                "skills": [],
            }
        skill_status_line = "未绑定"
        if skills_engine is not None:
            try:
                skills_block, loaded_skills, missing_skills = skills_engine.build_skills_prompt_for_names(
                    cfg_snapshot, sender, prompt_meta.get("skills") or []
                )
                if skills_block:
                    prompt += "\n" + skills_block
                    skill_status_line = f"已挂载 {', '.join(loaded_skills)}"
                elif missing_skills:
                    skill_status_line = f"技能缺失: {', '.join(missing_skills)}"
            except Exception as e:
                skill_status_line = f"加载异常 ({e})"

        kb_status_line = "未启用"
        if kb_engine is not None and kb_cfg.get("enabled", True):
            try:
                kb_res = kb_engine.retrieve_for_query(msg, kb_cfg, sender=sender)
                kb_block = kb_engine.build_kb_prompt_block(kb_res)
                if kb_block:
                    prompt += kb_block
                    if kb_res.get("mode") == "direct":
                        kb_status_line = (
                            f"直通全量挂载 ({kb_res.get('total_enabled_docs', 0)} 份 / "
                            f"{kb_res.get('total_enabled_chars', 0)} 字)"
                        )
                    else:
                        hit_names = list(
                            dict.fromkeys(h.get("doc_name", "") for h in kb_res.get("hits", []))
                        )
                        kb_status_line = (
                            f"BM25 命中 {len(kb_res.get('hits', []))} 段 "
                            f"({', '.join(hit_names[:3])})"
                        )
                elif kb_res.get("mode") == "empty":
                    kb_status_line = "已开启（暂未上传启用文档）"
                else:
                    kb_status_line = "已开启（未命中相关片段，按日常对话回复）"
            except Exception as e:
                kb_status_line = f"检索异常已降级 ({e})"

        custom_status_line = "未配置"
        if kb_engine is not None and chat_prompt_builder is not None:
            try:
                custom_rules = kb_engine.get_manager().list_custom_replies()
                if custom_rules:
                    custom_block, custom_meta = chat_prompt_builder.build_custom_reply_prompt(
                        custom_rules,
                        msg,
                        sender=sender,
                        target_config=chat_prompt_builder.lookup_target_config(cfg_snapshot, sender),
                    )
                    matched = custom_meta.get("matched") or []
                    if custom_block:
                        prompt += "\n" + custom_block
                    if matched:
                        names = "、".join(
                            (m.get("name") or "未命名")
                            + (f"[{'/'.join(m.get('hit_keywords') or [])}]" if m.get("hit_keywords") else "[常驻]")
                            for m in matched
                        )
                        custom_status_line = f"命中 {names}"
                    else:
                        custom_status_line = "已启用（当前消息未命中规则）"
            except Exception as e:
                custom_status_line = f"加载异常已降级 ({e})"

        user_content = msg
        img_status_line = ""
        req_timeout = 12
        img_encoded_ok = False
        if img_path:
            if mv_engine is None:
                img_status_line = "\n[⚠️ 未加载多模态视觉模块 media_vision.py，无法发送图片]"
            else:
                try:
                    data_url, _ = mv_engine.encode_image_file_to_data_url(img_path)
                    user_content = mv_engine.build_multimodal_user_content(msg, [{"data_url": data_url}])
                    img_status_line = f"\n[🖼️ 附带图片: {os.path.basename(img_path)}]"
                    req_timeout = 25
                    img_encoded_ok = True
                except Exception as e:
                    img_status_line = f"\n[⚠️ 图片编码失败: {e}]"

        if not msg and not img_encoded_ok:
            self._log_operation("沙盒测试失败", "未输入文字且测试图片读取/编码失败")
            return (
                "❌ 测试未发出：当前未输入文字且测试图片读取/编码失败，请重新选择有效图片或输入文字。"
                f"{img_status_line}"
            )

        include_prefix_snap = bool(cfg_snapshot.get("include_prefix", False))
        reply_prefix_snap = str(cfg_snapshot.get("reply_prefix", "") or "")
        payload = {
            "model": model,
            "messages": [
                {"role": "system", "content": prompt},
                {"role": "user", "content": user_content},
            ],
            "temperature": temperature,
        }
        try:
            res = requests.post(url, headers=headers, json=payload, timeout=req_timeout)
            if res.status_code == 200:
                data = res.json()
                raw_reply = data["choices"][0]["message"]["content"] or ""
                reply = re.sub(r"<think>.*?</think>", "", raw_reply, flags=re.DOTALL | re.IGNORECASE)
                reply = re.sub(r"<think>.*$", "", reply, flags=re.DOTALL | re.IGNORECASE)
                reply = re.sub(r"(?m)^\s{0,3}#{1,6}\s+", "", reply)
                reply = re.sub(r"\*\*(.+?)\*\*", r"\1", reply, flags=re.DOTALL)
                reply = re.sub(r"__(.+?)__", r"\1", reply, flags=re.DOTALL)
                reply = re.sub(r"`([^`]+)`", r"\1", reply)
                reply = reply.strip()
                if (reply.startswith('"') and reply.endswith('"')) or (
                    reply.startswith("“") and reply.endswith("”")
                ):
                    if len(reply) >= 2:
                        reply = reply[1:-1].strip()
                if include_prefix_snap and reply_prefix_snap and reply:
                    reply = f"{reply_prefix_snap}{reply}"
                dur = round(time.time() - t0, 2)
                self_name = prompt_meta.get("self_profile_name") or "默认"
                if prompt_meta.get("self_fallback"):
                    self_tag = f"\n[🎭 我的档案: {self_name}（默认/回落）]"
                else:
                    self_tag = f"\n[🎭 我的档案: {self_name}]"
                if prompt_meta.get("has_profile"):
                    p_key = prompt_meta.get("profile_key")
                    default_suffix = "（默认兜底）" if prompt_meta.get("is_default_profile") else ""
                    contact_tag = (
                        f"\n[🧠 联系人档案: 命中「{p_key}」{default_suffix} | "
                        f"关键事件 {prompt_meta.get('event_count', 0)} 条]"
                    )
                else:
                    contact_tag = "\n[🧠 联系人档案: 未配置]"
                result_text = (
                    f"{reply}\n\n"
                    f"[📚 知识库: {kb_status_line}]\n"
                    f"[🎯 自定义回复: {custom_status_line}]\n"
                    f"[🧩 专属技能: {skill_status_line}]"
                    f"{self_tag}"
                    f"{contact_tag}"
                    f"{img_status_line}\n"
                    f"[⏱️ 耗时: {dur} 秒]"
                )
                self._log_operation(
                    "沙盒测试完成",
                    f"发送者={sender} | 耗时={dur}秒 | 知识库={kb_status_line} | "
                    f"自定义回复={custom_status_line} | "
                    f"技能={skill_status_line} | 回复={reply[:100]}",
                )
                return result_text
            result_text = f"❌ API 请求失败 (状态码 {res.status_code}):\n{res.text}"
            self._log_operation("沙盒测试失败", f"发送者={sender} | HTTP状态={res.status_code}")
            return result_text
        except Exception as e:
            self._log_operation("沙盒测试异常", f"发送者={sender} | 错误={e}")
            return f"❌ 请求大模型出错: {e}"

    # ------------------------------------------------------------------
    # Shutdown
    # ------------------------------------------------------------------
    def shutdown(self):
        if self._shutdown_done:
            return
        self._shutdown_done = True
        self._monitoring = False
        try:
            self._log_operation("控制中心正在关闭", "将停止后台守护进程并还原微信窗口")
        except Exception:
            pass
        try:
            self.kill_bot_processes()
        except Exception:
            pass
        try:
            self._restore_wechat_from_offscreen(bring_to_front=False)
        except Exception:
            pass


# ---------------------------------------------------------------------------
# Startup cleanup helpers (kill old legacy GUI / dev bot processes)
# ---------------------------------------------------------------------------
def _is_same_workspace_script_process(proc, script_name: str) -> bool:
    try:
        name = (proc.info.get("name") or "").lower()
        if "python" not in name:
            return False
        args = [str(c).strip().strip('"') for c in (proc.info.get("cmdline") or [])[1:]]
        script = None
        skip_next = False
        for a in args:
            if skip_next:
                skip_next = False
                continue
            if a in ("-m", "-c"):
                return False
            if a in ("-W", "-X", "-Q"):
                skip_next = True
                continue
            if a.startswith("-"):
                continue
            script = a
            break
        if not script or os.path.basename(script).lower() != script_name.lower():
            return False
        ws_norm = os.path.normcase(os.path.abspath(WORKSPACE_DIR))
        if os.path.isabs(script):
            return os.path.normcase(os.path.dirname(os.path.abspath(script))) == ws_norm
        try:
            return os.path.normcase(os.path.abspath(proc.cwd())) == ws_norm
        except Exception:
            return False
    except Exception:
        return False


def _terminate_proc_force(proc, timeout: float = 0.8) -> None:
    try:
        proc.terminate()
    except psutil.NoSuchProcess:
        return
    except Exception:
        return
    try:
        proc.wait(timeout=timeout)
    except Exception:
        try:
            proc.kill()
        except Exception:
            pass


def cleanup_previous_processes() -> None:
    """终止残留的旧版控制中心与后台 AI 监听进程。"""
    my_pid = os.getpid()
    skip = {my_pid}
    try:
        p = psutil.Process(my_pid)
        while True:
            parent = p.parent()
            if not parent:
                break
            skip.add(parent.pid)
            p = parent
    except Exception:
        pass
    targets = []
    for proc in psutil.process_iter(["pid", "name", "cmdline"]):
        try:
            if proc.info["pid"] in skip:
                continue
            if _is_same_workspace_script_process(proc, "wechat_bot_gui_dev.py") or _is_same_workspace_script_process(
                proc, "wechat_ai_bot_dev.py"
            ) or _is_same_workspace_script_process(proc, "web_server.py"):
                targets.append(proc)
        except Exception:
            pass
    for proc in targets:
        _terminate_proc_force(proc)
    try:
        if os.path.exists(PID_FILE):
            os.remove(PID_FILE)
    except Exception:
        pass
