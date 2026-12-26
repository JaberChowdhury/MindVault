#!/usr/bin/env bash
# Render the Flatpak manifest for a release tarball and build a
# single-file .flatpak bundle from it.
#
# Env: VERSION (e.g. v0.0.2, required), PLATFORM (default linux-x86_64),
#      FLATPAK_SOURCE (local|url, default local: rewrite the archive
#      source to the local tarball, because at release-build time the
#      GitHub Release asset in the template URL does not exist yet;
#      use url only to rebuild a bundle after the release is published),
#      TARBALL (default $OUTDIR/mindvault-$VERSION-$PLATFORM.tar.gz),
#      OUTDIR (default dist), FLATPAK_STAGE (render dir;
#      default $OUTDIR/flatpak-root)
# Flag: --render-only  render + verify the manifest, do not run
#       flatpak-builder (local dry-run; no runtime download).
#
# The bundle is unsigned and not on Flathub: install with
#   flatpak install --user ./mindvault-*.flatpak
# (needs the org.freedesktop.Platform//24.08 runtime from Flathub).
# Covered by SHA256SUMS like every other release asset.
set -euo pipefail

cd "$(dirname "$0")/../.."

VERSION="${VERSION:?VERSION is required (e.g. v0.0.2)}"
PLATFORM="${PLATFORM:-linux-x86_64}"
OUTDIR="${OUTDIR:-dist}"
TARBALL="${TARBALL:-$OUTDIR/mindvault-${VERSION}-${PLATFORM}.tar.gz}"
STAGE="${FLATPAK_STAGE:-$OUTDIR/flatpak-root}"
APP_ID="io.github.JaberChowdhury.MindVault"
RENDER_ONLY=0
[ "${1:-}" = "--render-only" ] && RENDER_ONLY=1

[ -f "$TARBALL" ] || { echo "error: missing tarball $TARBALL" >&2; exit 1; }
if command -v sha256sum >/dev/null 2>&1; then
    SHA256="$(sha256sum "$TARBALL" | cut -d' ' -f1)"
else
    SHA256="$(shasum -a 256 "$TARBALL" | cut -d' ' -f1)"
fi

rm -rf "$STAGE"
mkdir -p "$STAGE"
cp "packaging/flatpak/${APP_ID}.desktop" "$STAGE/"
# Metainfo release version/date are rendered per release (a stale
# hard-coded <release> is exactly what appstream validation flags).
sed -e "s|__VERSION_PLAIN__|${VERSION#v}|g" \
    -e "s|__DATE__|$(date +%F)|g" \
    "packaging/flatpak/${APP_ID}.metainfo.xml" > "$STAGE/${APP_ID}.metainfo.xml"
MANIFEST="$STAGE/${APP_ID}.yml"
sed -e "s|__VERSION__|${VERSION}|g" \
    -e "s|__SHA256__|${SHA256}|g" \
    "packaging/flatpak/${APP_ID}.yml" > "$MANIFEST"
if [ "${FLATPAK_SOURCE:-local}" != "url" ]; then
    TARBALL_ABS="$(cd "$(dirname "$TARBALL")" && pwd)/$(basename "$TARBALL")"
    sed -i "s|^\([[:space:]]*\)url: .*|\1path: ${TARBALL_ABS}|" "$MANIFEST"
    grep -q "path: ${TARBALL_ABS}" "$MANIFEST" || {
        echo "error: failed to rewrite archive source to local tarball" >&2
        exit 1
    }
fi
if grep -q '__VERSION__\|__SHA256__' "$MANIFEST"; then
    echo "error: unsubstituted placeholder in $MANIFEST" >&2
    exit 1
fi
echo "Flatpak manifest rendered at $MANIFEST (tarball sha256 $SHA256)"

# Validate what can be validated without flatpak-builder: metainfo is
# well-formed XML with no leftover placeholders, manifest parses as
# YAML (when PyYAML exists), desktop Icon matches the app id. Full
# appstreamcli/flatpak-builder validation still needs a machine with
# those tools + the freedesktop runtime -- that proof is exactly why
# Flatpak is opt-in only and not a released format (packaging/README.md).
grep -q '__VERSION\|__DATE__' "$STAGE/${APP_ID}.metainfo.xml" && {
    echo "error: unsubstituted placeholder in metainfo" >&2; exit 1; }
python3 - "$STAGE/${APP_ID}.metainfo.xml" "$MANIFEST" <<'PYEOF'
import sys, xml.etree.ElementTree as ET
ET.parse(sys.argv[1])
try:
    import yaml
    yaml.safe_load(open(sys.argv[2]))
except ImportError:
    print("note: PyYAML absent, manifest YAML not parsed")
print("metainfo XML + manifest validation OK")
PYEOF
grep -q "^Icon=${APP_ID}$" "$STAGE/${APP_ID}.desktop" || {
    echo "error: flatpak desktop Icon= must be ${APP_ID}" >&2; exit 1; }
if command -v appstreamcli >/dev/null 2>&1; then
    appstreamcli validate --no-net "$STAGE/${APP_ID}.metainfo.xml" || \
        echo "warning: appstreamcli validation reported issues (see above)" >&2
fi

if [ "$RENDER_ONLY" -eq 1 ]; then
    echo "render-only: skipping flatpak-builder"
    exit 0
fi

command -v flatpak-builder >/dev/null 2>&1 || {
    echo "error: flatpak-builder not found (apt-get install -y flatpak flatpak-builder)" >&2
    exit 1
}
command -v flatpak >/dev/null 2>&1 || {
    echo "error: flatpak not found (apt-get install -y flatpak flatpak-builder)" >&2
    exit 1
}
# Runtime comes from Flathub; --install-deps-from pulls it on first run.
flatpak remote-add --user --if-not-exists flathub \
    https://dl.flathub.org/repo/flathub.flatpakrepo
mkdir -p "$OUTDIR"
OUT="$OUTDIR/mindvault-${VERSION}-${PLATFORM}.flatpak"
TMP_OUT="${OUT}.tmp"
trap 'rm -f "$TMP_OUT"' ERR
flatpak-builder --user --force-clean --install-deps-from=flathub \
    --repo="$STAGE/repo" "$STAGE/build" "$MANIFEST"
flatpak build-bundle "$STAGE/repo" "$TMP_OUT" "$APP_ID"
[ -s "$TMP_OUT" ] || { echo "error: build-bundle produced empty file" >&2; exit 1; }
mv "$TMP_OUT" "$OUT"
trap - ERR
ls -lh "$OUT"
