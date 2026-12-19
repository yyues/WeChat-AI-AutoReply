"""FastAPI + pywebview entrypoint for the React control center (dev-mode Vite UI)."""

import argparse
import asyncio
import ctypes
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import asynccontextmanager
from ctypes import wintypes
from typing import Optional

import uvicorn
from fastapi import FastAPI, File, Form, HTTPException, Request, UploadFile
from fastapi.middleware.cors import CORSMiddleware
from fastapi.responses import StreamingResponse
from pydantic import BaseModel
from starlette.concurrency import run_in_threadpool

from web_service import WebService, cleanup_previous_processes

if sys.stdout is None:
    sys.stdout = open(os.devnull, "w", encoding="utf-8")
if sys.stderr is None:
    sys.stderr = open(os.devnull, "w", encoding="utf-8")

service: Optional[WebService] = None

if getattr(sys, "frozen", False):
    APP_DIR = os.path.dirname(sys.executable)
    RESOURCE_DIR = getattr(sys, "_MEIPASS", APP_DIR)
else:
    APP_DIR = os.path.dirname(os.path.abspath(__file__))
    RESOURCE_DIR = APP_DIR


def _svc() -> WebService:
    if service is None:
        raise HTTPException(status_code=503, detail="服务尚未初始化")
    return service


def _run(fn, *args, **kwargs):
    try:
        return fn(*args, **kwargs)
    except HTTPException:
        raise
    except ValueError as e:
        raise HTTPException(status_code=400, detail=str(e))
    except Exception as e:
        raise HTTPException(status_code=500, detail=str(e))


@asynccontextmanager
async def lifespan(_app: FastAPI):
    global service
    service = WebService()
    service._migrate_legacy_profiles_to_kb()
    service.start_monitors()
    try:
        yield
    finally:
        if service is not None:
            service.shutdown()


app = FastAPI(title="WeChat AI Control Center", lifespan=lifespan)
app.add_middleware(
    CORSMiddleware,
    allow_origins=["http://127.0.0.1:5173", "http://localhost:5173"],
    allow_methods=["*"],
    allow_headers=["*"],
)


class EngineIn(BaseModel):
    api_base: str = ""
    api_key: str = ""
    model: str = ""
    temperature: float = 0.7
    include_prefix: bool = False
    reply_prefix: str = ""
    reply_delay_seconds: float = 0.0
    check_interval_seconds: float = 0.8
    enable_image_vision: bool = True
    enable_voice_to_text: bool = False


class SelfProfileIn(BaseModel):
    name: str
    profile: dict = {}


class ContactProfileIn(BaseModel):
    contact: str
    profile: dict = {}


class CustomReplyIn(BaseModel):
    name: str
    content: str = ""
    enabled: bool = True


class CustomReplyToggleIn(BaseModel):
    name: str
    enabled: bool


class CustomReplyPreviewIn(BaseModel):
    message: str = ""
    sender: str = ""
    history: str = ""


class ModeIn(BaseModel):
    enabled: bool


class WhitelistConfigIn(BaseModel):
    name: str
    kind: str = ""
    username: str = ""
    my_persona: str = ""
    custom_replies: list[str] = []
    member_profiles: list[str] = []


class WhitelistAddIn(BaseModel):
    name: str
    kind: str = ""
    username: str = ""


class ListItemIn(BaseModel):
    value: str


class AnalyzeIn(BaseModel):
    friend: str
    time_range: str = "1y"
    prompt: str = ""


class AnalyzeBatchIn(BaseModel):
    friends: list[str] = []
    time_range: str = "1y"
    prompt: str = ""


class KbConfigIn(BaseModel):
    enabled: Optional[bool] = None
    top_k: Optional[int] = None
    max_context_chars: Optional[int] = None


class KbNoteIn(BaseModel):
    title: str = ""
    body: str = ""


class IdIn(BaseModel):
    id: str


class KbSearchIn(BaseModel):
    query: str
    enabled: Optional[bool] = None
    top_k: Optional[int] = None
    max_context_chars: Optional[int] = None


class ProactiveSettingsIn(BaseModel):
    enabled: Optional[bool] = None
    quiet_hours: Optional[list[str]] = None


class ProactiveContactIn(BaseModel):
    name: str
    plan: dict = {}


class ProactiveDraftActionIn(BaseModel):
    draft_id: str
    action: str
    text: str = ""


class ProactiveTriggerIn(BaseModel):
    contact: str


def _sse(payload: dict) -> str:
    return f"data: {json.dumps(payload, ensure_ascii=False)}\n\n"


@app.get("/api/health")
def health():
    svc = _svc()
    return {"ok": True, "config_error": svc._config_load_error}


@app.get("/api/stream")
async def stream(request: Request):
    async def gen():
        text, offset, gen_id = service.log_snapshot()
        yield _sse({"type": "logs", "reset": True, "data": text})
        last_status = None
        while True:
            if await request.is_disconnected():
                break
            st = service.get_status()
            if st != last_status:
                last_status = st
                yield _sse({"type": "status", "data": st})
            text, offset, gen_id, reset = service.read_logs(offset, gen_id)
            if reset:
                yield _sse({"type": "logs", "reset": True, "data": text})
            elif text:
                yield _sse({"type": "logs", "data": text})
            await asyncio.sleep(0.5)

    return StreamingResponse(
        gen(),
        media_type="text/event-stream",
        headers={
            "Cache-Control": "no-cache",
            "Connection": "keep-alive",
            "X-Accel-Buffering": "no",
        },
    )


@app.post("/api/bot/start")
def bot_start():
    return _run(_svc().start_bot)


@app.post("/api/bot/stop")
def bot_stop():
    return _run(_svc().stop_bot)


@app.post("/api/bot/restart")
def bot_restart():
    return _run(_svc().restart_bot)


@app.post("/api/wechat/toggle-offscreen")
def wechat_toggle_offscreen():
    return _run(_svc().toggle_offscreen_wechat)


@app.post("/api/desktop-shortcut")
def desktop_shortcut():
    return _run(_svc().create_desktop_shortcut)


@app.post("/api/logs/open")
def logs_open():
    return _run(_svc().open_log_file)


@app.post("/api/logs/clear")
def logs_clear():
    _run(_svc().clear_logs)
    return {"ok": True}


@app.get("/api/engine")
def engine_get():
    return _run(_svc().engine_payload)


@app.put("/api/engine")
def engine_put(body: EngineIn):
    return _run(_svc().save_engine, body.model_dump())


@app.get("/api/lists")
def lists_get():
    return _run(_svc().lists_payload)


@app.put("/api/whitelist/mode")
def whitelist_mode(body: ModeIn):
    return _run(_svc().set_whitelist_mode, body.enabled)


@app.get("/api/whitelist/candidates")
def whitelist_candidates():
    return _run(_svc().wechat_candidates)


@app.post("/api/whitelist/config")
def whitelist_config_save(body: WhitelistConfigIn):
    return _run(_svc().save_whitelist_config, body.model_dump())


@app.post("/api/whitelist/add")
def whitelist_target_add(body: WhitelistAddIn):
    return _run(_svc().add_whitelist_target, body.name, body.kind, body.username)


@app.post("/api/lists/{kind}/add")
def lists_add(kind: str, body: ListItemIn):
    if kind not in ("whitelist", "blacklist"):
        raise HTTPException(status_code=400, detail="名单类型无效")
    return _run(_svc().add_list_item, kind, body.value)


@app.post("/api/lists/{kind}/remove")
def lists_remove(kind: str, body: ListItemIn):
    if kind not in ("whitelist", "blacklist"):
        raise HTTPException(status_code=400, detail="名单类型无效")
    return _run(_svc().remove_list_item, kind, body.value)


@app.get("/api/profiles")
def profiles_get():
    return _run(_svc().profiles_payload)


@app.post("/api/profiles/self")
def self_profile_save(body: SelfProfileIn):
    return _run(_svc().upsert_self_profile, body.name, body.profile)


@app.delete("/api/profiles/self/{name}")
def self_profile_delete(name: str):
    return _run(_svc().delete_self_profile, name)


@app.post("/api/profiles/self/{name}/default")
def self_profile_default(name: str):
    return _run(_svc().set_default_self_profile, name)


@app.post("/api/profiles/contact")
def contact_profile_save(body: ContactProfileIn):
    return _run(_svc().upsert_contact_profile, body.contact, body.profile)


@app.delete("/api/profiles/contact/{contact}")
def contact_profile_delete(contact: str):
    return _run(_svc().delete_contact_profile, contact)


@app.get("/api/custom-replies")
def custom_replies_get():
    return _run(_svc().custom_replies_payload)


@app.post("/api/custom-replies")
def custom_reply_save(body: CustomReplyIn):
    return _run(_svc().upsert_custom_reply, body.name, body.content, body.enabled)


@app.delete("/api/custom-replies/{name}")
def custom_reply_delete(name: str):
    return _run(_svc().delete_custom_reply, name)


@app.post("/api/custom-replies/toggle")
def custom_reply_toggle(body: CustomReplyToggleIn):
    return _run(_svc().toggle_custom_reply, body.name, body.enabled)


@app.post("/api/custom-replies/preview")
def custom_reply_preview(body: CustomReplyPreviewIn):
    return _run(_svc().preview_custom_reply, body.message, body.sender, body.history)


@app.get("/api/analyze")
def analyze_get():
    return _run(_svc().analyze_payload)


@app.post("/api/analyze")
def analyze_start(body: AnalyzeIn):
    return _run(_svc().start_chat_analyze, body.friend, body.time_range, body.prompt)


@app.get("/api/analyze/status")
def analyze_status():
    return _run(_svc().analyze_status)


@app.post("/api/analyze/batch")
def analyze_batch_start(body: AnalyzeBatchIn):
    return _run(_svc().start_batch_analyze, body.friends, body.time_range, body.prompt)


@app.get("/api/analyze/batch/status")
def analyze_batch_status():
    return _run(_svc().analyze_batch_status)


@app.get("/api/kb")
def kb_get():
    return _run(_svc().kb_payload)


@app.put("/api/kb/config")
def kb_config(body: KbConfigIn):
    _run(_svc().save_kb_params, body.model_dump(exclude_none=True), True)
    return _run(_svc().kb_payload)


@app.post("/api/kb/upload")
async def kb_upload(files: list[UploadFile] = File(...)):
    tmpdir = tempfile.mkdtemp(prefix="kb_upload_")
    paths = []
    try:
        used = set()
        for i, up in enumerate(files):
            raw_name = os.path.basename(up.filename or f"file_{i}")
            safe_name = re.sub(r'[\\/:*?"<>|]+', "_", raw_name).strip() or f"file_{i}"
            base, ext = os.path.splitext(safe_name)
            candidate = safe_name
            n = 1
            while candidate.lower() in used:
                candidate = f"{base}_{n}{ext}"
                n += 1
            used.add(candidate.lower())
            dst = os.path.join(tmpdir, candidate)
            with open(dst, "wb") as f:
                f.write(await up.read())
            paths.append(dst)
        return await run_in_threadpool(_run, service.kb_upload, paths)
    finally:
        shutil.rmtree(tmpdir, ignore_errors=True)


@app.post("/api/kb/note")
def kb_note(body: KbNoteIn):
    return _run(_svc().kb_add_note, body.title, body.body)


@app.post("/api/kb/toggle")
def kb_toggle(body: IdIn):
    return _run(_svc().kb_toggle, body.id)


@app.post("/api/kb/delete")
def kb_delete(body: IdIn):
    return _run(_svc().kb_delete, body.id)


@app.get("/api/kb/doc/{doc_id}")
def kb_doc(doc_id: str):
    return _run(_svc().kb_preview, doc_id)


@app.post("/api/kb/open-folder")
def kb_open_folder():
    _run(_svc().kb_open_folder)
    return {"ok": True}


@app.post("/api/kb/search")
def kb_search(body: KbSearchIn):
    params = body.model_dump(exclude={"query"}, exclude_none=True)
    return _run(_svc().kb_search, body.query, params)


@app.post("/api/sandbox")
async def sandbox(
    sender: str = Form("测试好友"),
    message: str = Form(""),
    image: Optional[UploadFile] = File(None),
):
    tmpdir = None
    img_path = ""
    try:
        if image is not None and image.filename:
            tmpdir = tempfile.mkdtemp(prefix="sandbox_")
            safe_name = os.path.basename(image.filename) or "image.png"
            img_path = os.path.join(tmpdir, safe_name)
            with open(img_path, "wb") as f:
                f.write(await image.read())
        text = await run_in_threadpool(_run, service.run_sandbox, sender, message, img_path)
        return {"text": text}
    finally:
        if tmpdir:
            shutil.rmtree(tmpdir, ignore_errors=True)


@app.get("/api/proactive")
def proactive_get():
    return _run(_svc().proactive_payload)


@app.put("/api/proactive/settings")
def proactive_settings(body: ProactiveSettingsIn):
    return _run(_svc().save_proactive_settings, body.enabled, body.quiet_hours)


@app.post("/api/proactive/contacts")
def proactive_contact_save(body: ProactiveContactIn):
    return _run(_svc().save_proactive_contact, body.name, body.plan)


@app.delete("/api/proactive/contacts/{name}")
def proactive_contact_delete(name: str):
    return _run(_svc().delete_proactive_contact, name)


@app.post("/api/proactive/drafts/action")
def proactive_draft_action(body: ProactiveDraftActionIn):
    return _run(_svc().proactive_draft_action, body.draft_id, body.action, body.text)


@app.post("/api/proactive/trigger")
def proactive_trigger(body: ProactiveTriggerIn):
    return _run(_svc().trigger_proactive_generate, body.contact)


if getattr(sys, "frozen", False):
    from fastapi.staticfiles import StaticFiles

    _ui_dist = os.path.join(RESOURCE_DIR, "ui_web", "dist")
    if os.path.isdir(_ui_dist):
        app.mount("/", StaticFiles(directory=_ui_dist, html=True), name="ui")


class _MONITORINFO(ctypes.Structure):
    _fields_ = [
        ("cbSize", wintypes.DWORD),
        ("rcMonitor", wintypes.RECT),
        ("rcWork", wintypes.RECT),
        ("dwFlags", wintypes.DWORD),
    ]


class WindowApi:
    """JS bridge for frameless window caption buttons."""

    def __init__(self):
        self._window = None
        self._maximized = False

    @staticmethod
    def _find_hwnd() -> int:
        try:
            u = ctypes.WinDLL("user32", use_last_error=True)
            u.FindWindowW.argtypes = [wintypes.LPCWSTR, wintypes.LPCWSTR]
            u.FindWindowW.restype = wintypes.HWND
            h = u.FindWindowW(None, "微信 AI 回复助手")
            return int(h) if h else 0
        except Exception:
            return 0

    @staticmethod
    def _work_area(hwnd: int):
        try:
            u = ctypes.WinDLL("user32", use_last_error=True)
            u.MonitorFromWindow.argtypes = [wintypes.HWND, wintypes.DWORD]
            u.MonitorFromWindow.restype = wintypes.HANDLE
            u.GetMonitorInfoW.argtypes = [wintypes.HANDLE, ctypes.c_void_p]
            u.GetMonitorInfoW.restype = wintypes.BOOL
            mon = u.MonitorFromWindow(hwnd, 2)
            if not mon:
                return None
            info = _MONITORINFO()
            info.cbSize = ctypes.sizeof(_MONITORINFO)
            if not u.GetMonitorInfoW(mon, ctypes.byref(info)):
                return None
            r = info.rcWork
            return int(r.left), int(r.top), int(r.right - r.left), int(r.bottom - r.top)
        except Exception:
            return None

    def minimize(self):
        if self._window is not None:
            self._window.minimize()

    def toggle_maximize(self):
        if self._window is None:
            return
        try:
            if self._maximized:
                self._window.restore()
                self._maximized = False
                return
            hwnd = self._find_hwnd()
            bounds = self._work_area(hwnd) if hwnd else None
            form = self._window.native

            def _do():
                try:
                    import clr

                    clr.AddReference("System.Windows.Forms")
                    clr.AddReference("System.Drawing")
                    import System.Windows.Forms as WinForms
                    from System.Drawing import Rectangle

                    if bounds:
                        form.MaximizedBounds = Rectangle(*bounds)
                    form.WindowState = WinForms.FormWindowState.Maximized
                except Exception:
                    pass

            from System import Action

            form.Invoke(Action(_do))
            self._maximized = True
        except Exception:
            try:
                self._window.maximize()
                self._maximized = True
            except Exception:
                pass

    def close(self):
        if self._window is not None:
            self._window.destroy()


def _wait_port(host: str, port: int, timeout: float = 20.0) -> bool:
    deadline = time.time() + timeout
    while time.time() < deadline:
        try:
            with socket.create_connection((host, port), timeout=0.5):
                return True
        except OSError:
            time.sleep(0.2)
    return False


def _pick_free_port(host: str, preferred: int, span: int = 50) -> int:
    for port in range(preferred, preferred + span):
        with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
            try:
                sock.bind((host, port))
                return port
            except OSError:
                continue
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind((host, 0))
        return int(sock.getsockname()[1])


def _kill_tree(pid: int) -> None:
    try:
        subprocess.run(
            ["taskkill", "/F", "/T", "/PID", str(pid)],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
            check=False,
        )
    except Exception:
        pass


def _initial_window_size() -> tuple[int, int]:
    sw, sh = 1920, 1080
    try:
        user32 = ctypes.windll.user32
        sw = int(user32.GetSystemMetrics(0)) or sw
        sh = int(user32.GetSystemMetrics(1)) or sh
        aware = False
        try:
            level = ctypes.c_int(0)
            if ctypes.windll.shcore.GetProcessDpiAwareness(None, ctypes.byref(level)) == 0:
                aware = level.value > 0
        except Exception:
            pass
        if aware:
            try:
                dpi = int(user32.GetDpiForSystem())
                if dpi > 96:
                    sw = int(sw * 96 / dpi)
                    sh = int(sh * 96 / dpi)
            except Exception:
                pass
    except Exception:
        pass
    width = min(1320, max(1024, int(sw * 0.78)))
    height = min(880, max(660, int(sh * 0.82)))
    return width, height


def _fatal_box(message: str) -> None:
    print(message)
    try:
        ctypes.windll.user32.MessageBoxW(0, message, "微信 AI 回复助手 · 启动失败", 0x10)
    except Exception:
        pass


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=int(os.environ.get("WEB_PORT", "8765")))
    parser.add_argument("--ui-url", default=os.environ.get("UI_DEV_URL", "http://127.0.0.1:5173"))
    args = parser.parse_args()

    cleanup_previous_processes()
    is_frozen = getattr(sys, "frozen", False)
    port = _pick_free_port("127.0.0.1", args.port) if is_frozen else args.port
    config = uvicorn.Config(app, host="127.0.0.1", port=port, log_level="warning")
    server = uvicorn.Server(config)
    thread = threading.Thread(target=server.run, daemon=True)
    thread.start()
    deadline = time.time() + 15
    while time.time() < deadline and not server.started and thread.is_alive():
        time.sleep(0.1)
    if not server.started:
        server.should_exit = True
        _fatal_box(f"后端服务启动失败：端口 127.0.0.1:{port} 未监听。\n请检查依赖是否完整或端口是否被占用。")
        return

    vite_proc = None
    if is_frozen:
        ui_dist = os.path.join(RESOURCE_DIR, "ui_web", "dist")
        if not os.path.isdir(ui_dist):
            server.should_exit = True
            _fatal_box("未找到前端界面资源（ui_web/dist），打包目录不完整。")
            return
        ui = f"http://127.0.0.1:{port}"
    else:
        ui = args.ui_url
        ui_host = "127.0.0.1"
        ui_port = 5173
        try:
            from urllib.parse import urlparse

            parsed = urlparse(ui)
            ui_host = parsed.hostname or "127.0.0.1"
            ui_port = parsed.port or (443 if parsed.scheme == "https" else 80)
        except Exception:
            pass

        if not _wait_port(ui_host, ui_port, timeout=0.5):
            ui_dir = os.path.join(APP_DIR, "ui_web")
            npm = shutil.which("npm.cmd") or shutil.which("npm")
            if not npm or not os.path.isdir(ui_dir):
                server.should_exit = True
                _fatal_box("未找到 npm 或 ui_web 目录。\n请安装 Node.js 后在 ui_web 目录执行 npm install。")
                return
            try:
                vite_proc = subprocess.Popen(
                    [npm, "run", "dev"],
                    cwd=ui_dir,
                    stdout=subprocess.DEVNULL,
                    stderr=subprocess.DEVNULL,
                    creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
                )
            except Exception as e:
                server.should_exit = True
                _fatal_box(f"启动前端开发服务器失败：{e}")
                return
        if not _wait_port(ui_host, ui_port, timeout=30):
            server.should_exit = True
            if vite_proc is not None:
                _kill_tree(vite_proc.pid)
            _fatal_box(
                f"未检测到前端开发服务器 {ui}。\n"
                "请先在 ui_web 目录执行 npm install && npm run dev，或检查端口 5173 是否被占用。"
            )
            return

    import webview

    api = WindowApi()
    win_w, win_h = _initial_window_size()
    window = webview.create_window(
        "微信 AI 回复助手",
        ui,
        width=win_w,
        height=win_h,
        min_size=(960, 620),
        frameless=True,
        easy_drag=False,
        resizable=True,
        text_select=True,
        js_api=api,
        background_color="#F5F5F5",
    )
    api._window = window

    def on_closed():
        if service is not None:
            service.shutdown()

    try:
        window.events.closed += on_closed
    except Exception:
        pass

    try:
        webview.start()
    finally:
        if service is not None:
            service.shutdown()
        server.should_exit = True
        if vite_proc is not None:
            _kill_tree(vite_proc.pid)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        import traceback

        err = traceback.format_exc()
        try:
            log_path = os.path.join(APP_DIR, "web_ui_error.log")
            with open(log_path, "a", encoding="utf-8") as f:
                f.write(f"\n[{time.strftime('%Y-%m-%d %H:%M:%S')}]\n{err}\n")
        except Exception:
            pass
        try:
            ctypes.windll.user32.MessageBoxW(
                0,
                f"控制中心启动失败：\n\n{err[-1200:]}",
                "微信 AI 回复助手 · 启动失败",
                0x10,
            )
        except Exception:
            pass
