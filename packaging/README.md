# MindVault packaging

Extra release formats beyond the primary tarball / `.deb` / `.zip`.
**Releases are Windows + Linux only.** AppImage, RPM and the Windows
installer are built by `.github/workflows/release.yml` as
**non-blocking** steps (`continue-on-error: true`): if one fails, the
release still publishes the core archives, and `SHA256SUMS` covers
exactly the files that were produced. The Flatpak bundle is **not a
released format** (see below) and only builds on a manual
`include_flatpak` dispatch opt-in. All of these are **unsigned**
unless signing is configured (`docs/signing.md`) — verify downloads
against `SHA256SUMS`.

| Format | Asset | Built by | Install |
|---|---|---|---|
| AppImage | `mindvault-<tag>-linux-x86_64.AppImage` | `linux/make-appimage.sh` (appimagetool) | `chmod +x` and run |
| RPM | `mindvault-<tag>-linux-x86_64.rpm` | `linux/make-rpm.sh` + `linux/mindvault.spec.in` (rpmbuild) | `sudo dnf install ./mindvault-*.rpm` |
| Flatpak bundle (**not released**, opt-in only) | `mindvault-<tag>-linux-x86_64.flatpak` | `flatpak/make-flatpak.sh` (flatpak-builder) | `flatpak install --user ./mindvault-*.flatpak` |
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
- **Windows installer** is per-user (no admin,
  `%LOCALAPPDATA%\Programs\MindVault` — same dir as `install.ps1`
  and the in-app updater), with a Start Menu shortcut, optional
  desktop shortcut, optional unchecked `.md`/`.markdown`
  association (offered via OpenWithProgids/Capabilities, never
  hijacks the default), optional user-PATH entry for the CLI, and an
  uninstaller that cleans registry/PATH/updater leftovers without
  touching vaults or config. Unsigned unless signing is configured
  (`docs/signing.md`): SmartScreen will warn — *More info → Run
  anyway* — same as the `.zip`.
- **Flatpak is not released.** It never shipped: flatpak-builder /
  appstream validation was never proven in CI (the step failed on
  appstream tooling), so it was removed from the tag pipeline rather
  than advertised. The manifest/metainfo/scripts are retained and
  render-validated locally (metainfo XML, manifest YAML, desktop
  Icon, per-release version/date); a manual `include_flatpak`
  dispatch run is the path to prove a real bundle before it is ever
  advertised.
- **macOS: not currently released.** No archive is published; build
  code remains behind a manual dispatch opt-in (`include_macos`).
  A future macOS release needs Developer ID signing + notarization
  first — not faked. **Android: no CI/release build at all**
  (removed 2026-12-26; `mobile/` code stays parked in the repo).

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
