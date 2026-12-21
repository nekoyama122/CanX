$ErrorActionPreference = "Stop"
$RepoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$env:Path = "$env:USERPROFILE\.cargo\bin;" + $env:Path

Write-Host "[1/3] Building CanX Release (Frontend + Rust Tauri v2)..." -ForegroundColor Cyan
Push-Location "$RepoRoot\apps\desktop"
npx tauri build --no-bundle
if ($LASTEXITCODE -ne 0) { Pop-Location; exit $LASTEXITCODE }
Pop-Location

$ExePath = "$RepoRoot\target\release\canx-desktop.exe"
if (-not (Test-Path $ExePath)) {
    throw "Release binary not found at $ExePath"
}

Write-Host "[2/3] Assembling portable package..." -ForegroundColor Cyan
$OutRoot = "$RepoRoot\dist-portable"
$PkgDir = "$OutRoot\CanX-Portable-win64"
$ZipPath = "$OutRoot\CanX-Portable-win64.zip"

if (Test-Path $PkgDir) { Remove-Item -Recurse -Force $PkgDir }
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
New-Item -ItemType Directory -Force -Path $PkgDir | Out-Null

# 1. Main executable
Copy-Item $ExePath "$PkgDir\CanX.exe"

# 2. Python SDK & Worker (excluding __pycache__)
$PyDst = "$PkgDir\python"
New-Item -ItemType Directory -Force -Path $PyDst | Out-Null
Copy-Item -Recurse "$RepoRoot\python\canx_sdk" "$PyDst\canx_sdk"
Copy-Item -Recurse "$RepoRoot\python\canx_worker" "$PyDst\canx_worker"
Get-ChildItem -Path $PyDst -Recurse -Directory -Filter "__pycache__" | Remove-Item -Recurse -Force

# 3. Demo Vehicle project (clean runtime artifacts)
$DemoDst = "$PkgDir\examples\demo_vehicle"
New-Item -ItemType Directory -Force -Path "$PkgDir\examples" | Out-Null
Copy-Item -Recurse "$RepoRoot\examples\demo_vehicle" $DemoDst
if (Test-Path "$DemoDst\.canx") { Remove-Item -Recurse -Force "$DemoDst\.canx" }
if (Test-Path "$DemoDst\.mcp.json") { Remove-Item -Force "$DemoDst\.mcp.json" }
Get-ChildItem -Path $PkgDir -Recurse -Directory -Filter "__pycache__" | Remove-Item -Recurse -Force

# 4. Portable Quick Start Guide
$Guide = @"
CanX 免安装便携版 (Windows x64)
========================================

1. 启动方式
   直接双击本目录下的 CanX.exe 即可运行（无需安装 Rust 或 Node.js）。
   注：Windows 10/11 需具备系统内置 WebView2 Runtime；若需运行 Python ECU 仿真脚本，目标机安装 Python 3.10+ 即可。

2. 连接真实 Vector VN1630 测试步骤
   (1) 确保测试机已安装 Vector Driver Setup (包含 vxlapi64.dll) 并插好 VN1630。
   (2) 双击画布上的 "CAN Channel 1" 模块 -> 点击右上角「扫描硬件」。
   (3) 在「映射设备」中选择检测到的 Vector VN1630 [SN-xxxx] 及目标通道 CH1~CH4。
   (4) 首次接实车建议勾选「只听模式 (Silent Mode)」，确认收包和波特率正常后再取消只听发包。
   (5) 双击所连的 Live CAN 总线检查波特率 / CAN-FD 参数并加载 DBC。
   (6) 点击顶栏「开始测量」，双击 Trace 或示波器查看实时报文与波形；如硬件打开失败可在「运行日志」查看具体 XL_STATUS 错误码。
"@
Set-Content -Path "$PkgDir\使用说明.txt" -Value $Guide -Encoding UTF8

Write-Host "[3/3] Creating ZIP archive..." -ForegroundColor Cyan
Compress-Archive -Path "$PkgDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal

$ExeMB = (Get-Item "$PkgDir\CanX.exe").Length / 1MB
$ZipMB = (Get-Item $ZipPath).Length / 1MB
Write-Host ("Done! CanX.exe = {0:N2} MB, Portable ZIP = {1:N2} MB" -f $ExeMB, $ZipMB) -ForegroundColor Green
Write-Host "Folder: $PkgDir"
Write-Host "Archive: $ZipPath"
