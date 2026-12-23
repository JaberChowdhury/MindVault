# MindVault installer (Windows).
#
#   irm https://raw.githubusercontent.com/JaberChowdhury/MindVault/main/install.ps1 | iex
#
# Environment:
#   $env:MINDVAULT_VERSION    release tag to install (e.g. v0.2.0); default: latest
#   $env:MINDVAULT_DRY_RUN=1  print what would happen, change nothing
#
# Installs to %LOCALAPPDATA%\Programs\MindVault, creates a Start Menu
# shortcut, and adds the install dir to the user PATH.
$ErrorActionPreference = 'Stop'

$Repo = 'JaberChowdhury/MindVault'
$DryRun = $env:MINDVAULT_DRY_RUN -eq '1'

function Say([string]$Message) { Write-Host $Message }

# --- detect architecture -----------------------------------------------------
# PROCESSOR_ARCHITECTURE is x86 inside a 32-bit shell on 64-bit Windows;
# PROCESSOR_ARCHITEW6432 then carries the real architecture.
$arch = $env:PROCESSOR_ARCHITEW6432
if (-not $arch) { $arch = $env:PROCESSOR_ARCHITECTURE }
switch ($arch) {
    'AMD64' { $platform = 'windows-x86_64' }
    default {
        throw "No prebuilt MindVault release for Windows/$arch yet (available: windows-x86_64). Build from source: https://github.com/$Repo"
    }
}

# --- resolve version ---------------------------------------------------------
$version = $env:MINDVAULT_VERSION
if ($version) {
    if (-not $version.StartsWith('v')) { $version = "v$version" }
} elseif ($DryRun) {
    $version = 'v0.0.0'  # placeholder; a real run reads the static manifest
    Say "[dry-run] would read https://raw.githubusercontent.com/$Repo/main/update.json for the latest tag"
} else {
    # No GitHub API (unauthenticated rate limits): static manifest
    # on main, then the releases/latest redirect as fallback.
    try {
        $manifest = Invoke-RestMethod -Uri "https://raw.githubusercontent.com/$Repo/main/update.json" `
            -Headers @{ 'User-Agent' = 'mindvault-installer' }
        $version = $manifest.tag
    } catch {
        $response = Invoke-WebRequest -Uri "https://github.com/$Repo/releases/latest" `
            -MaximumRedirection 0 -ErrorAction SilentlyContinue
        $location = $response.Headers.Location
        if ($location) { $version = ($location -split '/')[-1] }
    }
    if (-not $version) { throw 'Could not determine latest release tag (set $env:MINDVAULT_VERSION to pin one).' }
}

$asset = "mindvault-$version-$platform.zip"
$baseUrl = "https://github.com/$Repo/releases/download/$version"
Say "MindVault $version for $platform"
Say "  asset: $baseUrl/$asset"

$installDir = Join-Path $env:LOCALAPPDATA 'Programs\MindVault'
$shortcutPath = Join-Path $env:APPDATA 'Microsoft\Windows\Start Menu\Programs\MindVault.lnk'

# --- download + verify -------------------------------------------------------
$tmpDir = Join-Path ([System.IO.Path]::GetTempPath()) ("mindvault-" + [System.Guid]::NewGuid().ToString('N'))
if ($DryRun) {
    Say "[dry-run] download $baseUrl/$asset"
    Say "[dry-run] download $baseUrl/SHA256SUMS and verify $asset against it"
    Say "[dry-run] extract $asset to $installDir"
    $srcDir = Join-Path $tmpDir "mindvault-$version-$platform"
} else {
    New-Item -ItemType Directory -Path $tmpDir | Out-Null
    try {
        $zipPath = Join-Path $tmpDir $asset
        $sumsPath = Join-Path $tmpDir 'SHA256SUMS'
        Invoke-WebRequest -Uri "$baseUrl/$asset" -OutFile $zipPath -UseBasicParsing
        Invoke-WebRequest -Uri "$baseUrl/SHA256SUMS" -OutFile $sumsPath -UseBasicParsing

        $expected = $null
        foreach ($line in Get-Content $sumsPath) {
            $parts = $line -split '\s+', 2
            if ($parts.Count -eq 2 -and $parts[1].TrimStart('*') -eq $asset) {
                $expected = $parts[0].ToLowerInvariant()
                break
            }
        }
        if (-not $expected) {
            throw "SHA256SUMS has no entry for $asset; refusing to install unverified download."
        }
        $actual = (Get-FileHash -Path $zipPath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($actual -ne $expected) {
            throw "Checksum mismatch for $asset (expected $expected, got $actual); refusing to install."
        }
        Say "Checksum OK ($actual)"

        Expand-Archive -Path $zipPath -DestinationPath $tmpDir -Force
        $srcDir = Join-Path $tmpDir "mindvault-$version-$platform"
        if (-not (Test-Path $srcDir)) { $srcDir = $tmpDir }

        # --- install ---------------------------------------------------------
        New-Item -ItemType Directory -Path $installDir -Force | Out-Null
        foreach ($bin in @('markdown-editor.exe', 'mindvault.exe', 'mindvault-mcp.exe')) {
            Copy-Item -Path (Join-Path $srcDir $bin) -Destination (Join-Path $installDir $bin) -Force
        }
        $icoSource = Join-Path $srcDir 'assets\icon\mindvault.ico'
        if (Test-Path $icoSource) {
            Copy-Item -Path $icoSource -Destination (Join-Path $installDir 'mindvault.ico') -Force
        }

        # Start Menu shortcut (GUI binary, bundled icon when present).
        $shell = New-Object -ComObject WScript.Shell
        $shortcut = $shell.CreateShortcut($shortcutPath)
        $shortcut.TargetPath = Join-Path $installDir 'markdown-editor.exe'
        $shortcut.WorkingDirectory = $installDir
        $shortcut.Description = 'MindVault - Obsidian-style markdown vault'
        $icoInstalled = Join-Path $installDir 'mindvault.ico'
        if (Test-Path $icoInstalled) { $shortcut.IconLocation = $icoInstalled }
        $shortcut.Save()

        # Add install dir to the user PATH (persisted + current session).
        $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
        if (($userPath -split ';') -notcontains $installDir) {
            $newPath = if ($userPath) { "$userPath;$installDir" } else { $installDir }
            [Environment]::SetEnvironmentVariable('Path', $newPath, 'User')
            Say "Added $installDir to your user PATH (new terminals will pick it up)."
        }
        if (($env:Path -split ';') -notcontains $installDir) {
            $env:Path = "$env:Path;$installDir"
        }
    } finally {
        Remove-Item -Path $tmpDir -Recurse -Force -ErrorAction SilentlyContinue
    }
}

if ($DryRun) {
    Say "[dry-run] copy markdown-editor.exe, mindvault.exe, mindvault-mcp.exe (+ mindvault.ico) to $installDir"
    Say "[dry-run] create Start Menu shortcut $shortcutPath -> $installDir\markdown-editor.exe"
    Say "[dry-run] add $installDir to the user PATH if missing"
}
Say "Installed: $installDir (GUI: markdown-editor.exe, CLI: mindvault.exe)"
Say 'Done. Launch MindVault from the Start Menu, or run: markdown-editor'
