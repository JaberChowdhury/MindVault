#!/bin/sh
# MindVault installer (Linux; Windows uses install.ps1).
# macOS is not currently released, so this script refuses there
# instead of hunting for an archive that does not exist. The macOS
# install code below is retained for when/if macOS releases resume.
#
#   curl -fsSL https://raw.githubusercontent.com/JaberChowdhury/MindVault/main/install.sh | sh
#
# Environment:
#   MINDVAULT_VERSION   release tag to install (e.g. v0.2.0); default: latest
#   MINDVAULT_DRY_RUN=1 print what would happen, change nothing
#   MINDVAULT_RELEASE_BASE_URL  override download base (mirrors/testing)
#
# Linux:  ~/.local/lib/mindvault + symlinks in ~/.local/bin, desktop entry
#         and icon under ~/.local/share.
# macOS:  ~/Applications/MindVault.app (GUI) + CLI symlinks in ~/.local/bin.
# Windows: use install.ps1 instead.
set -eu

REPO="JaberChowdhury/MindVault"
DRY_RUN="${MINDVAULT_DRY_RUN:-0}"

say() { printf '%s\n' "$*"; }
die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }
run() {
    if [ "$DRY_RUN" = "1" ]; then
        say "[dry-run] $*"
    else
        "$@"
    fi
}

# --- detect platform -------------------------------------------------------
os="$(uname -s)"
arch="$(uname -m)"
case "$os" in
    Linux)  platform_os="linux" ;;
    Darwin) die "macOS is not currently released (Windows + Linux only). Build from source: https://github.com/$REPO" ;;
    MINGW*|MSYS*|CYGWIN*)
        die "on Windows use install.ps1: irm https://raw.githubusercontent.com/$REPO/main/install.ps1 | iex" ;;
    *) die "unsupported OS: $os" ;;
esac
case "$arch" in
    x86_64|amd64) platform_arch="x86_64" ;;
    arm64|aarch64) platform_arch="arm64" ;;
    *) die "unsupported architecture: $arch" ;;
esac
platform="${platform_os}-${platform_arch}"
case "$platform" in
    linux-x86_64|macos-arm64) ;;
    *) die "no prebuilt MindVault release for $platform yet (available: linux-x86_64, windows-x86_64). Build from source: https://github.com/$REPO" ;;
esac

# --- resolve version -------------------------------------------------------
version="${MINDVAULT_VERSION:-}"
if [ -n "$version" ]; then
    case "$version" in v*) ;; *) version="v$version" ;; esac
elif [ "$DRY_RUN" = "1" ]; then
    version="v0.0.0"  # placeholder; a real run reads the static manifest
    say "[dry-run] would read https://raw.githubusercontent.com/$REPO/main/update.json for the latest tag"
else
    # No GitHub API (unauthenticated rate limits): static manifest
    # on main, then the releases/latest redirect as fallback.
    manifest="https://raw.githubusercontent.com/$REPO/main/update.json"
    json=""
    if command -v curl >/dev/null 2>&1; then
        json="$(curl -fsSL "$manifest" 2>/dev/null)" || json=""
        if [ -z "$json" ]; then
            effective="$(curl -fsSLI -o /dev/null -w '%{url_effective}' "https://github.com/$REPO/releases/latest" 2>/dev/null)" || effective=""
            version="${effective##*/}"
            case "$version" in v*) ;; *) version="" ;; esac
        fi
    elif command -v wget >/dev/null 2>&1; then
        json="$(wget -qO- "$manifest" 2>/dev/null)" || json=""
    else
        die "need curl or wget to download MindVault"
    fi
    if [ -n "$json" ]; then
        version="$(printf '%s' "$json" | sed -n 's/.*"tag"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' | head -n 1)"
    fi
    [ -n "$version" ] || die "could not determine latest release tag (set MINDVAULT_VERSION to pin one)"
fi

asset="mindvault-${version}-${platform}.tar.gz"
base_url="${MINDVAULT_RELEASE_BASE_URL:-https://github.com/$REPO/releases/download/$version}"
say "MindVault $version for $platform"
say "  asset: $base_url/$asset"

# --- download + verify -----------------------------------------------------
tmpdir="$(mktemp -d)"
trap 'rm -rf "$tmpdir"' EXIT INT TERM

download() {  # download <url> <dest>
    if command -v curl >/dev/null 2>&1; then
        curl -fSL --progress-bar -o "$2" "$1"
    elif command -v wget >/dev/null 2>&1; then
        wget -O "$2" "$1"
    else
        die "need curl or wget to download MindVault"
    fi
}

sha256_of() {  # sha256_of <file>
    if command -v sha256sum >/dev/null 2>&1; then
        sha256sum "$1" | awk '{print $1}'
    elif command -v shasum >/dev/null 2>&1; then
        shasum -a 256 "$1" | awk '{print $1}'
    else
        die "need sha256sum or shasum to verify the download"
    fi
}

if [ "$DRY_RUN" = "1" ]; then
    say "[dry-run] download $base_url/$asset"
    say "[dry-run] download $base_url/SHA256SUMS and verify $asset against it"
    say "[dry-run] extract $asset"
    src_dir="$tmpdir/mindvault-${version}-${platform}"  # where extraction would land
else
    download "$base_url/$asset" "$tmpdir/$asset"
    download "$base_url/SHA256SUMS" "$tmpdir/SHA256SUMS"
    expected="$(awk -v a="$asset" '$2 == a || $2 == "*" a {print $1}' "$tmpdir/SHA256SUMS" | head -n 1)"
    [ -n "$expected" ] || die "SHA256SUMS has no entry for $asset; refusing to install unverified download"
    actual="$(sha256_of "$tmpdir/$asset")"
    if [ "$expected" != "$actual" ]; then
        die "checksum mismatch for $asset (expected $expected, got $actual); refusing to install"
    fi
    say "Checksum OK ($actual)"
    tar -xzf "$tmpdir/$asset" -C "$tmpdir"
    src_dir="$tmpdir/mindvault-${version}-${platform}"
    [ -d "$src_dir" ] || src_dir="$tmpdir"
fi

# --- install ---------------------------------------------------------------
bin_dir="$HOME/.local/bin"

install_cli_links() {  # install_cli_links <dir-containing-binaries>
    run mkdir -p "$bin_dir"
    for bin in mindvault mindvault-mcp; do
        run ln -sf "$1/$bin" "$bin_dir/$bin"
    done
}

if [ "$platform_os" = "linux" ]; then
    lib_dir="$HOME/.local/lib/mindvault"
    run mkdir -p "$lib_dir" "$bin_dir" \
        "$HOME/.local/share/applications" \
        "$HOME/.local/share/icons/hicolor/scalable/apps"
    for bin in markdown-editor mindvault mindvault-mcp; do
        run cp "$src_dir/$bin" "$lib_dir/$bin"
        run chmod +x "$lib_dir/$bin"
        run ln -sf "$lib_dir/$bin" "$bin_dir/$bin"
    done
    # icon + desktop entry (packaged in the tarball; regenerate if absent)
    if [ "$DRY_RUN" = "1" ] || [ -f "$src_dir/assets/icon/mindvault.svg" ]; then
        run cp "$src_dir/assets/icon/mindvault.svg" \
            "$HOME/.local/share/icons/hicolor/scalable/apps/mindvault.svg"
    fi
    # PNG at every dock/launcher size: some shells/themes fail to render
    # the scalable SVG in the dock and show no icon at all.
    for size in 16 24 32 48 64 128 256 512; do
        if [ "$DRY_RUN" = "1" ] || [ -f "$src_dir/assets/icon/png/mindvault-$size.png" ]; then
            run mkdir -p "$HOME/.local/share/icons/hicolor/${size}x${size}/apps"
            run cp "$src_dir/assets/icon/png/mindvault-$size.png" \
                "$HOME/.local/share/icons/hicolor/${size}x${size}/apps/mindvault.png"
        fi
    done
    desktop="$HOME/.local/share/applications/mindvault.desktop"
    if [ "$DRY_RUN" = "1" ]; then
        say "[dry-run] write $desktop (Exec=$bin_dir/markdown-editor %U, Icon=mindvault)"
    else
        cat > "$desktop" <<EOF
[Desktop Entry]
Type=Application
Name=MindVault
GenericName=Markdown Vault
Comment=Obsidian-style markdown vault
TryExec=$bin_dir/markdown-editor
Exec=$bin_dir/markdown-editor %U
Icon=$HOME/.local/share/icons/hicolor/512x512/apps/mindvault.png
Terminal=false
Categories=Office;TextEditor;
MimeType=text/markdown;text/x-markdown;x-scheme-handler/mindvault;
Keywords=markdown;notes;vault;obsidian;knowledge;
StartupNotify=true
StartupWMClass=mindvault
EOF
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        run update-desktop-database "$HOME/.local/share/applications" || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        run gtk-update-icon-cache -q -t -f "$HOME/.local/share/icons/hicolor" || true
    fi
    say "Installed: $lib_dir (GUI: markdown-editor, CLI: mindvault)"
else  # macOS: a real .app bundle wrapping the GUI binary
    app_dir="$HOME/Applications/MindVault.app"
    macos_dir="$app_dir/Contents/MacOS"
    res_dir="$app_dir/Contents/Resources"
    run mkdir -p "$macos_dir" "$res_dir"
    run cp "$src_dir/markdown-editor" "$macos_dir/MindVault"
    run chmod +x "$macos_dir/MindVault"
    for bin in mindvault mindvault-mcp; do
        run cp "$src_dir/$bin" "$macos_dir/$bin"
        run chmod +x "$macos_dir/$bin"
    done
    if [ "$DRY_RUN" = "1" ] || [ -f "$src_dir/assets/icon/mindvault.icns" ]; then
        run cp "$src_dir/assets/icon/mindvault.icns" "$res_dir/mindvault.icns"
    fi
    plist="$app_dir/Contents/Info.plist"
    if [ "$DRY_RUN" = "1" ]; then
        say "[dry-run] write $plist (CFBundleExecutable=MindVault, CFBundleIconFile=mindvault)"
    else
        cat > "$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>MindVault</string>
    <key>CFBundleDisplayName</key><string>MindVault</string>
    <key>CFBundleIdentifier</key><string>com.github.jaberchowdhury.mindvault</string>
    <key>CFBundleVersion</key><string>${version#v}</string>
    <key>CFBundleShortVersionString</key><string>${version#v}</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleExecutable</key><string>MindVault</string>
    <key>CFBundleIconFile</key><string>mindvault</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
EOF
    fi
    install_cli_links "$macos_dir"
    # The bundle is unsigned (no Apple Developer ID yet): clear the
    # quarantine flag on our own download so Gatekeeper lets it launch.
    if command -v xattr >/dev/null 2>&1; then
        run xattr -dr com.apple.quarantine "$app_dir" || true
    fi
    say "Installed: $app_dir (unsigned; CLI symlinks in $bin_dir)"
fi

case ":$PATH:" in
    *":$bin_dir:"*) ;;
    *) say "Note: $bin_dir is not on your PATH. Add it, e.g.:"
       say "  echo 'export PATH=\"\$HOME/.local/bin:\$PATH\"' >> ~/.profile" ;;
esac
say "Done. Launch MindVault from your app menu, or run: markdown-editor"
