# MindVault packaging

Extra release formats beyond the primary tarball / `.deb` / `.zip`.
Every format here is built by `.github/workflows/release.yml` as a
**non-blocking** step (`continue-on-error: true`): if one fails, the
release still publishes the core archives, and `SHA256SUMS` covers
exactly the files that were produced. All of these are **unsigned** —
verify downloads against `SHA256SUMS`.

| Format | Asset | Built by | Install |
|---|---|---|---|
| AppImage | `mindvault-<tag>-linux-x86_64.AppImage` | `linux/make-appimage.sh` (appimagetool) | `chmod +x` and run |
| RPM | `mindvault-<tag>-linux-x86_64.rpm` | `linux/make-rpm.sh` + `linux/mindvault.spec.in` (rpmbuild) | `sudo dnf install ./mindvault-*.rpm` |
| Flatpak bundle | `mindvault-<tag>-linux-x86_64.flatpak` | `flatpak/make-flatpak.sh` (flatpak-builder) | `flatpak install --user ./mindvault-*.flatpak` |
| Windows installer | `mindvault-<tag>-windows-x86_64-setup.exe` | `windows/make-installer.ps1` + `windows/mindvault.iss` (Inno Setup 6) | run it (per-user, no admin) |

## Honest limits

- **AppImage** bundles only MindVault's binaries; the Wayland / Vulkan /
  fontconfig stack GPUI links against comes from the host (same set as
  the `.deb` `Depends`). `MindVault.AppImage mindvault …` dispatches to
  the bundled CLI, `… mindvault-mcp` to the MCP server (see `linux/AppRun`).
- **RPM** is not in any dnf repository and not signed; no automatic
  updates. Runtime `Requires` use Fedora package names.
- **Flatpak** manifest (`flatpak/io.github.JaberChowdhury.MindVault.yml`)
  is a template: `__VERSION__` / `__SHA256__` are substituted by
  `make-flatpak.sh` because the tarball hash only exists after the
  release build, and the script rewrites the archive source to the
  local tarball (the release asset does not exist yet at build time;
  `FLATPAK_SOURCE=url` rebuilds from the published asset instead).
  It repackages the release tarball rather than building
  from source (cargo vendoring for the offline sandbox is unproven) and
  requests `--filesystem=home` because vaults are arbitrary user folders
  and there is no portal file picking yet. Not on Flathub; needs the
  `org.freedesktop.Platform//24.08` runtime from Flathub.
- **Windows installer** is unsigned (no Authenticode certificate):
  SmartScreen will warn — *More info → Run anyway* — same as the `.zip`.
- **macOS `.dmg`: blocked, not faked.** A signed/notarized `.dmg` needs
  an Apple Developer Program membership and a Developer ID Application
  certificate (+ notarization credentials in Actions secrets), none of
  which exist yet. Shipping an unsigned `.dmg` would add Gatekeeper
  friction without trust, so macOS stays a `.tar.gz` until certificates
  exist. See `docs/release.md` (Signing TODO).

## Local dry-runs (dummy binaries, no network)

```sh
mkdir -p /tmp/mv-bin /tmp/mv-dist
for b in markdown-editor mindvault mindvault-mcp; do
  printf '#!/bin/sh\necho dummy\n' > /tmp/mv-bin/$b; chmod +x /tmp/mv-bin/$b
done
VERSION=v0.0.0-test BINDIR=/tmp/mv-bin OUTDIR=/tmp/mv-dist \
  packaging/linux/make-appimage.sh --stage-only
VERSION=v0.0.0-test BINDIR=/tmp/mv-bin OUTDIR=/tmp/mv-dist \
  packaging/linux/make-rpm.sh --stage-only   # drop --stage-only with rpmbuild installed
# Flatpak render needs a tarball to hash:
tar -czf /tmp/mv-dist/mindvault-v0.0.0-test-linux-x86_64.tar.gz -C /tmp/mv-bin .
VERSION=v0.0.0-test OUTDIR=/tmp/mv-dist \
  packaging/flatpak/make-flatpak.sh --render-only
```

The Windows installer can only be compiled on Windows (Inno Setup);
`windows/make-installer.ps1` fails loudly if `ISCC.exe` is absent,
which the workflow treats as non-blocking.
