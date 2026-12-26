# 用 GPUI Kit 的无头 driver 生成演示截图（1440×900 + 1000×680）。
# 不需要活动桌面会话（PrintWindow 在 Disc 会话下对 GPU 窗口会返回黑图）。
# 依赖：`cargo build --features driver` 已可用；脚本会自行构建并跑完退出。
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$exe = Join-Path $root "target\debug\mihome-gpui.exe"

$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = Join-Path $root "target"
$cargo = Join-Path $env:USERPROFILE ".cargo\bin\cargo.exe"
$build = & $cargo build --manifest-path (Join-Path $PSScriptRoot "Cargo.toml") --features driver 2>&1
if ($LASTEXITCODE -ne 0) {
  $build | Select-Object -Last 20 | Write-Output
  throw "cargo build --features driver failed"
}

# 独立数据目录：从登录页开始走演示流程，不接触真实会话/设置。
$demoData = Join-Path $root "target\demo-data"
if (Test-Path $demoData) { Remove-Item -LiteralPath $demoData -Recurse -Force -ErrorAction SilentlyContinue }
$env:MIHOME_DATA_DIR = $demoData
$env:MIHOME_GPUI_NO_MICA = "1"
$env:GPUI_KIT_DRIVER = "stdin"
$env:GPUI_KIT_DRIVER_SIZE = "1440x900"

$shots = (Join-Path $PSScriptRoot "screens").Replace("\", "/")
$lines = @(
  "windows",
  "wait 2500",
  "screenshot $shots/login.png",
  "click 1057 285",
  "wait 500",
  "screenshot $shots/login-password.png",
  "click 749 285",
  "wait 500",
  "click 1146 223",
  "wait 3800",
  "screenshot $shots/overview.png",
  "move 700 700",
  "wait 700",
  "screenshot $shots/overview-hover.png",
  "move 250 175",
  "wait 700",
  "screenshot $shots/overview-hover-vital.png",
  "move 700 300",
  "wait 300",
  "click 140 370",
  "wait 500",
  "screenshot $shots/focus-plug.png",
  "move 800 600",
  "wait 700",
  "screenshot $shots/focus-plug-hover.png",
  "click 140 444",
  "wait 500",
  "screenshot $shots/focus-band.png",
  "click 140 518",
  "wait 500",
  "screenshot $shots/focus-charger.png",
  "click 140 296",
  "wait 500",
  "click 101 67",
  "wait 500",
  "screenshot $shots/devices.png",
  "click 163 67",
  "wait 700",
  "screenshot $shots/health.png",
  "move 350 430",
  "wait 700",
  "screenshot $shots/health-hover.png",
  "click 1333 120",
  "wait 800",
  "screenshot $shots/health-90.png",
  "click 1247 120",
  "wait 800",
  "screenshot $shots/health-7.png",
  "click 1287 120",
  "wait 500",
  "click 213 67",
  "wait 500",
  "screenshot $shots/energy.png",
  "click 268 67",
  "wait 500",
  "screenshot $shots/settings.png",
  "resize 1000 680",
  "wait 900",
  "click 41 67",
  "wait 500",
  "screenshot $shots/compact-overview.png",
  "click 120 380",
  "wait 500",
  "screenshot $shots/compact-focus-band.png",
  "click 120 254",
  "wait 500",
  "move 600 552",
  "wait 700",
  "screenshot $shots/compact-overview-hover.png",
  "move 600 300",
  "wait 300",
  "click 101 67",
  "wait 500",
  "screenshot $shots/compact-devices.png",
  "click 163 67",
  "wait 500",
  "screenshot $shots/compact-health.png",
  "click 213 67",
  "wait 500",
  "screenshot $shots/compact-energy.png",
  "click 268 67",
  "wait 500",
  "screenshot $shots/compact-settings.png",
  "quit"
)

$log = Join-Path $PSScriptRoot "driver.log"
try {
  $lines | & $exe *> $log
  $code = $LASTEXITCODE
  $text = Get-Content -LiteralPath $log -Raw -ErrorAction SilentlyContinue
  $bad = ($text -split "`n") | Where-Object { $_ -match '"ok":false' }
  $shotsDone = ($text -split "`n") | Where-Object { $_ -match '"path":' }
  Write-Output ("driver exit=$code screenshots=$($shotsDone.Count) errors=$($bad.Count)")
  if ($code -ne 0) { throw "driver exited with $code" }
  if ($bad) { $bad | Write-Output; throw "driver reported errors" }
  if ($shotsDone.Count -lt $lines.Where({ $_ -like "screenshot *" }).Count) { throw "not all screenshots were written" }
} finally {
  Remove-Item Env:MIHOME_DATA_DIR, Env:MIHOME_GPUI_NO_MICA, Env:GPUI_KIT_DRIVER, Env:GPUI_KIT_DRIVER_SIZE -ErrorAction SilentlyContinue
  if (Test-Path $log) { Remove-Item -LiteralPath $log -Force -ErrorAction SilentlyContinue }
}
Write-Output "done"
