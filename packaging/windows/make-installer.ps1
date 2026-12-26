<#
.SYNOPSIS
  Build the (unsigned) MindVault Windows installer with Inno Setup 6.

.DESCRIPTION
  Locates ISCC.exe (env:ISCC, PATH, or the standard Inno Setup 6 install
  dirs -- GitHub's windows-latest image ships Inno Setup), validates the
  staged payload, and compiles packaging/windows/mindvault.iss to
  <OutputDir>\mindvault-<Version>-windows-x86_64-setup.exe.

  Unsigned unless CI signing is configured (docs/signing.md): the
  workflow signs the payload .exes before packaging and this
  installer after it is built; expect a SmartScreen warning when
  unsigned, verify against SHA256SUMS. See mindvault.iss.

.EXAMPLE
  ./packaging/windows/make-installer.ps1 -Version v0.0.2 `
      -SourceDir dist/mindvault-v0.0.2-windows-x86_64 -OutputDir dist
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$Version,
    [Parameter(Mandatory = $true)][string]$SourceDir,
    [string]$OutputDir = "dist"
)

$ErrorActionPreference = "Stop"

foreach ($exe in @("markdown-editor.exe", "mindvault.exe", "mindvault-mcp.exe")) {
    $path = Join-Path $SourceDir $exe
    if (-not (Test-Path $path)) { throw "Missing payload file: $path" }
}
$icon = Join-Path $SourceDir "assets\icon\mindvault.ico"
if (-not (Test-Path $icon)) { throw "Missing payload file: $icon" }

$iscc = $null
if ($env:ISCC -and (Test-Path $env:ISCC)) {
    $iscc = $env:ISCC
} elseif (Get-Command iscc -ErrorAction SilentlyContinue) {
    $iscc = (Get-Command iscc).Source
} else {
    foreach ($candidate in @(
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "$env:ProgramFiles\Inno Setup 6\ISCC.exe"
    )) {
        if ($candidate -and (Test-Path $candidate)) { $iscc = $candidate; break }
    }
}
if (-not $iscc) {
    throw "ISCC.exe (Inno Setup 6) not found; install Inno Setup or set env:ISCC."
}

# VersionInfoVersion must be numeric x.y.z[.w]: v0.0.2 -> 0.0.2,
# anything non-numeric (main-<sha> dispatch builds) -> 0.0.0.
$numeric = $Version -replace '^v', ''
if ($numeric -notmatch '^\d+\.\d+\.\d+(\.\d+)?$') { $numeric = "0.0.0" }

$iss = Join-Path $PSScriptRoot "mindvault.iss"
$sourceAbs = (Resolve-Path $SourceDir).Path
New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
$outputAbs = (Resolve-Path $OutputDir).Path

Write-Host "Compiling $iss with $iscc (Version=$Version, numeric=$numeric)"
& $iscc "/DAppVersion=$Version" "/DAppVersionNumeric=$numeric" `
    "/DSourceDir=$sourceAbs" "/DOutputDir=$outputAbs" $iss
if ($LASTEXITCODE -ne 0) { throw "ISCC failed with exit code $LASTEXITCODE" }

$setup = Join-Path $outputAbs "mindvault-$Version-windows-x86_64-setup.exe"
if (-not (Test-Path $setup) -or (Get-Item $setup).Length -eq 0) {
    throw "Installer was not produced: $setup"
}
Write-Host "Installer: $setup ($((Get-Item $setup).Length) bytes; signed afterwards by CI when configured, see docs/signing.md)"
