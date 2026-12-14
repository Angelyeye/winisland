# Build WinIsland release artifacts: NSIS installer + portable ZIP.
#
# Usage:
#   pwsh scripts/prepare-release.ps1                # full build
#   pwsh scripts/prepare-release.ps1 -SkipWeb       # reuse existing web/dist
#   pwsh scripts/prepare-release.ps1 -PortableOnly  # no NSIS bundling
param(
  [switch]$SkipWeb,
  [switch]$PortableOnly
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Set-Location $root

if (-not $SkipWeb) {
  Write-Host '== web build ==' -ForegroundColor Cyan
  Push-Location web
  try {
    npm ci --no-audit --no-fund
    npm run build
  } finally { Pop-Location }
}

Write-Host '== helper release build ==' -ForegroundColor Cyan
cargo build --release -p winisland-hook
Write-Host '== VS Code extension package ==' -ForegroundColor Cyan
Push-Location (Join-Path $root 'packages/vscode-ext')
try { node scripts/build-vsix.mjs } finally { Pop-Location }
$sidecarDir = Join-Path $root 'crates/app/binaries'
New-Item -ItemType Directory -Force $sidecarDir | Out-Null
Copy-Item (Join-Path $root 'target/release/winisland-hook.exe') `
  (Join-Path $sidecarDir 'winisland-hook-x86_64-pc-windows-msvc.exe') -Force

# Always recompile the app crate so the freshly built frontend, fonts and icons
# are embedded even when Rust sources did not change since the previous build.
Write-Host '== clean app crate (re-embed frontend assets) ==' -ForegroundColor Cyan
cargo clean -p winisland | Out-Null

if ($PortableOnly) {
  Write-Host '== app release build (portable) ==' -ForegroundColor Cyan
  cargo build --release -p winisland
} else {
  Write-Host '== tauri build (app + NSIS) ==' -ForegroundColor Cyan
  $tauri = Join-Path $root 'web/node_modules/.bin/tauri.cmd'
  if (-not (Test-Path $tauri)) {
    throw 'Tauri CLI is missing. Run "npm ci" in web/ first (or pass -SkipWeb after installing).'
  }
  Push-Location (Join-Path $root 'crates/app')
  try { & $tauri build --bundles nsis } finally { Pop-Location }
}

$version = (Get-Content (Join-Path $root 'crates/app/tauri.conf.json') -Raw | ConvertFrom-Json).version
$artifacts = Join-Path $root 'artifacts'
$stage = Join-Path $root 'target/portable/WinIsland'
if (Test-Path $artifacts) { Get-ChildItem $artifacts -File | Remove-Item -Force }
New-Item -ItemType Directory -Force $artifacts | Out-Null
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
New-Item -ItemType Directory -Force $stage | Out-Null
Copy-Item (Join-Path $root 'target/release/winisland.exe') $stage
Copy-Item (Join-Path $root 'target/release/winisland-hook.exe') $stage
foreach ($doc in 'README.md', 'LICENSE', 'THIRD_PARTY_NOTICES.md') {
  Copy-Item (Join-Path $root $doc) $stage
}
$stageLicenses = Join-Path $stage 'licenses'
New-Item -ItemType Directory -Force -Path $stageLicenses | Out-Null
Get-ChildItem (Join-Path $root 'web/public/fonts/LICENSE-*.txt') | ForEach-Object { Copy-Item $_.FullName $stageLicenses -Force }
$vsix = Get-ChildItem (Join-Path $root 'packages/vscode-ext/dist/*.vsix') -ErrorAction SilentlyContinue
foreach ($file in $vsix) { Copy-Item $file.FullName $stage -Force; Copy-Item $file.FullName $artifacts -Force }
$zip = Join-Path $artifacts "WinIsland-$version-windows-x64-portable.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
Compress-Archive -Path $stage -DestinationPath $zip
if (-not $PortableOnly) {
  $installer = Get-ChildItem (Join-Path $root 'target/release/bundle/nsis/*.exe') -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
  if ($installer) { Copy-Item $installer.FullName $artifacts -Force }
  else { Write-Warning 'NSIS installer was not produced; portable ZIP is still available.' }
}
Write-Host 'Artifacts:' -ForegroundColor Green
Get-ChildItem $artifacts | Select-Object Name, Length, LastWriteTime | Format-Table -AutoSize
