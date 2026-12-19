#Requires -Version 5.1
param(
    [switch]$SkipFrontend,
    [switch]$SkipRust
)

$ErrorActionPreference = 'Stop'
try {
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new()
} catch {}

$Root = Split-Path -Parent $PSScriptRoot
$RustDir = Join-Path $Root 'rust'
$UiDir = Join-Path $Root 'ui_web'
$IndexHtml = Join-Path $UiDir 'dist\index.html'
$DistDir = Join-Path $Root 'dist'
$OutDir = Join-Path $DistDir 'WeChatAI'
$BuildDir = Join-Path $Root 'build'
$RustLog = Join-Path $BuildDir 'rust-build.log'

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

$StepNames = @('检查构建环境')
if (-not $SkipFrontend) { $StepNames += '构建前端 (ui_web)' }
if (-not $SkipRust) { $StepNames += '编译 Rust 桌面程序' }
$StepNames += '整理输出产物'
$TotalSteps = $StepNames.Count
$StepIndex = 0
$ScriptStart = Get-Date

function Write-Step([int]$Index, [string]$Text) {
    Write-Host ''
    Write-Host ('=' * 72) -ForegroundColor DarkCyan
    Write-Host ("[{0}/{1}] {2}" -f $Index, $TotalSteps, $Text) -ForegroundColor Cyan
    Write-Host ('=' * 72) -ForegroundColor DarkCyan
}

function Write-StepDone([datetime]$Started) {
    $span = (Get-Date) - $Started
    Write-Host ("  完成，耗时 {0:N1} 秒" -f $span.TotalSeconds) -ForegroundColor Green
}

Write-Host ''
Write-Host '微信 AI 回复助手 · Rust/Tauri 一键构建' -ForegroundColor White
Write-Host ("项目目录：{0}" -f $Root)
Write-Host ("开始时间：{0}" -f $ScriptStart.ToString('yyyy-MM-dd HH:mm:ss'))
if ($SkipFrontend) { Write-Host '已启用 -SkipFrontend：跳过前端构建' -ForegroundColor Yellow }
if ($SkipRust) { Write-Host '已启用 -SkipRust：跳过 Rust 编译' -ForegroundColor Yellow }

try {
    # ---------- 1. 环境检查 ----------
    $stepStart = Get-Date
    Write-Step (++$StepIndex) $StepNames[$StepIndex - 1]

    $Cargo = Find-Cargo
    if (-not $Cargo) {
        throw '未找到 cargo。请先安装 Rust 工具链（https://rustup.rs），并确认 cargo 已加入 PATH。'
    }
    if ($Cargo -ieq 'D:\Rust\cargo\bin\cargo.exe') {
        $env:CARGO_HOME = 'D:\Rust\cargo'
        $env:RUSTUP_HOME = 'D:\Rust\rustup'
    }
    $CargoBin = Split-Path -Parent $Cargo
    $Rustc = Join-Path $CargoBin 'rustc.exe'
    $env:Path = "$CargoBin;$env:Path"

    $cargoVersion = (& $Cargo --version) -join ' '
    Write-Host ("  Cargo：{0}（{1}）" -f $cargoVersion, $Cargo)
    if (Test-Path $Rustc) {
        $rustcVersion = (& $Rustc --version) -join ' '
        Write-Host ("  Rust：{0}" -f $rustcVersion)
    }
    Write-StepDone $stepStart

    # ---------- 2. 前端构建 ----------
    if (-not $SkipFrontend) {
        $stepStart = Get-Date
        Write-Step (++$StepIndex) $StepNames[$StepIndex - 1]
        $NpmCmd = Get-Command npm.cmd -ErrorAction SilentlyContinue
        if (-not $NpmCmd) { throw '未找到 npm，请先安装 Node.js（建议 18+）' }
        $Npm = $NpmCmd.Source
        if (-not (Test-Path (Join-Path $UiDir 'node_modules'))) {
            Write-Host '  首次构建，正在执行 npm install...' -ForegroundColor Yellow
            Push-Location $UiDir
            try {
                & $Npm install
                if ($LASTEXITCODE -ne 0) { throw 'npm install 失败' }
            } finally {
                Pop-Location
            }
        }
        Write-Host '  正在执行 npm run build...'
        Push-Location $UiDir
        try {
            & $Npm run build
            if ($LASTEXITCODE -ne 0) { throw '前端构建失败' }
        } finally {
            Pop-Location
        }
        Write-StepDone $stepStart
    }

    if (-not (Test-Path $IndexHtml)) {
        throw "未找到前端构建产物：$IndexHtml（请去掉 -SkipFrontend 后重新构建）"
    }

    # ---------- 3. Rust 编译 ----------
    $ReleaseExe = Join-Path $RustDir 'target\release\wechat-ai-autoreply.exe'
    if (-not $SkipRust) {
        $stepStart = Get-Date
        Write-Step (++$StepIndex) $StepNames[$StepIndex - 1]
        Write-Host '  正在执行 cargo build --release，首次编译可能需要数分钟，请勿关闭窗口...'
        Write-Host ("  完整日志：{0}" -f $RustLog)
        Write-Host ''
        New-Item -ItemType Directory -Force $BuildDir | Out-Null

        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            & $Cargo build --release --manifest-path (Join-Path $RustDir 'Cargo.toml') 2>&1 | Tee-Object -FilePath $RustLog | ForEach-Object {
                $line = [string]$_
                if ($line -match 'error(\[|:)|failed') {
                    Write-Host ("  " + $line) -ForegroundColor Red
                } elseif ($line -match 'warning:') {
                    Write-Host ("  " + $line) -ForegroundColor Yellow
                } elseif ($line -match 'Compiling|Finished|Building') {
                    Write-Host ("  " + $line) -ForegroundColor Gray
                }
            }
            $exitCode = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevEap
        }
        if ($exitCode -ne 0) {
            throw ("Rust 编译失败，请查看日志：{0}" -f $RustLog)
        }
        if (-not (Test-Path $ReleaseExe)) {
            throw ("未找到编译产物：{0}" -f $ReleaseExe)
        }
        Write-StepDone $stepStart
    } elseif (-not (Test-Path $ReleaseExe)) {
        throw ("未找到 Release 产物：{0}，请去掉 -SkipRust 后重新构建" -f $ReleaseExe)
    }

    # ---------- 4. 整理产物 ----------
    $stepStart = Get-Date
    Write-Step (++$StepIndex) $StepNames[$StepIndex - 1]

    if (Test-Path $OutDir) {
        Remove-Item -LiteralPath $OutDir -Recurse -Force
    }
    New-Item -ItemType Directory -Force (Join-Path $OutDir 'ui_web') | Out-Null

    Copy-Item -LiteralPath $ReleaseExe -Destination (Join-Path $OutDir 'wechat-ai-autoreply.exe') -Force
    Copy-Item -LiteralPath (Join-Path $UiDir 'dist') -Destination (Join-Path $OutDir 'ui_web\dist') -Recurse -Force
    Copy-Item -LiteralPath (Join-Path $Root 'wechat_config.example.json') -Destination $OutDir -Force
    Copy-Item -LiteralPath (Join-Path $Root 'wechat_proactive_ai.ico') -Destination $OutDir -Force
    if (Test-Path (Join-Path $Root 'skills')) {
        Copy-Item -LiteralPath (Join-Path $Root 'skills') -Destination (Join-Path $OutDir 'skills') -Recurse -Force
    }
    New-Item -ItemType Directory -Force (Join-Path $OutDir 'knowledge_base\files') | Out-Null
    New-Item -ItemType Directory -Force (Join-Path $OutDir 'runtime') | Out-Null

    $TotalMB = ((Get-ChildItem $OutDir -Recurse -File | Measure-Object Length -Sum).Sum / 1MB)
    Write-Host ("  输出目录：{0}" -f $OutDir)
    Write-Host ("  产物体积：{0:N1} MB" -f $TotalMB)
    Write-Host '  包含：wechat-ai-autoreply.exe、ui_web\dist、skills、wechat_config.example.json'
    Write-Host '  首次运行：将 wechat_config.example.json 复制为 wechat_config_dev.json 并填写配置。'
    Write-StepDone $stepStart

    $totalSpan = (Get-Date) - $ScriptStart
    Write-Host ''
    Write-Host ('=' * 72) -ForegroundColor Green
    Write-Host '构建成功' -ForegroundColor Green
    Write-Host ("总耗时：{0:N0} 分 {1:N0} 秒" -f [math]::Floor($totalSpan.TotalMinutes), $totalSpan.Seconds)
    Write-Host '运行前请确保已登录 PC 微信 4.x，并提前配置同目录下 wechat_config_dev.json。'
    Write-Host ('=' * 72) -ForegroundColor Green
} catch {
    Write-Host ''
    Write-Host ('构建失败：' + $_.Exception.Message) -ForegroundColor Red
    exit 1
}
