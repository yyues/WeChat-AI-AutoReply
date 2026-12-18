@echo off
chcp 65001 >nul
title WeChat AI AutoReply - Build
cd /d "%~dp0"
echo ============================================================
echo  WeChat AI AutoReply - Build
echo  Progress is shown step by step below
echo ============================================================
echo.
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0packaging\build.ps1" %*
if errorlevel 1 (
    echo.
    echo Build failed. Check the log above or build\pyinstaller-build.log
    pause
    exit /b 1
)
echo.
echo Build finished. Press any key to close this window...
pause >nul
