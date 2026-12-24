# Builds dist\valset.exe and dist\valset-setup.exe.
#   .\build.ps1            exe + setup
#   .\build.ps1 -NoSetup   exe only
# Needs Rust (https://rustup.rs); the setup needs Inno Setup 6 (https://jrsoftware.org/isdl.php).
# The version comes from Cargo.toml.
param([switch]$NoSetup)
$ErrorActionPreference = "Stop"
Set-Location $PSScriptRoot

$version = (Select-String -Path Cargo.toml -Pattern '^version = "(.+?)"').Matches[0].Groups[1].Value
Write-Host "valset $version" -ForegroundColor Cyan

# the C runtime goes into the exe, so it runs on a PC without the Visual C++ package
$env:RUSTFLAGS = "-C target-feature=+crt-static"
cargo build --release --locked
if ($LASTEXITCODE) { throw "cargo build failed" }
New-Item -ItemType Directory -Force dist | Out-Null
Copy-Item target\release\valset.exe dist\valset.exe -Force

# piped, because PowerShell only waits for a windowed program when its output goes somewhere
$out = (& .\dist\valset.exe --version | Out-String).Trim()
if ($out -ne "valset $version") { throw "dist\valset.exe says '$out', expected 'valset $version'" }
Write-Host "built dist\valset.exe" -ForegroundColor Green

if ($NoSetup) { return }
$iscc = @("${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe", "$env:ProgramFiles\Inno Setup 6\ISCC.exe",
          "$env:LOCALAPPDATA\Programs\Inno Setup 6\ISCC.exe") | Where-Object { Test-Path $_ } | Select-Object -First 1
if (-not $iscc) { $iscc = (Get-Command iscc -ErrorAction SilentlyContinue).Source }
if (-not $iscc) { throw "Inno Setup 6 isn't installed (https://jrsoftware.org/isdl.php). Use -NoSetup for just the exe." }
& $iscc /Q "/DAppVersion=$version" installer\valset.iss
if ($LASTEXITCODE) { throw "Inno Setup failed" }
Write-Host "built dist\valset-setup.exe" -ForegroundColor Green
