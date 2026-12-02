# Compila l'eseguibile e crea l'installer MSI in ..\dist
# Uso:  powershell -ExecutionPolicy Bypass -File build.ps1
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot
$dist = Join-Path $PSScriptRoot '..\dist'
New-Item -ItemType Directory -Force $dist | Out-Null

cargo build --release
if ($LASTEXITCODE -ne 0) { throw "cargo build non riuscito" }

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $PSScriptRoot 'target' }
Copy-Item (Join-Path $target 'release\mappa-del-cielo.exe') $dist -Force

wix build installer\mappa-del-cielo.wxs -d "DistDir=$dist" -o (Join-Path $dist 'MappaDelCielo-1.0.0.msi')
if ($LASTEXITCODE -ne 0) { throw "wix build non riuscito" }

Write-Host "Pronto: $dist\MappaDelCielo-1.0.0.msi"
