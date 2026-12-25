<#
.SYNOPSIS
  Test and build the HarkOS MCP tool core (`native/hark-core/target/release/hark-core.exe`).
#>
param(
  [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $MyInvocation.MyCommand.Path
Set-Location $root

if (Test-Path "$env:USERPROFILE\.cargo\bin") {
  $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
  $env:RUSTUP_HOME = "$env:USERPROFILE\.rustup"
  $env:CARGO_HOME = "$env:USERPROFILE\.cargo"
}

$scratch = Join-Path ([System.IO.Path]::GetTempPath()) "hark-build-$PID"
New-Item -ItemType Directory -Force -Path $scratch | Out-Null
$prevHarkHome = $env:HARK_HOME
$env:HARK_HOME = $scratch

try {
  if (-not $SkipTests) {
    Write-Host "[1/2] Running Rust tests (hark-core)..." -ForegroundColor Cyan
    cargo test --manifest-path native\hark-core\Cargo.toml
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
  }

  Write-Host "[2/2] Building hark-core release binary..." -ForegroundColor Cyan
  $binPath = Join-Path $root "native\hark-core\target\release\hark-core.exe"
  $running = Get-Process -Name "hark-core" -ErrorAction SilentlyContinue
  if ($running) {
    Write-Warning "hark-core.exe is currently running (PID(s): $($running.Id -join ', ')). Close MCP clients holding it if linking fails with access denied."
  }
  cargo build --release --manifest-path native\hark-core\Cargo.toml --bin hark-core
  if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

  # Ensure Medium integrity so UIA and desktop capture work from MCP hosts.
  icacls $binPath /setintegritylevel M | Out-Null
  $info = Get-Item $binPath
  Write-Host ("Done! Ready for MCP: {0} ({1:N2} MB, {2})" -f $info.FullName, ($info.Length / 1MB), $info.LastWriteTime.ToString("yyyy-MM-dd HH:mm:ss")) -ForegroundColor Green
}
finally {
  if ($null -eq $prevHarkHome) {
    Remove-Item Env:HARK_HOME -ErrorAction SilentlyContinue
  } else {
    $env:HARK_HOME = $prevHarkHome
  }
  Remove-Item -Recurse -Force $scratch -ErrorAction SilentlyContinue
}
