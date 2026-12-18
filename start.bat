@echo off
cd /d "%~dp0"
if not exist ".venv\Scripts\pythonw.exe" (
    echo [ERROR] Virtual environment .venv not found.
    echo Please run:
    echo   py -3.12 -m venv .venv
    echo   .venv\Scripts\pip install -r requirements.txt -i https://pypi.tuna.tsinghua.edu.cn/simple
    pause
    exit /b 1
)
if not exist "ui_web\node_modules" (
    echo Installing frontend dependencies...
    pushd ui_web
    call npm install
    popd
)
start "" ".venv\Scripts\pythonw.exe" "web_server.py"
