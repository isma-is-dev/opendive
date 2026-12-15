# Reproducible latency benchmark wrapper.
param([int]$Iterations = 500, [string]$Out = "")
$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
Push-Location $root
try {
  if ($Out) {
    cargo run --release -p opendive-cli -- bench latency --iterations $Iterations --json | Out-File -Encoding utf8 $Out
    Write-Host "Saved JSON report to $Out"
  } else {
    cargo run --release -p opendive-cli -- bench latency --iterations $Iterations
  }
} finally {
  Pop-Location
}