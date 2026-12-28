# Windows smoke launch: seed a vault, launch MindVault, prove it
# survives the first seconds (the v0.0.10 crash was 2-3s after the
# vault opened), screenshot the desktop, and assert:
#   * process still alive after the wait, with a main window
#   * crash.log absent or empty (MINDVAULT_LOG_DIR points at a fresh dir)
#   * screenshot exists and is non-blank (script/visual-qa.py)
# Usage: windows-smoke.ps1 -Exe target\release\markdown-editor.exe -OutDir smoke-out [-WaitSeconds 12]
param(
    [Parameter(Mandatory = $true)][string]$Exe,
    [string]$OutDir = "smoke-out",
    [int]$WaitSeconds = 12
)
$ErrorActionPreference = "Stop"

New-Item -ItemType Directory -Force $OutDir | Out-Null
$out = (Resolve-Path $OutDir).Path
$vault = Join-Path $out "seed-vault"
$logs = Join-Path $out "logs"
$appdata = Join-Path $out "appdata"
New-Item -ItemType Directory -Force $vault, $logs, $appdata | Out-Null

# Seed vault: enough real content that first paint + indexing run.
Set-Content (Join-Path $vault "Welcome.md") @"
# Welcome to MindVault

Smoke-test vault seeded by CI. Links: [[Projects]] [[Daily notes]].

- [ ] verify the window painted
- [x] survive the first three seconds

| Feature | State |
| --- | --- |
| Editor | live |
| PDF export | live |
"@
Set-Content (Join-Path $vault "Projects.md") "# Projects`n`nMindVault Windows smoke.`n"
Set-Content (Join-Path $vault "Daily notes.md") "# Daily notes`n`nSeeded $(Get-Date -Format o).`n"

$env:MINDVAULT_VAULT = $vault
$env:MINDVAULT_LOG_DIR = $logs
$env:APPDATA = $appdata
Remove-Item Env:MINDVAULT_SAFE_MODE -ErrorAction SilentlyContinue

Write-Host "Launching $Exe (vault=$vault)"
$proc = Start-Process -FilePath $Exe -PassThru -WorkingDirectory $out
$deadline = (Get-Date).AddSeconds($WaitSeconds)
$shotAt = (Get-Date).AddSeconds([Math]::Max(4, $WaitSeconds - 5))
$shotEarly = $false
while ((Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 500
    $proc.Refresh()
    if ($proc.HasExited) {
        throw "MindVault exited after launch (exit code $($proc.ExitCode)) - startup crash. See logs in $logs"
    }
    if (-not $shotEarly -and (Get-Date) -ge $shotAt) {
        & "$PSScriptRoot\windows-screenshot.ps1" -Path (Join-Path $out "screenshot-early.png")
        $shotEarly = $true
    }
}
$proc.Refresh()
if ($proc.HasExited) { throw "MindVault exited within ${WaitSeconds}s (exit code $($proc.ExitCode))" }
Write-Host "Alive after ${WaitSeconds}s: pid=$($proc.Id) window='$($proc.MainWindowTitle)' handle=$($proc.MainWindowHandle) ws=$([Math]::Round($proc.WorkingSet64/1MB))MiB"
if ($proc.MainWindowHandle -eq 0) { throw "MindVault has no main window after ${WaitSeconds}s" }

& "$PSScriptRoot\windows-screenshot.ps1" -Path (Join-Path $out "screenshot.png")

$crash = Join-Path $logs "crash.log"
if ((Test-Path $crash) -and (Get-Item $crash).Length -gt 0) {
    Get-Content $crash | Write-Host
    throw "crash.log is non-empty"
}
Write-Host "crash.log absent/empty: OK"
$log = Get-Content (Join-Path $logs "mindvault.log") -Raw
if ($log -notmatch "vault opened:") { throw "seed vault was not opened (no 'vault opened:' breadcrumb in mindvault.log)" }
Write-Host "seed vault opened: OK"

python "$PSScriptRoot\visual-qa.py" (Join-Path $out "screenshot.png")
if ($LASTEXITCODE -ne 0) { throw "screenshot failed visual QA (blank or too small)" }

# Clean shutdown so the runner does not kill it mid-write.
$proc.CloseMainWindow() | Out-Null
if (-not $proc.WaitForExit(10000)) { $proc.Kill(); Write-Host "Killed after close timeout" }
Write-Host "Windows smoke: PASS"
