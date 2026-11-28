# Unregister Cinch from both HKCU Classic Menu and Windows 11 Modern Context Menu
$Root = Split-Path -Parent $PSScriptRoot
$Cli = Join-Path $Root "target\release\cinch-cli.exe"

if (Test-Path $Cli) {
    & $Cli shell-uninstall
}

$pkg = Get-AppxPackage -Name "Cinch.ShellExtension" -ErrorAction SilentlyContinue
if ($pkg) {
    Remove-AppxPackage -Package $pkg.PackageFullName
    Write-Host "Removed Cinch.ShellExtension Sparse MSIX package." -ForegroundColor Green
} else {
    Write-Host "Cinch.ShellExtension Sparse MSIX package was not installed." -ForegroundColor Gray
}
