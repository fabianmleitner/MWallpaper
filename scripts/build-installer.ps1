<#
.SYNOPSIS
    Compiles the x64 Windows installer (dist\MWallpaper-Setup-2.0.2-x64.exe) using Inno Setup 6.
.PARAMETER SkipBuild
    Skip running cargo build --release if target\release\MWallpaper.exe already exists.
#>
param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$repoRoot = Split-Path -Parent $PSScriptRoot

Push-Location $repoRoot
try {
    $exePath = Join-Path $repoRoot "target\release\MWallpaper.exe"
    if (-not $SkipBuild -or -not (Test-Path $exePath)) {
        $shimExe = Join-Path $repoRoot "target\fxc-shim.exe"
        if (-not (Test-Path $shimExe)) {
            New-Item -ItemType Directory -Force -Path (Join-Path $repoRoot "target") | Out-Null
            gcc -O2 (Join-Path $repoRoot "scripts\fxc-shim.c") -o $shimExe
        }
        $env:GPUI_FXC_PATH = $shimExe
        Write-Host "==> Building release binary with pre-compiled embedded HLSL shaders..." -ForegroundColor Cyan
        cargo build --release
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build --release failed with exit code $LASTEXITCODE"
        }
    }

    $isccCandidates = @(
        (Get-Command iscc -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source -ErrorAction SilentlyContinue),
        "C:\Program Files (x86)\Inno Setup 6\ISCC.exe",
        "C:\Program Files\Inno Setup 6\ISCC.exe",
        (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe")
    ) | Where-Object { $_ -and (Test-Path $_) }

    $iscc = $isccCandidates | Select-Object -First 1
    if (-not $iscc) {
        throw "Inno Setup 6 (ISCC.exe) not found. Install it via: winget install JRSoftware.InnoSetup"
    }

    $issFile = Join-Path $repoRoot "installer\MWallpaper.iss"
    Write-Host "==> Compiling x64 Windows installer with Inno Setup..." -ForegroundColor Cyan
    & $iscc $issFile
    if ($LASTEXITCODE -ne 0) {
        throw "Inno Setup compiler failed with exit code $LASTEXITCODE"
    }

    $setupExe = Join-Path $repoRoot "dist\MWallpaper-Setup-2.0.2-x64.exe"
    if (Test-Path $setupExe) {
        $sizeMb = [math]::Round((Get-Item $setupExe).Length / 1MB, 2)
        $hash = (Get-FileHash $setupExe -Algorithm SHA256).Hash.ToLower()
        Set-Content -Path "$setupExe.sha256" -Value "$hash  MWallpaper-Setup-2.0.2-x64.exe" -NoNewline
        Write-Host ""
        Write-Host "Installer built: $setupExe ($sizeMb MB)" -ForegroundColor Green
    }
} finally {
    Pop-Location
}
