# Releasing MindVault

Releases are built by `.github/workflows/release.yml` from `main` only
(the stable branch; waves land on `muse/dev` first and are promoted
`muse/dev` → `main` when complete and tested).

## Cutting a release

1. Promote `muse/dev` to `main` and push `main`.
2. Tag the `main` commit and push the tag:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

   The tag must point at a commit on `main`; the workflow rejects tags
   that don't. Manual runs (Actions → Release → Run workflow, branch
   `main`) build the same archives as downloadable artifacts but publish
   nothing.

3. The workflow builds three platforms in parallel
   (`linux-x86_64`, `macos-arm64`, `windows-x86_64`), then a publish job
   creates the GitHub Release with:

   | Asset | Platform |
   |---|---|
   | `mindvault-vX.Y.Z-linux-x86_64.tar.gz` | Linux (binaries + `install.sh`) |
   | `mindvault-vX.Y.Z-linux-x86_64.deb` | Debian/Ubuntu package |
   | `mindvault-vX.Y.Z-macos-arm64.tar.gz` | macOS Apple Silicon (unsigned, see below) |
   | `mindvault-vX.Y.Z-windows-x86_64.zip` | Windows (unsigned, see below) |
   | `SHA256SUMS` | SHA-256 of every archive above |

   Each archive contains `markdown-editor` (GUI), `mindvault` (CLI) and
   `mindvault-mcp` (MCP server), plus icons, the desktop entry and the
   installers. `install.sh` / `install.ps1` download `SHA256SUMS` and
   refuse to install an archive whose checksum doesn't match, so
   `SHA256SUMS` must always list exactly the published archives.

## Partial releases: one platform must not block the rest

**What happened on v0.0.1:** the `macos-arm64` runner was cancelled,
Linux and Windows succeeded, but the publish job was *skipped* — a job
that `needs` a matrix job only runs when every matrix leg succeeds, so
one cancelled platform blocked the whole release and it had to be
published by hand.

**How it works now:**

- The matrix keeps `fail-fast: false`, so one platform failing or being
  cancelled never cancels the others.
- The publish job runs with `if: always() && github.ref_type == 'tag'`,
  so it runs whenever at least the workflow reached it, regardless of
  individual platform results. It downloads *whatever* platform
  artifacts exist and publishes those.
- `SHA256SUMS` covers exactly the archives being published. A partial
  release therefore has a partial but valid `SHA256SUMS`: installers
  for the present platforms verify fine, and the missing platform's
  installer correctly refuses (no checksum entry) instead of installing
  something unverified.
- The release notes get a marked "Partial release" warning naming the
  missing platform(s); the warning is refreshed on every publish and
  removed automatically once all platforms are present. Hand-written
  notes outside the marked block are preserved.
- Publish fails **only** when zero archives were produced (e.g. every
  platform failed, or the tag isn't on `main` and all builds were
  rejected). It never creates an empty release.
- The build job deliberately has **no** `continue-on-error`: a failed or
  cancelled platform must stay visibly failed so "Re-run failed jobs"
  (below) re-runs exactly that platform. Resilience instead comes from
  the partial publish, `cache-on-failure` on the Rust cache (a re-run
  starts warm), one in-job `cargo build` retry for transient
  network/registry failures, apt retries on Linux, an artifact-download
  retry in publish, and per-job timeouts (120 min build, 15 min
  publish). A cancelled runner kills its step outright, so no in-job
  retry can help there — re-running the job is the recovery path.
- Caveat: `always()` also runs if the *whole workflow* is cancelled
  after an artifact was uploaded, so cancelling a release run late can
  still publish a partial release. Delete that release by hand if it
  wasn't intended.

### Publishing is idempotent

Re-running publish against an existing release (hand-made, or from a
previous attempt) updates it in place: `gh release upload --clobber`
replaces same-named assets, `SHA256SUMS` is regenerated from the
archives in that run, and the partial-warning block is refreshed.
Re-running never fails with "release already exists" and never
duplicates assets.

## Adding a missing platform afterwards

Say `macos-arm64` was cancelled and the release published without it.
Three ways to add it, best first:

### 1. Re-run failed jobs (preferred)

Actions → the release run → **Re-run failed jobs**. Only the failed /
cancelled platform rebuilds. Note the publish job already *succeeded*
(partial publish), so GitHub does not re-run it — instead, on attempt
2+ each build job adds its own archive to the existing release directly
(`gh release upload --clobber`), merges its entry into the release's
`SHA256SUMS` (other platforms' entries are kept), and removes the
partial warning once all platforms are present. If no release exists
yet on a re-run, the build job does nothing and publish creates it as
usual.

### 2. Re-run all jobs

Actions → the release run → **Re-run all jobs**. Everything rebuilds
and publish re-runs; because publishing is idempotent, the existing
release is updated in place with a fresh, complete `SHA256SUMS`. Slower
(all platforms rebuild) but simplest to reason about.

### 3. Upload a `workflow_dispatch` artifact by hand

If the original run is gone (or predates this workflow — see v0.0.1
below): Actions → Release → Run workflow, branch `main`. That builds
artifacts without publishing. Download the missing platform's artifact,
then rename and upload it — dispatch artifacts are named
`mindvault-main-<sha>-<platform>.tar.gz`, but releases (and the
installers) expect the tag in the name:

```sh
TAG=v0.0.1
PLATFORM=macos-arm64
# Only do this if main is still the tagged commit; otherwise the
# archive would contain newer code than the tag claims.
git rev-parse --short "$TAG"   # must match the <sha> in the artifact name

mv "mindvault-main-<sha>-${PLATFORM}.tar.gz" "mindvault-${TAG}-${PLATFORM}.tar.gz"

# Merge the new archive into the release's SHA256SUMS (never upload an
# archive without its checksum entry; the installers will refuse it).
gh release download "$TAG" --pattern SHA256SUMS --clobber
grep -v "mindvault-${TAG}-${PLATFORM}.tar.gz" SHA256SUMS > SHA256SUMS.new || true
sha256sum "mindvault-${TAG}-${PLATFORM}.tar.gz" >> SHA256SUMS.new
sort -k2,2 SHA256SUMS.new > SHA256SUMS

gh release upload "$TAG" "mindvault-${TAG}-${PLATFORM}.tar.gz" SHA256SUMS --clobber
```

Then remove the partial warning from the release notes if present
(edit the release and delete the marked
`<!-- mindvault-partial-warning -->` block). On macOS use
`shasum -a 256` instead of `sha256sum`.

**Do not move a published tag** to retry a release: anyone who already
downloaded it would silently get different code under the same version.
Fix forward with the paths above, or cut a new patch version.

### v0.0.1 specifically

v0.0.1 was published by hand after the macOS cancellation, using the
old workflow. Re-running that run would still use the old workflow file
from the tagged commit, so it would *not* get the partial-publish or
direct-upload behaviour. To add the macOS archive to v0.0.1, use path 3
above (dispatch artifact + manual `gh release upload --clobber` with a
merged `SHA256SUMS`). The fix applies automatically to every tag cut
after it lands on `main`.

## Linux packaging

- **`.deb`** (new): built in the workflow with plain `dpkg-deb` (no
  fpm/debhelper). Installs the three binaries to `/usr/bin`, the desktop
  entry to `/usr/share/applications`, icons into the hicolor theme, and
  README/LICENSE to `/usr/share/doc/mindvault`. Runtime `Depends`
  mirrors the system libraries GPUI links against (fontconfig, freetype,
  wayland, xkbcommon, X11/xcb, vulkan, dbus). Install with:

  ```sh
  sudo apt install ./mindvault-vX.Y.Z-linux-x86_64.deb
  ```

  Honest limits: it is not lintian-clean, not signed, and not in any apt
  repository, so there are no automatic updates through apt; download
  the new `.deb` per release. It is covered by `SHA256SUMS` like every
  other asset.
- **AppImage: skipped for now.** Bundling GPUI's Wayland/Vulkan/font
  stack into a portable AppImage (linuxdeploy + FUSE runtime) is
  untested and could easily ship a binary that starts on the build
  runner and nowhere else. TODO: evaluate once the `.deb` and tarball
  paths are proven on real machines.
- The `.tar.gz` + `install.sh` path remains the primary Linux install.

## macOS and Windows: unsigned builds

Both are currently **unsigned**, and there is no `.app`/`.dmg` (macOS)
or installer (Windows) yet — just the binaries in a `.tar.gz` / `.zip`,
installed by `install.sh` / `install.ps1`. Expect OS warnings:

- **macOS Gatekeeper:** downloaded binaries are quarantined and macOS
  may refuse to run them ("cannot be opened because the developer
  cannot be verified"). After extracting/installing, clear quarantine:

  ```sh
  xattr -dr com.apple.quarantine <path-to-extracted-binaries>
  ```

  (or right-click → Open once per binary). This is expected for
  unsigned builds, not a sign of tampering — verify `SHA256SUMS` if in
  doubt.
- **Windows SmartScreen:** running the `.exe` may show "Windows
  protected your PC". Choose *More info → Run anyway*. Again, verify
  against `SHA256SUMS` first.

### Signing TODO

- [ ] macOS: Apple Developer Program membership, Developer ID
  Application certificate, codesign + notarize (`notarytool`) in the
  workflow, ideally with a real `.app` bundle and `.dmg`. Store the
  certificate (base64 `.p12`), its password, and notarization
  credentials as GitHub Actions secrets; never commit them.
- [ ] Windows: Authenticode signing — an OV/EV code-signing certificate
  or Azure Trusted Signing — applied to all three `.exe`s in the
  workflow, with credentials in Actions secrets. Consider an
  Inno Setup / NSIS installer at the same time; until then the `.zip`
  + `install.ps1` is the install path (a Windows installer is
  intentionally skipped while builds are unsigned, since SmartScreen
  would flag the installer itself).
- [ ] Revisit once signed: Gatekeeper/SmartScreen instructions above can
  then be dropped, and auto-update can rely on OS trust in addition to
  `SHA256SUMS`.

## Verifying a download

```sh
sha256sum --check SHA256SUMS --ignore-missing
```

(On macOS: `shasum -a 256 --check SHA256SUMS --ignore-missing`.)
`--ignore-missing` lets you verify just the archive you downloaded from
a possibly-partial release.
