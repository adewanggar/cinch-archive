<#
.SYNOPSIS
  Converts any high-res transparent PNG logo into all Cinch app & Windows 11 Shell Extension icons.
.EXAMPLE
  powershell -ExecutionPolicy Bypass -File .\scripts\apply-logo.ps1 -InputPng "C:\path\to\cinch-logo.png"
#>
param(
    [Parameter(Mandatory = $true)]
    [string]$InputPng
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path $InputPng)) {
    Write-Error "File tidak ditemukan: $InputPng"
    exit 1
}

Add-Type -AssemblyName System.Drawing
$Root = Split-Path -Parent $PSScriptRoot
$AssetsDir = Join-Path $Root "assets"
$PkgDir = Join-Path $Root "shell-pkg"
$RelDir = Join-Path $Root "target\release"
New-Item -ItemType Directory -Force -Path $AssetsDir, $PkgDir | Out-Null

$src = [System.Drawing.Image]::FromFile((Resolve-Path $InputPng).Path)

function Save-ResizedPng([System.Drawing.Image]$img, [int]$size, [string]$outPath) {
    $bmp = New-Object System.Drawing.Bitmap($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.Clear([System.Drawing.Color]::Transparent)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.CompositingQuality = [System.Drawing.Drawing2D.CompositingQuality]::HighQuality
    $g.DrawImage($img, 0, 0, $size, $size)
    $g.Dispose()
    $bmp.Save($outPath, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

function Get-ResizedPngBytes([System.Drawing.Image]$img, [int]$size) {
    $ms = New-Object System.IO.MemoryStream
    $bmp = New-Object System.Drawing.Bitmap($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.Clear([System.Drawing.Color]::Transparent)
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $g.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
    $g.DrawImage($img, 0, 0, $size, $size)
    $g.Dispose()
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
    $bytes = $ms.ToArray()
    $ms.Dispose()
    return ,$bytes
}

# 1. Save master transparent PNG + Windows 11 Sparse MSIX PNG sizes
Save-ResizedPng $src 512 (Join-Path $AssetsDir "cinch-logo-512.png")
Save-ResizedPng $src 44  (Join-Path $PkgDir "CinchLogo.png")
Save-ResizedPng $src 32  (Join-Path $PkgDir "CinchLogo.altform-unplated_targetsize-32.png")
Save-ResizedPng $src 48  (Join-Path $PkgDir "CinchLogo.altform-unplated_targetsize-48.png")
Save-ResizedPng $src 64  (Join-Path $PkgDir "CinchLogo.altform-unplated_targetsize-64.png")
Save-ResizedPng $src 150 (Join-Path $PkgDir "Square150x150Logo.png")
Save-ResizedPng $src 50  (Join-Path $PkgDir "StoreLogo.png")

# 2. Build multi-resolution PNG-in-ICO (16, 24, 32, 48, 64, 256px)
$icoSizes = @(16, 24, 32, 48, 64, 256)
$pngList = @()
foreach ($s in $icoSizes) {
    $pngList += ,@($s, (Get-ResizedPngBytes $src $s))
}

$icoPath = Join-Path $AssetsDir "cinch.ico"
$fs = [System.IO.File]::Create($icoPath)
$bw = New-Object System.IO.BinaryWriter($fs)
$bw.Write([uint16]0)
$bw.Write([uint16]1)
$bw.Write([uint16]$icoSizes.Count)

$offset = 6 + 16 * $icoSizes.Count
foreach ($entry in $pngList) {
    $s = $entry[0]
    $bytes = $entry[1]
    $dim = if ($s -ge 256) { [byte]0 } else { [byte]$s }
    $bw.Write($dim)
    $bw.Write($dim)
    $bw.Write([byte]0)
    $bw.Write([byte]0)
    $bw.Write([uint16]1)
    $bw.Write([uint16]32)
    $bw.Write([uint32]$bytes.Length)
    $bw.Write([uint32]$offset)
    $offset += $bytes.Length
}
foreach ($entry in $pngList) {
    $bw.Write($entry[1])
}
$bw.Flush()
$bw.Dispose()
$fs.Dispose()
$src.Dispose()

if (Test-Path $RelDir) {
    Copy-Item -Path $icoPath -Destination (Join-Path $RelDir "cinch.ico") -Force
}

Write-Host "Berhasil menerapkan logo baru Cinch ke assets\cinch.ico, target\release\cinch.ico, dan shell-pkg\*.png!" -ForegroundColor Green
Write-Host "Tip: Jalankan ulang .\scripts\register-win11-menu.ps1 agar ikon menu klik kanan Windows Explorer ikut diperbarui." -ForegroundColor Cyan
