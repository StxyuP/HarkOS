<#
.SYNOPSIS
  Build HarkOS (release) and place the ready-to-run HarkOS.exe at the repository root.
#>
param(
  [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

if (Test-Path "C:\Users\gugmn\.cargo\bin") {
  $env:PATH = "C:\Users\gugmn\.cargo\bin;$env:PATH"
  $env:RUSTUP_HOME = "C:\Users\gugmn\.rustup"
  $env:CARGO_HOME = "C:\Users\gugmn\.cargo"
}

if (Get-Command node -ErrorAction SilentlyContinue) {
  Write-Host "[0/3] Running JS syntax checks..." -ForegroundColor Cyan
  foreach ($js in @("desktop\dist\orb-modes.js", "desktop\dist\orb-app.js", "desktop\dist\orb-engine.js")) {
    node --check "$root\$js"
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  }
}

$smallFonts = Select-String -Path "$root\desktop\dist\orb.css" -Pattern "font-size:\s*1[01](\.\d+)?px"
if ($smallFonts) {
  Write-Error ("orb.css contains font-size below 12px:`n" + ($smallFonts | ForEach-Object { "  $($_.Filename):$($_.LineNumber): $($_.Line.Trim())" } | Out-String))
  exit 1
}

if (-not $SkipTests) {
  Write-Host "[1/3] Running Rust tests (hark-core + harkos-desktop)..." -ForegroundColor Cyan
  cargo test --manifest-path native\hark-core\Cargo.toml --lib live::
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  cargo test --manifest-path native\hark-core\Cargo.toml --test pipe
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  cargo test --manifest-path desktop\src-tauri\Cargo.toml --lib
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

Write-Host "[2/3] Building HarkOS release binary..." -ForegroundColor Cyan
Stop-Process -Name "HarkOS","harkos-desktop" -Force -ErrorAction SilentlyContinue
cargo build --release --manifest-path desktop\src-tauri\Cargo.toml --bin harkos-desktop
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

Write-Host "[3/3] Deploying HarkOS.exe to repository root..." -ForegroundColor Cyan
Copy-Item -Force "desktop\src-tauri\target\release\harkos-desktop.exe" "$root\HarkOS.exe"
# Ensure Medium integrity so Windows launches HarkOS with full user WebView2 & UIA access
icacls "$root\HarkOS.exe" /setintegritylevel M | Out-Null
if (Test-Path "desktop\src-tauri\target\debug") {
  Copy-Item -Force "desktop\src-tauri\target\release\harkos-desktop.exe" "desktop\src-tauri\target\debug\harkos-desktop.exe"
  icacls "desktop\src-tauri\target\debug\harkos-desktop.exe" /setintegritylevel M | Out-Null
}
$info = Get-Item "$root\HarkOS.exe"
if (Get-Command cargo-sweep -ErrorAction SilentlyContinue) {
  Write-Host "[cleanup] Sweeping build artifacts older than 3 days..." -ForegroundColor DarkCyan
  cargo sweep --time 3 --recursive $root
}
Write-Host ("Done! Ready to launch: {0} ({1:N1} MB)" -f $info.FullName, ($info.Length / 1MB)) -ForegroundColor Green
