#Requires -Version 5.1
param(
    [switch]$NoLaunch
)

$ErrorActionPreference = 'Stop'
try {
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new()
} catch {}

$Root = Split-Path -Parent $PSScriptRoot
$RustDir = Join-Path $Root 'rust'
$UiDir = Join-Path $Root 'ui_web'
$IndexHtml = Join-Path $UiDir 'dist\index.html'
$ReleaseExe = Join-Path $RustDir 'target\release\wechat-ai-autoreply.exe'

function Find-Cargo {
    $cmd = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $candidates = @()
    if ($env:CARGO_HOME) { $candidates += (Join-Path $env:CARGO_HOME 'bin\cargo.exe') }
    $candidates += 'D:\Rust\cargo\bin\cargo.exe'
    $candidates += (Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe')
    foreach ($c in $candidates) {
        if (Test-Path $c) { return $c }
    }
    return $null
}

function Find-Npm {
    $cmd = Get-Command npm.cmd -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $cmd = Get-Command npm -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    return $null
}

function Get-NewestWriteTime([string[]]$Paths, [string[]]$RecurseDirs = @()) {
    $latest = [datetime]::MinValue
    foreach ($p in $Paths) {
        if (-not (Test-Path -LiteralPath $p)) { continue }
        $item = Get-Item -LiteralPath $p -ErrorAction SilentlyContinue
        if ($item -and $item.LastWriteTimeUtc -gt $latest) { $latest = $item.LastWriteTimeUtc }
    }
    foreach ($d in $RecurseDirs) {
        if (-not (Test-Path -LiteralPath $d)) { continue }
        foreach ($f in (Get-ChildItem -LiteralPath $d -Recurse -File -ErrorAction SilentlyContinue)) {
            if ($f.LastWriteTimeUtc -gt $latest) { $latest = $f.LastWriteTimeUtc }
        }
    }
    return $latest
}

function Test-UiNeedsBuild {
    if (-not (Test-Path -LiteralPath $IndexHtml)) { return $true }
    $distTime = (Get-Item -LiteralPath $IndexHtml).LastWriteTimeUtc
    $srcTime = Get-NewestWriteTime -Paths @(
        (Join-Path $UiDir 'index.html'),
        (Join-Path $UiDir 'package.json'),
        (Join-Path $UiDir 'package-lock.json'),
        (Join-Path $UiDir 'vite.config.ts'),
        (Join-Path $UiDir 'vite.config.js'),
        (Join-Path $UiDir 'tsconfig.json')
    ) -RecurseDirs @(
        (Join-Path $UiDir 'src'),
        (Join-Path $UiDir 'public')
    )
    return $srcTime -gt $distTime
}

function Test-RustNeedsBuild {
    if (-not (Test-Path -LiteralPath $ReleaseExe)) { return $true }
    $exeTime = (Get-Item -LiteralPath $ReleaseExe).LastWriteTimeUtc
    $srcTime = Get-NewestWriteTime -Paths @(
        (Join-Path $RustDir 'Cargo.toml'),
        (Join-Path $RustDir 'Cargo.lock'),
        (Join-Path $RustDir 'build.rs'),
        (Join-Path $RustDir 'tauri.conf.json')
    ) -RecurseDirs @(
        (Join-Path $RustDir 'src'),
        (Join-Path $RustDir 'capabilities'),
        (Join-Path $RustDir 'permissions'),
        (Join-Path $RustDir 'icons'),
        (Join-Path $RustDir 'gen')
    )
    return $srcTime -gt $exeTime
}

try {
    Write-Host ''
    Write-Host '微信 AI 回复助手 · 启动' -ForegroundColor White
    Write-Host ''

    $uiBuilt = $false
    $rustBuilt = $false

    if (Test-UiNeedsBuild) {
        $Npm = Find-Npm
        if (-not $Npm) {
            throw '检测到前端源码有更新（或前端未构建），但未找到 npm。请先安装 Node.js（建议 18+）。'
        }
        if (-not (Test-Path (Join-Path $UiDir 'node_modules'))) {
            Write-Host '[INFO] 首次构建，正在执行 npm install...' -ForegroundColor Yellow
            Push-Location $UiDir
            try {
                & $Npm install
                if ($LASTEXITCODE -ne 0) { throw 'npm install 失败' }
            } finally {
                Pop-Location
            }
        }
        Write-Host '[INFO] 检测到前端源码有更新，正在重新构建 ui_web...' -ForegroundColor Yellow
        Push-Location $UiDir
        try {
            & $Npm run build
            if ($LASTEXITCODE -ne 0) { throw '前端构建失败' }
        } finally {
            Pop-Location
        }
        $uiBuilt = $true
    }

    if (Test-RustNeedsBuild) {
        $Cargo = Find-Cargo
        if (-not $Cargo) {
            throw '检测到 Rust 源码有更新（或未编译 release），但未找到 cargo。请先安装 Rust 工具链。'
        }
        if ($Cargo -ieq 'D:\Rust\cargo\bin\cargo.exe') {
            $env:CARGO_HOME = 'D:\Rust\cargo'
            $env:RUSTUP_HOME = 'D:\Rust\rustup'
        }
        $env:Path = "$(Split-Path -Parent $Cargo);$env:Path"
        Write-Host '[INFO] 检测到 Rust 源码有更新，正在重新编译 release（可能需要数分钟）...' -ForegroundColor Yellow
        & $Cargo build --release --manifest-path (Join-Path $RustDir 'Cargo.toml')
        if ($LASTEXITCODE -ne 0) { throw 'Rust 编译失败' }
        $rustBuilt = $true
    }

    if (-not $uiBuilt -and -not $rustBuilt) {
        Write-Host '[INFO] 前后端构建产物均已是最新，跳过构建。' -ForegroundColor DarkGray
    }

    if ($NoLaunch) {
        Write-Host '[INFO] 已跳过启动（-NoLaunch）。' -ForegroundColor DarkGray
        exit 0
    }

    if (-not (Test-Path -LiteralPath $ReleaseExe)) {
        throw "未找到可执行文件：$ReleaseExe"
    }

    # 关闭正在运行的旧实例，避免旧进程占用端口或复用旧页面缓存。
    $olds = @(Get-Process -Name 'wechat-ai-autoreply' -ErrorAction SilentlyContinue)
    if ($olds.Count -gt 0) {
        Write-Host '[INFO] 正在关闭已运行的控制中心实例...' -ForegroundColor Yellow
        foreach ($p in $olds) {
            try { $p.CloseMainWindow() | Out-Null } catch {}
        }
        $deadline = (Get-Date).AddSeconds(3)
        while ((Get-Process -Name 'wechat-ai-autoreply' -ErrorAction SilentlyContinue) -and ((Get-Date) -lt $deadline)) {
            Start-Sleep -Milliseconds 200
        }
        foreach ($p in @(Get-Process -Name 'wechat-ai-autoreply' -ErrorAction SilentlyContinue)) {
            try { Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue } catch {}
        }
        Start-Sleep -Milliseconds 800
    }

    Write-Host '[INFO] 启动控制中心...' -ForegroundColor Green
    Start-Process -FilePath $ReleaseExe -WorkingDirectory $Root
} catch {
    Write-Host ''
    Write-Host ('启动失败：' + $_.Exception.Message) -ForegroundColor Red
    exit 1
}
