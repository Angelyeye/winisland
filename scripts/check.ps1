# Run every check the CI runs. Usage: pwsh scripts/check.ps1
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

Write-Host '== web: install + typecheck + build ==' -ForegroundColor Cyan
Push-Location web
try {
  npm ci --no-audit --no-fund
  npm run build
} finally { Pop-Location }

Write-Host '== rust: workspace tests ==' -ForegroundColor Cyan
cargo build -p winisland-hook
New-Item -ItemType Directory -Force (Join-Path $root 'crates/app/binaries') | Out-Null
Copy-Item (Join-Path $root 'target/debug/winisland-hook.exe') `
  (Join-Path $root 'crates/app/binaries/winisland-hook-x86_64-pc-windows-msvc.exe') -Force
cargo test --workspace --all-targets

Write-Host '== dsh plugin: node --test ==' -ForegroundColor Cyan
Push-Location packages/dsh-plugin
try { node --test } finally { Pop-Location }

Write-Host '== vscode extension: node --test ==' -ForegroundColor Cyan
Push-Location packages/vscode-ext
try { node --test } finally { Pop-Location }

Write-Host 'All checks passed.' -ForegroundColor Green
