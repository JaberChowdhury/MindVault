#!/usr/bin/env bash
# Build a MindVault AppImage from already-built release binaries.
#
# Env: VERSION (e.g. v0.0.2, required), PLATFORM (default linux-x86_64),
#      BINDIR (default target/release), OUTDIR (default dist),
#      APPIMAGETOOL (path to appimagetool; downloaded if unset),
#      APPDIR_STAGE (where to stage; default $OUTDIR/appimage-root)
# Flag: --stage-only  stage + verify the AppDir, do not run appimagetool
#       (local dry-run with dummy binaries; no network/FUSE needed).
#
# Honest limits: this bundles only MindVault's own binaries, not the
# Wayland/Vulkan/fontconfig stack GPUI links against -- those come from
# the host, like the .deb's Depends. It is a convenience format, not a
# fully portable bundle, and is unsigned. The tarball/.deb remain primary.
set -euo pipefail

cd "$(dirname "$0")/../.."

VERSION="${VERSION:?VERSION is required (e.g. v0.0.2)}"
PLATFORM="${PLATFORM:-linux-x86_64}"
BINDIR="${BINDIR:-target/release}"
OUTDIR="${OUTDIR:-dist}"
STAGE="${APPDIR_STAGE:-$OUTDIR/appimage-root}"
STAGE_ONLY=0
[ "${1:-}" = "--stage-only" ] && STAGE_ONLY=1

for bin in markdown-editor mindvault mindvault-mcp; do
    [ -f "$BINDIR/$bin" ] || { echo "error: missing $BINDIR/$bin" >&2; exit 1; }
done

rm -rf "$STAGE"
mkdir -p "$STAGE/usr/bin" "$STAGE/usr/share/applications" \
    "$STAGE/usr/share/icons/hicolor/scalable/apps" \
    "$STAGE/usr/share/doc/mindvault"
for bin in markdown-editor mindvault mindvault-mcp; do
    install -m 0755 "$BINDIR/$bin" "$STAGE/usr/bin/$bin"
done
# The AppImage desktop entry is a copy of assets/mindvault.desktop
# (deb/rpm/tarball use the original); refuse to ship a drifted copy.
cmp -s assets/mindvault.desktop packaging/linux/mindvault.desktop || {
    echo "error: packaging/linux/mindvault.desktop drifted from assets/mindvault.desktop" >&2
    exit 1
}
install -m 0755 packaging/linux/AppRun "$STAGE/AppRun"
# AppImage spec: exactly one .desktop at the AppDir root, Icon= matching
# an icon file at the root, and .DirIcon pointing at it.
install -m 0644 packaging/linux/mindvault.desktop "$STAGE/mindvault.desktop"
install -m 0644 packaging/linux/mindvault.desktop \
    "$STAGE/usr/share/applications/mindvault.desktop"
install -m 0644 assets/icon/mindvault.svg "$STAGE/mindvault.svg"
install -m 0644 assets/icon/mindvault.svg \
    "$STAGE/usr/share/icons/hicolor/scalable/apps/mindvault.svg"
ln -s mindvault.svg "$STAGE/.DirIcon"
for png in assets/icon/png/mindvault-*.png; do
    size="$(basename "$png" .png)"
    size="${size##*-}"
    mkdir -p "$STAGE/usr/share/icons/hicolor/${size}x${size}/apps"
    install -m 0644 "$png" \
        "$STAGE/usr/share/icons/hicolor/${size}x${size}/apps/mindvault.png"
done
install -m 0644 README.md "$STAGE/usr/share/doc/mindvault/README.md"
install -m 0644 LICENSE "$STAGE/usr/share/doc/mindvault/copyright"

# Verify the staged layout before packing anything.
for f in AppRun mindvault.desktop mindvault.svg \
    usr/bin/markdown-editor usr/bin/mindvault usr/bin/mindvault-mcp; do
    [ -e "$STAGE/$f" ] || { echo "error: AppDir missing $f" >&2; exit 1; }
done
[ -x "$STAGE/AppRun" ] || { echo "error: AppRun not executable" >&2; exit 1; }
grep -q '^Icon=mindvault$' "$STAGE/mindvault.desktop" \
    || { echo "error: desktop Icon= must be mindvault" >&2; exit 1; }
grep -q '^Exec=markdown-editor' "$STAGE/mindvault.desktop" \
    || { echo "error: desktop Exec= must launch markdown-editor" >&2; exit 1; }
[ -s "$STAGE/mindvault.svg" ] \
    || { echo "error: AppDir icon mindvault.svg missing/empty" >&2; exit 1; }
echo "AppDir staged at $STAGE:"
find "$STAGE" -type f | sort

if [ "$STAGE_ONLY" -eq 1 ]; then
    echo "stage-only: skipping appimagetool"
    exit 0
fi

TOOL="${APPIMAGETOOL:-}"
if [ -z "$TOOL" ]; then
    TOOL="$(mktemp -d)/appimagetool-x86_64.AppImage"
    # Pinned by release channel, not checksum: appimagetool publishes no
    # stable versioned asset. A bad download fails this (non-blocking)
    # step only; it can never affect the tarball/.deb.
    curl -fsSL -o "$TOOL" \
        "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
    chmod +x "$TOOL"
fi

mkdir -p "$OUTDIR"
OUT="$OUTDIR/mindvault-${VERSION}-${PLATFORM}.AppImage"
TMP_OUT="${OUT}.tmp"
# Never leave a partial .AppImage behind for the upload step to pick up.
trap 'rm -f "$TMP_OUT"' ERR
# --appimage-extract-and-run: CI runners have no FUSE.
ARCH=x86_64 "$TOOL" --appimage-extract-and-run "$STAGE" "$TMP_OUT"
[ -s "$TMP_OUT" ] || { echo "error: appimagetool produced empty file" >&2; exit 1; }
chmod +x "$TMP_OUT"
mv "$TMP_OUT" "$OUT"
trap - ERR
ls -lh "$OUT"
