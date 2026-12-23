#!/usr/bin/env bash
# Build a MindVault .rpm from already-built release binaries.
#
# Env: VERSION (e.g. v0.0.2, required), PLATFORM (default linux-x86_64),
#      BINDIR (default target/release), OUTDIR (default dist),
#      RPM_STAGE (where to stage; default $OUTDIR/rpm-root)
# Flag: --stage-only  stage the /usr tree + render the spec, do not run
#       rpmbuild (local dry-run with dummy binaries).
#
# Unsigned and not in any dnf repository: install with
#   sudo dnf install ./mindvault-*.rpm
# Covered by SHA256SUMS like every other release asset.
set -euo pipefail

cd "$(dirname "$0")/../.."

VERSION="${VERSION:?VERSION is required (e.g. v0.0.2)}"
PLATFORM="${PLATFORM:-linux-x86_64}"
BINDIR="${BINDIR:-target/release}"
OUTDIR="${OUTDIR:-dist}"
STAGE="${RPM_STAGE:-$OUTDIR/rpm-root}"
STAGE_ONLY=0
[ "${1:-}" = "--stage-only" ] && STAGE_ONLY=1

for bin in markdown-editor mindvault mindvault-mcp; do
    [ -f "$BINDIR/$bin" ] || { echo "error: missing $BINDIR/$bin" >&2; exit 1; }
done

# RPM Version: no leading v, no hyphen, must not be empty.
# v0.0.2 -> 0.0.2, main-<sha> -> 0.0.0.main.<sha> (mirrors the .deb rule).
RPM_VERSION="${VERSION#v}"
RPM_VERSION="${RPM_VERSION//-/.}"
case "$RPM_VERSION" in
    [0-9]*) ;;
    *) RPM_VERSION="0.0.0.${RPM_VERSION}" ;;
esac

rm -rf "$STAGE"
mkdir -p "$STAGE/usr/bin" "$STAGE/usr/share/applications" \
    "$STAGE/usr/share/icons/hicolor/scalable/apps" \
    "$STAGE/usr/share/doc/mindvault"
for bin in markdown-editor mindvault mindvault-mcp; do
    install -m 0755 "$BINDIR/$bin" "$STAGE/usr/bin/$bin"
done
install -m 0644 assets/mindvault.desktop \
    "$STAGE/usr/share/applications/mindvault.desktop"
install -m 0644 assets/icon/mindvault.svg \
    "$STAGE/usr/share/icons/hicolor/scalable/apps/mindvault.svg"
for png in assets/icon/png/mindvault-*.png; do
    size="$(basename "$png" .png)"
    size="${size##*-}"
    mkdir -p "$STAGE/usr/share/icons/hicolor/${size}x${size}/apps"
    install -m 0644 "$png" \
        "$STAGE/usr/share/icons/hicolor/${size}x${size}/apps/mindvault.png"
done
install -m 0644 README.md "$STAGE/usr/share/doc/mindvault/README.md"
install -m 0644 LICENSE "$STAGE/usr/share/doc/mindvault/copyright"
find "$STAGE" -type d -exec chmod 0755 {} +

STAGE_ABS="$(cd "$STAGE" && pwd)"
SPEC="$STAGE/mindvault.spec"
DATE="$(LC_ALL=C date '+%a %b %d %Y')"
sed -e "s|@VERSION@|${RPM_VERSION}|g" \
    -e "s|@RELEASE@|1|g" \
    -e "s|@STAGE@|${STAGE_ABS}|g" \
    -e "s|@DATE@|${DATE}|g" \
    packaging/linux/mindvault.spec.in > "$SPEC"
if grep -q '@[A-Z]*@' "$SPEC"; then
    echo "error: unsubstituted placeholder in $SPEC" >&2
    exit 1
fi
echo "RPM tree staged at $STAGE (Version: $RPM_VERSION):"
find "$STAGE" -type f | sort

if [ "$STAGE_ONLY" -eq 1 ]; then
    echo "stage-only: skipping rpmbuild"
    exit 0
fi

command -v rpmbuild >/dev/null 2>&1 || {
    echo "error: rpmbuild not found (apt-get install -y rpm / dnf install rpm-build)" >&2
    exit 1
}
TOPDIR="$(mktemp -d)/rpmbuild"
mkdir -p "$TOPDIR"/{BUILD,RPMS,SOURCES,SPECS,SRPMS} "$OUTDIR"
rpmbuild -bb --define "_topdir $TOPDIR" "$SPEC"
BUILT="$(find "$TOPDIR/RPMS" -name '*.rpm' | head -n 1)"
[ -n "$BUILT" ] && [ -s "$BUILT" ] || { echo "error: rpmbuild produced no .rpm" >&2; exit 1; }
# Rename to the release naming scheme (mindvault-<tag>-<platform>.rpm)
# so SHA256SUMS / partial-release detection treat it like the .deb.
OUT="$OUTDIR/mindvault-${VERSION}-${PLATFORM}.rpm"
cp "$BUILT" "${OUT}.tmp"
mv "${OUT}.tmp" "$OUT"
if command -v rpm >/dev/null 2>&1; then
    rpm -qip "$OUT" || true
fi
ls -lh "$OUT"
