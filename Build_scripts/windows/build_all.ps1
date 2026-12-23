$ErrorActionPreference = "Stop"

$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$RepoRoot = Resolve-Path (Join-Path $ScriptDir "..\..")
Set-Location $RepoRoot

Write-Host "`n=== Building AuTHRity System (Windows) ===" -ForegroundColor Cyan

if (-not (Test-Path "apc_engine") -or -not (Test-Path "opcua_server")) {
    Write-Host "ERROR: Must run from project root" -ForegroundColor Red
    exit 1
}

Write-Host "`n--- Building Rust Services (Workspace) ---" -ForegroundColor Yellow
cargo build --release `
    -p authrity-opcua-server `
    -p authrity-apc-engine `
    -p authrity-hmi `
    -p authrity-virtual-plant `
    -p controller_host
if ($LASTEXITCODE -eq 0) {
    Write-Host "All Rust services built successfully" -ForegroundColor Green
} else {
    Write-Host "Rust workspace build failed" -ForegroundColor Red
    exit 1
}

Write-Host "`n--- Building HMI Frontend ---" -ForegroundColor Yellow
Push-Location "hmi\frontend"
try {
    if (-not (Test-Path "node_modules")) {
        Write-Host "Running npm install..." -ForegroundColor Cyan
        npm install
    }
    npm run build
    if ($LASTEXITCODE -eq 0) {
        Write-Host "HMI Frontend built successfully" -ForegroundColor Green
    } else {
        Write-Host "HMI Frontend build failed" -ForegroundColor Red
        Pop-Location
        exit 1
    }
} finally {
    Pop-Location
}

Write-Host "`n=== Build Summary ===" -ForegroundColor Cyan
Write-Host "target\release\authrity-opcua-server.exe" -ForegroundColor Green
Write-Host "target\release\authrity-apc-engine.exe" -ForegroundColor Green
Write-Host "target\release\authrity-hmi.exe" -ForegroundColor Green
Write-Host "target\release\authrity-virtual-plant.exe" -ForegroundColor Green
Write-Host "target\release\controller_host.exe" -ForegroundColor Green
Write-Host "hmi\frontend\dist\" -ForegroundColor Green

Write-Host "`nNext steps:" -ForegroundColor Cyan
Write-Host "1. Run .\Build_scripts\windows\copy_portable.ps1 -OutputDir portable-windows"
Write-Host "2. Run portable-windows\CONFIGURE.ps1 on the target machine"
