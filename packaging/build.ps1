#Requires -Version 5.1
param(
    [switch]$SkipFrontend,
    [switch]$InstallDeps
)

$ErrorActionPreference = 'Stop'
try {
    [Console]::OutputEncoding = [System.Text.UTF8Encoding]::new()
} catch {}

$Root = Split-Path -Parent $PSScriptRoot
$VenvPython = Join-Path $Root '.venv\Scripts\python.exe'
$IndexHtml = Join-Path $Root 'ui_web\dist\index.html'
$DistDir = Join-Path $Root 'dist'
$WorkDir = Join-Path $Root 'build\pyinstaller'
$SpecFile = Join-Path $PSScriptRoot 'WeChatAI.spec'
$PyLog = Join-Path $Root 'build\pyinstaller-build.log'

$StepNames = @('检查构建环境')
if (-not $SkipFrontend) { $StepNames += '构建前端 (ui_web)' }
$StepNames += 'PyInstaller 打包'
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
Write-Host '微信 AI 自动回复 · 一键打包' -ForegroundColor White
Write-Host ("项目目录：{0}" -f $Root)
Write-Host ("开始时间：{0}" -f $ScriptStart.ToString('yyyy-MM-dd HH:mm:ss'))
if ($SkipFrontend) { Write-Host '已启用 -SkipFrontend：跳过前端构建' -ForegroundColor Yellow }

try {
    # ---------- 1. 环境检查 ----------
    $stepStart = Get-Date
    Write-Step (++$StepIndex) $StepNames[$StepIndex - 1]
    if (-not (Test-Path $VenvPython)) {
        throw "未找到虚拟环境：$VenvPython，请先创建 .venv 并安装 requirements.txt"
    }
    $pyVersion = & $VenvPython -c "import sys; print(sys.version.split()[0])"
    Write-Host ("  Python：{0}（{1}）" -f $pyVersion, $VenvPython)

    if ($InstallDeps) {
        Write-Host '  正在安装 Python 依赖（requirements.txt）...'
        & $VenvPython -m pip install -r (Join-Path $Root 'requirements.txt')
        if ($LASTEXITCODE -ne 0) { throw 'Python 依赖安装失败' }
    }

    & $VenvPython -c 'import PyInstaller' 2>$null
    if ($LASTEXITCODE -ne 0) {
        Write-Host '  未检测到 PyInstaller，正在安装...' -ForegroundColor Yellow
        & $VenvPython -m pip install 'pyinstaller>=6.10'
        if ($LASTEXITCODE -ne 0) { throw 'PyInstaller 安装失败' }
    }
    $pyiVersion = & $VenvPython -c "import PyInstaller; print(PyInstaller.__version__)"
    Write-Host ("  PyInstaller：{0}" -f $pyiVersion)
    Write-StepDone $stepStart

    # ---------- 2. 前端构建 ----------
    if (-not $SkipFrontend) {
        $stepStart = Get-Date
        Write-Step (++$StepIndex) $StepNames[$StepIndex - 1]
        $UiDir = Join-Path $Root 'ui_web'
        $Npm = (Get-Command npm.cmd -ErrorAction SilentlyContinue).Source
        if (-not $Npm) { throw '未找到 npm，请先安装 Node.js' }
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
        throw "未找到前端构建产物：$IndexHtml"
    }

    # ---------- 3. PyInstaller 打包 ----------
    $stepStart = Get-Date
    Write-Step (++$StepIndex) $StepNames[$StepIndex - 1]
    Write-Host '  正在分析依赖并收集文件，首次构建可能需要数分钟，请勿关闭窗口...'
    Write-Host ("  完整日志：{0}" -f $PyLog)
    Write-Host ''

    New-Item -ItemType Directory -Force (Split-Path -Parent $PyLog) | Out-Null
    $env:PYTHONUNBUFFERED = '1'
    $env:PYTHONIOENCODING = 'utf-8'

    $pyiArgs = @(
        '--noconfirm', '--clean', '--log-level', 'INFO',
        '--distpath', $DistDir, '--workpath', $WorkDir, $SpecFile
    )
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        & $VenvPython -m PyInstaller @pyiArgs 2>&1 | Tee-Object -FilePath $PyLog | ForEach-Object {
            $line = [string]$_
            if ($line -match 'ERROR|Traceback|Exception') {
                Write-Host ("  " + $line) -ForegroundColor Red
            } elseif ($line -match 'WARNING: (Library|lib not found|Hidden import)') {
                Write-Host ("  " + $line) -ForegroundColor Yellow
            } elseif ($line -match 'INFO: (Analy|Process|Look|Includ|Extend|Writ|Copy|Creat|Check|Append|Fix|Embed|Remov|Initial|Determ|Collect|Cach|Load|Updat|Warnings|Build|Graph|Running|Patching)') {
                Write-Host ("  " + $line) -ForegroundColor Gray
            }
        }
        $exitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }

    if ($exitCode -ne 0) {
        throw ("PyInstaller 打包失败，请查看日志：{0}" -f $PyLog)
    }
    Write-StepDone $stepStart

    # ---------- 4. 整理产物 ----------
    $stepStart = Get-Date
    Write-Step (++$StepIndex) $StepNames[$StepIndex - 1]
    $OutDir = Join-Path $DistDir 'WeChatAI'
    if (-not (Test-Path $OutDir)) { throw "未找到打包输出目录：$OutDir" }

    Copy-Item (Join-Path $Root 'wechat_config.example.json') $OutDir -Force
    Copy-Item (Join-Path $Root 'wechat_proactive_ai.ico') $OutDir -Force
    $TotalMB = ((Get-ChildItem $OutDir -Recurse -File | Measure-Object Length -Sum).Sum / 1MB)
    Write-Host ("  输出目录：{0}" -f $OutDir)
    Write-Host ("  产物体积：{0:N1} MB" -f $TotalMB)
    Write-Host '  包含：微信AI自动回复.exe、wechat_ai_bot_dev.exe、_internal'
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
    throw
}
