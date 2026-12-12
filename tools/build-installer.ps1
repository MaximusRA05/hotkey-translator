<#
.SYNOPSIS
    Builds the release binary and compiles the Inno Setup installer.

.DESCRIPTION
    1. Runs `cargo build --release` (cargo expected at
       %USERPROFILE%\.cargo\bin\cargo.exe, falling back to PATH).
    2. Locates ISCC.exe in:
         - %ProgramFiles(x86)%\Inno Setup 6\ISCC.exe
         - %LOCALAPPDATA%\Programs\Inno Setup 6\ISCC.exe
         - PATH
    3. Compiles installer\hotkey-translator.iss and prints the output path.

    If Inno Setup is missing, install it (per-user) with:
        winget install --id JRSoftware.InnoSetup -e --silent
#>
[CmdletBinding()]
param()

$ErrorActionPreference = 'Stop'

$repoRoot = Split-Path -Parent $PSScriptRoot
$issPath = Join-Path $repoRoot 'installer\hotkey-translator.iss'
$exePath = Join-Path $repoRoot 'target\release\hotkey-translator.exe'
$iconPath = Join-Path $repoRoot 'assets\icon.ico'
$outputPath = Join-Path $repoRoot 'installer\Output\HotkeyTranslator-Setup.exe'

if (-not (Test-Path -LiteralPath $issPath)) {
    throw "Installer script not found: $issPath"
}

# --- Generate the icon if it is missing -----------------------------------
if (-not (Test-Path -LiteralPath $iconPath)) {
    $makeIcon = Join-Path $PSScriptRoot 'make-icon.ps1'
    if (Test-Path -LiteralPath $makeIcon) {
        Write-Host 'assets\icon.ico not found; running tools\make-icon.ps1 ...'
        & $makeIcon
    }
}

# --- cargo build --release -------------------------------------------------
$cargoExe = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
if (-not (Test-Path -LiteralPath $cargoExe)) {
    $cargoCommand = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if ($null -ne $cargoCommand) {
        $cargoExe = $cargoCommand.Source
    }
    else {
        throw "cargo not found at %USERPROFILE%\.cargo\bin\cargo.exe and not on PATH. Install Rust via https://rustup.rs/"
    }
}

Write-Host "Building release binary: $cargoExe build --release"
& $cargoExe build --release
if ($LASTEXITCODE -ne 0) {
    throw "cargo build --release failed with exit code $LASTEXITCODE"
}

if (-not (Test-Path -LiteralPath $exePath)) {
    throw "Release binary not found after cargo build: $exePath"
}

# --- Locate ISCC.exe --------------------------------------------------------
$isccExe = $null
$candidates = @()

$programFilesX86 = ${env:ProgramFiles(x86)}
if (-not [string]::IsNullOrEmpty($programFilesX86)) {
    $candidates += (Join-Path $programFilesX86 'Inno Setup 6\ISCC.exe')
}
if (-not [string]::IsNullOrEmpty($env:LOCALAPPDATA)) {
    $candidates += (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
}

foreach ($candidate in $candidates) {
    if (Test-Path -LiteralPath $candidate) {
        $isccExe = $candidate
        break
    }
}

if ([string]::IsNullOrEmpty($isccExe)) {
    $isccCommand = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($null -ne $isccCommand) {
        $isccExe = $isccCommand.Source
    }
}

if ([string]::IsNullOrEmpty($isccExe)) {
    throw (
        "Inno Setup 6 (ISCC.exe) not found. Tried: " +
        ($candidates -join '; ') +
        "; and PATH. Install it per-user with: " +
        "winget install --id JRSoftware.InnoSetup -e --silent"
    )
}

# --- Compile the installer --------------------------------------------------
Write-Host "Compiling installer: $isccExe $issPath"
& $isccExe $issPath
if ($LASTEXITCODE -ne 0) {
    throw "ISCC failed with exit code $LASTEXITCODE"
}

if (-not (Test-Path -LiteralPath $outputPath)) {
    throw "Installer was not produced at the expected path: $outputPath"
}

Write-Host "Installer built: $outputPath"
