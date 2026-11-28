# Register Cinch in BOTH the classic Explorer menu (HKCU) AND the Windows 11 Modern Context Menu
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
$ReleaseDir = Join-Path $Root "target\release"
$Manifest = Join-Path $Root "shell-pkg\AppxManifest.xml"
$Cli = Join-Path $ReleaseDir "cinch-cli.exe"
$Exe = Join-Path $ReleaseDir "cinch.exe"
$Dll = Join-Path $ReleaseDir "cinch_ext.dll"
$IcoSrc = Join-Path $Root "assets\cinch.ico"
$IcoDst = Join-Path $ReleaseDir "cinch.ico"

if (-not (Test-Path $Exe) -or -not (Test-Path $Dll)) {
    Write-Error "Build release first: cargo build --release --workspace"
    exit 1
}

# Ensure cinch.ico and cinch-doc.ico sit right next to cinch.exe and cinch_ext.dll
Copy-Item -Path $IcoSrc -Destination $IcoDst -Force
$DocIcoSrc = Join-Path $Root "assets\cinch-doc.ico"
if (Test-Path $DocIcoSrc) {
    Copy-Item -Path $DocIcoSrc -Destination (Join-Path $ReleaseDir "cinch-doc.ico") -Force
}

# 1. Register cascaded HKCU Classic Menu ("Cinch >" under Show more options)
Write-Host "[1/2] Installing cascaded HKCU Explorer context menu..." -ForegroundColor Cyan
& $Cli shell-install

# 2. Register Windows 11 Modern Top-Level Context Menu via Sparse MSIX Package
Write-Host "`n[2/2] Registering Windows 11 Modern Context Menu (Sparse MSIX)..." -ForegroundColor Cyan
$devMode = (Get-ItemProperty "HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock" -ErrorAction SilentlyContinue).AllowDevelopmentWithoutDevLicense
if ($devMode -ne 1) {
    Write-Host ""
    Write-Host "NOTE: Windows Developer Mode is currently OFF." -ForegroundColor Yellow
    Write-Host "Windows 11 requires Developer Mode ON (or a trusted code-signing certificate) to register an unsigned Sparse MSIX package for the top-level modern context menu." -ForegroundColor Yellow
    Write-Host ""
    Write-Host "Quick 2-step activation:" -ForegroundColor Green
    Write-Host "  1. Open Windows Settings -> System -> For developers -> turn ON 'Developer Mode'"
    Write-Host "     (Shortcut: run `Start-Process ms-settings:developers`)"
    Write-Host "  2. Run this script again:"
    Write-Host "     powershell -ExecutionPolicy Bypass -File `"$PSCommandPath`""
    Write-Host ""
    Write-Host "Meanwhile, the cascaded 'Cinch >' menu is ALREADY active under Right-Click -> Show more options!" -ForegroundColor Cyan
    exit 0
}

# Remove previous registration if present
Get-AppxPackage -Name "Cinch.ShellExtension" -ErrorAction SilentlyContinue | Remove-AppxPackage -ErrorAction SilentlyContinue

Add-AppxPackage -Register $Manifest -ExternalLocation $ReleaseDir
Write-Host "`nSUCCESS! 'Cinch >' is now registered directly in the Windows 11 Modern Context Menu!" -ForegroundColor Green
Write-Host "Tip: If Explorer does not show it immediately, restart File Explorer from Task Manager (or run: Stop-Process -Name explorer)." -ForegroundColor Gray
