# -*- mode: python ; coding: utf-8 -*-
"""PyInstaller spec: 控制中心 exe + 后台守护 exe，共享同一 _internal 目录。"""

import os
from importlib.util import find_spec

from PyInstaller.utils.hooks import collect_all, collect_data_files, collect_dynamic_libs

ROOT = os.path.abspath(os.path.join(SPECPATH, ".."))
UI_DIST = os.path.join(ROOT, "ui_web", "dist")
ICON = os.path.join(ROOT, "wechat_proactive_ai.ico")

if not os.path.isfile(os.path.join(UI_DIST, "index.html")):
    raise SystemExit(f"未找到前端构建产物：{UI_DIST}\n请先在 ui_web 目录执行 npm run build")

datas = []
binaries = []
hiddenimports = []


def _merge(result):
    d, b, h = result
    datas.extend(d)
    binaries.extend(b)
    hiddenimports.extend(h)


# pywebview 桌面壳：lib/js 资源 + Windows 平台模块
datas += collect_data_files("webview", subdir="lib")
datas += collect_data_files("webview", subdir="js")
binaries += collect_dynamic_libs("webview")
hiddenimports += [
    "webview",
    "webview.platforms.winforms",
    "webview.platforms.edgechromium",
    "webview.platforms.mshtml",
    "webview.platforms.win32",
    "clr",
]

# pythonnet / clr_loader：.NET 运行时桥接
datas += collect_data_files("pythonnet")
binaries += collect_dynamic_libs("pythonnet")
datas += collect_data_files("clr_loader")
binaries += collect_dynamic_libs("clr_loader")

# wechatauto：数据库引擎 + assets 模板 + silkdec.exe
_merge(collect_all("wechatauto"))

# RapidOCR：config.yaml、onnx 模型及子模块
_merge(collect_all("rapidocr_onnxruntime"))

# 前端静态产物与根目录资源（落到 _MEIPASS，即 _internal）
datas += [
    (UI_DIST, "ui_web/dist"),
    (ICON, "."),
    (os.path.join(ROOT, "wechat_config.example.json"), "."),
]

hiddenimports += [
    "web_service",
    "knowledge_base",
    "media_vision",
    "skills_engine",
    "chat_prompt_builder",
    "wechat_db_engine",
    "wechat_legacy_sender",
    "wechatauto",
    "wechatauto.db",
    "uvicorn.logging",
    "uvicorn.loops.auto",
    "uvicorn.loops.asyncio",
    "uvicorn.protocols.http.auto",
    "uvicorn.protocols.http.h11_impl",
    "uvicorn.protocols.websockets.auto",
    "uvicorn.lifespan.on",
    "uvicorn.lifespan.off",
    "multipart",
    "python_multipart",
]

# 可选依赖按构建环境按需加入，避免无意义的缺失警告
for _mod in (
    "h11",
    "httptools",
    "websockets",
    "wsproto",
    "uvicorn.protocols.websockets.websockets_impl",
    "win32com.client",
):
    try:
        if find_spec(_mod):
            hiddenimports.append(_mod)
    except Exception:
        pass

EXCLUDES = [
    "PySide6",
    "PyQt5",
    "PyQt6",
    "qtpy",
    "gi",
    "cefpython3",
    "wx",
    "tkinter",
    "matplotlib",
    "pandas",
    "scipy",
    "IPython",
    "jupyter",
    "pytest",
    # winsdk/winrt 仅被 wechatauto 的 Windows OCR 兜底懒加载，项目未使用
    "winsdk",
    "winrt",
    "pypinyin",
]

gui = Analysis(
    [os.path.join(ROOT, "web_server.py")],
    pathex=[ROOT],
    binaries=binaries,
    datas=datas,
    hiddenimports=hiddenimports,
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=EXCLUDES,
    noarchive=False,
    optimize=0,
)

bot = Analysis(
    [os.path.join(ROOT, "wechat_ai_bot_dev.py")],
    pathex=[ROOT],
    binaries=[],
    datas=[],
    hiddenimports=[
        "knowledge_base",
        "media_vision",
        "skills_engine",
        "chat_prompt_builder",
        "wechat_db_engine",
        "wechat_legacy_sender",
        "wechatauto",
        "wechatauto.db",
    ],
    hookspath=[],
    hooksconfig={},
    runtime_hooks=[],
    excludes=EXCLUDES,
    noarchive=False,
    optimize=0,
)

gui_pyz = PYZ(gui.pure)
bot_pyz = PYZ(bot.pure)


def _drop_videoio(analysis):
    """OpenCV 视频后端 DLL 仅 VideoCapture 使用，OCR 图片处理不需要。"""
    analysis.binaries = [
        entry for entry in analysis.binaries if "opencv_videoio" not in entry[0].lower()
    ]
    analysis.datas = [
        entry for entry in analysis.datas if "opencv_videoio" not in entry[0].lower()
    ]


_drop_videoio(gui)
_drop_videoio(bot)

gui_exe = EXE(
    gui_pyz,
    gui.scripts,
    [],
    exclude_binaries=True,
    name="微信AI回复助手",
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=False,
    disable_windowed_traceback=False,
    argv_emulation=False,
    target_arch=None,
    codesign_identity=None,
    entitlements_file=None,
    icon=ICON,
)

bot_exe = EXE(
    bot_pyz,
    bot.scripts,
    [],
    exclude_binaries=True,
    name="wechat_ai_bot_dev",
    debug=False,
    bootloader_ignore_signals=False,
    strip=False,
    upx=False,
    console=False,
    disable_windowed_traceback=False,
    argv_emulation=False,
    target_arch=None,
    codesign_identity=None,
    entitlements_file=None,
    icon=ICON,
)

coll = COLLECT(
    gui_exe,
    bot_exe,
    gui.binaries,
    gui.datas,
    bot.binaries,
    bot.datas,
    strip=False,
    upx=False,
    upx_exclude=[],
    name="WeChatAI",
)
