# 在仓库根目录执行：.\src-gpui\run.ps1
# 把构建产物放到仓库根的 target/，与 capture.ps1 的默认 exe 路径保持一致。
$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
$env:CARGO_TARGET_DIR = Join-Path $root "target"
& cargo run --manifest-path (Join-Path $PSScriptRoot "Cargo.toml") @args
