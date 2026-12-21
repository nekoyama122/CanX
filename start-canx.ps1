# Launch CanX Desktop Workbench (auto-configures Rust Cargo PATH)
$ErrorActionPreference = "Stop"
if (Test-Path "$env:USERPROFILE\.cargo\bin") {
    $env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"
}
Set-Location $PSScriptRoot
Write-Host "Starting CanX Desktop Workbench..." -ForegroundColor Cyan
npm run dev
