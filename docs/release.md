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

3. **Releases are Windows + Linux only** (2026-12-26). A tag builds
   `linux-x86_64` + `windows-x86_64` in parallel, then a publish job
   creates the GitHub Release with:

   | Asset | Platform |
   |---|---|
   | `mindvault-vX.Y.Z-linux-x86_64.tar.gz` | Linux (binaries + `install.sh`) |
   | `mindvault-vX.Y.Z-linux-x86_64.deb` | Debian/Ubuntu package |
   | `mindvault-vX.Y.Z-linux-x86_64.AppImage` | Linux AppImage (non-blocking step) |
   | `mindvault-vX.Y.Z-linux-x86_64.rpm` | Fedora/RHEL package (non-blocking step) |
   | `mindvault-vX.Y.Z-windows-x86_64.zip` | Windows (unsigned unless signing configured) |
   | `mindvault-vX.Y.Z-windows-x86_64-setup.exe` | Windows per-user installer (non-blocking step) |
   | `SHA256SUMS` | SHA-256 of every archive above |
   | `SHA256SUMS.asc` | GPG signature over `SHA256SUMS` (only when configured, [signing.md](signing.md)) |

   **macOS is not currently released**, and there is no Flatpak
   bundle. Their build code is retained behind manual-dispatch
   opt-ins (`include_macos` / `include_flatpak`, both default off)
   that produce artifacts only: a tag release never schedules, waits
   on, or is marked partial by them. Publish completeness is
   Linux + Windows. There is no Android/mobile build in CI at all
   (removed 2026-12-26; `mobile/` code stays parked in the repo).

   Each archive contains `markdown-editor` (GUI), `mindvault` (CLI) and
   `mindvault-mcp` (MCP server), plus icons, the desktop entry and the
   installers. `install.sh` / `install.ps1` download `SHA256SUMS` and
   refuse to install an archive whose checksum doesn't match, so
   `SHA256SUMS` must always list exactly the published archives.

## Release notes: auto-generated changelog

Every release shows **all changes since the previous release**.
`script/changelog.py` reads the git log between the previous `v*`
tag and the new tag and renders categorised markdown (✨ Features,
🐛 Bug fixes, ⚡ Performance, 📚 Documentation, ♻️ Refactors,
🧹 Chores, …, 💥 Breaking changes first, contributors, and a
compare link) from Conventional Commits prefixes; merge commits are
skipped. The publish job runs it and uses the output as the GitHub
Release body, inside a `<!-- mindvault-changelog -->` marked block
that re-runs refresh in place (hand-written notes outside the marked
blocks are preserved). If generation ever fails, publish falls back
to GitHub's `--generate-notes` instead of blocking the release.

The same notes reach users in-app through the update manifest
(below): the update card's **What's new** expands them rendered as
markdown (sanitised — feed HTML is stripped, only https links
survive, nothing from the feed is executed).

## Update manifest (`update.json`) — no GitHub API

The updater never calls the GitHub API: unauthenticated API calls
rate-limit per IP (60/hour, shared behind NAT), which surfaced as
"GitHub rate-limited the update check". Instead:

1. The publish job generates `update.json` (`script/update-manifest.py`)
   from the exact published archives + release notes and commits it
   to `main`.
2. The app fetches
   `https://raw.githubusercontent.com/JaberChowdhury/MindVault/main/update.json`
   (CDN-served) with `If-None-Match`; the ETag + body are persisted,
   so re-checks are 304s. Automatic checks run at the Settings →
   Updates frequency (default every 6 hours, at most one per
   15 minutes across restarts), doubling the interval per
   consecutive failure and honouring `Retry-After`.
3. If the manifest is unreachable, the app falls back to the
   `https://github.com/JaberChowdhury/MindVault/releases/latest`
   redirect: the `Location` tag plus contract asset URLs
   (`releases/download/<tag>/mindvault-<tag>-<platform>.<ext>` and
   `SHA256SUMS`). Checksums still gate installation.
4. `install.sh` / `install.ps1` resolve the latest version the
   same way (manifest, then redirect).

Manifest format (schema 1) — a custom update URL in
Settings → Updates must serve the same shape over https:

```json
{
  "schema": 1,
  "version": "0.0.3",
  "tag": "v0.0.3",
  "name": "MindVault v0.0.3",
  "html_url": "https://github.com/JaberChowdhury/MindVault/releases/tag/v0.0.3",
  "draft": false,
  "prerelease": false,
  "notes": "## What's changed\n- ...",
  "assets": [
    {"name": "mindvault-v0.0.3-linux-x86_64.tar.gz",
     "url": "https://github.com/JaberChowdhury/MindVault/releases/download/v0.0.3/mindvault-v0.0.3-linux-x86_64.tar.gz",
     "size": 12345678},
    {"name": "SHA256SUMS", "url": "https://.../SHA256SUMS", "size": 512}
  ]
}
```

Asset URLs from a custom feed must be https; the archive is only
installed after its SHA-256 matches `SHA256SUMS`.

`CHANGELOG.md` (embedded in Settings → About → Changelog) is
generated by the same script. Before tagging, refresh it so the
shipped build carries its own notes:

```sh
python3 script/changelog.py --update-unreleased   # while developing
python3 script/changelog.py --update-changelog 0.0.2  # at release time
python3 script/changelog.py --version v0.0.2      # preview release body
python3 script/test_changelog.py                  # generator tests
```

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

Say `windows-x86_64` was cancelled and the release published without it.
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
PLATFORM=windows-x86_64
# Only do this if main is still the tagged commit; otherwise the
# archive would contain newer code than the tag claims.
git rev-parse --short "$TAG"   # must match the <sha> in the artifact name

mv "mindvault-main-<sha>-${PLATFORM}.zip" "mindvault-${TAG}-${PLATFORM}.zip"

# Merge the new archive into the release's SHA256SUMS (never upload an
# archive without its checksum entry; the installers will refuse it).
gh release download "$TAG" --pattern SHA256SUMS --clobber
grep -v "mindvault-${TAG}-${PLATFORM}.zip" SHA256SUMS > SHA256SUMS.new || true
sha256sum "mindvault-${TAG}-${PLATFORM}.zip" >> SHA256SUMS.new
sort -k2,2 SHA256SUMS.new > SHA256SUMS

gh release upload "$TAG" "mindvault-${TAG}-${PLATFORM}.zip" SHA256SUMS --clobber
```

Then remove the partial warning from the release notes if present
(edit the release and delete the marked
`<!-- mindvault-partial-warning -->` block).

**Do not move a published tag** to retry a release: anyone who already
downloaded it would silently get different code under the same version.
Fix forward with the paths above, or cut a new patch version.

### v0.0.1 specifically (historical; macOS no longer released)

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
- **AppImage / rpm:** built non-blocking in CI (`packaging/`);
  AppImage bundles only MindVault binaries (host provides
  Wayland/Vulkan/fonts), rpm is unsigned.
- **Flatpak: not a released format.** The bundle never shipped
  (flatpak-builder/appstream validation unproven), so it was removed
  from the tag pipeline; the manifest/scripts remain behind the
  manual `include_flatpak` dispatch opt-in to prove it. See
  `packaging/README.md`.
- The `.tar.gz` + `install.sh` path remains the primary Linux install.

## Windows: unsigned builds (signing is config-only)

Windows builds are currently **unsigned** unless signing has been
configured (see [signing.md](signing.md) for options, exact costs,
and the secrets/vars that activate the pre-wired Azure Artifact
Signing / signtool / GPG hooks). Expect SmartScreen: running the
`.exe` may show "Windows protected your PC" — choose
*More info → Run anyway*. Verify against `SHA256SUMS` first.
The per-user `setup.exe` installer needs no admin and installs to
`%LOCALAPPDATA%\Programs\MindVault`, the same directory
`install.ps1` and the in-app updater use.

macOS is not currently released (no archive, no `.dmg`); if it
returns it will need Apple Developer ID signing + notarization
before it is advertised again.

## Verifying a download

```sh
sha256sum --check SHA256SUMS --ignore-missing
```

`--ignore-missing` lets you verify just the archive you downloaded from
a possibly-partial release. When `SHA256SUMS.asc` is published, verify
it first: `gpg --verify SHA256SUMS.asc SHA256SUMS` (see
[signing.md](signing.md)).
