//! Auto-update (Zed-shaped): check GitHub Releases, offer the update
//! in a banner, and only download/install after the user clicks.
//!
//! The pure half lives here — version comparison, release-asset
//! selection, checksum verification, archive staging and the binary
//! swap — so it is unit-testable without a window. The shell half
//! (banner, timers, restart) is `app/update_pane.rs`.
//!
//! Fetching shells out to the system `curl`, the same pattern as
//! `web.rs`: `Cargo.lock` carries no HTTP client. Extraction shells
//! out to the system `tar` (bsdtar on macOS/Windows reads `.zip`
//! too) for the same reason — no archive crate is in the lock.
//! Nothing downloaded is executed until its SHA-256 matches the
//! release's `SHA256SUMS`; a release without one is refused.
//!
//! Release asset contract (the release workflow must publish these):
//! `mindvault-v<version>-linux-x86_64.tar.gz`,
//! `mindvault-v<version>-macos-arm64.tar.gz`,
//! `mindvault-v<version>-windows-x86_64.zip`, plus `SHA256SUMS`
//! covering them. Each archive holds the `markdown-editor`,
//! `mindvault` and `mindvault-mcp` binaries (at the root or nested,
//! e.g. inside `MindVault.app/Contents/MacOS/`).
//!
//! `MINDVAULT_UPDATE_FEED` overrides the feed URL for testing (an
//! https/http URL, a `file://` URL, or a plain path to a release
//! JSON file); `off` disables checking entirely. Asset URLs from an
//! overridden feed may be `file://`/http so a local fixture release
//! can be exercised end to end; the default feed is https-only.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

/// The default feed: GitHub's "latest stable release" endpoint.
/// 404 means the repository has published no release yet.
pub(crate) const DEFAULT_FEED: &str =
    "https://api.github.com/repos/JaberChowdhury/MindVault/releases/latest";
/// How often the background re-check runs while the app stays open.
pub(crate) const CHECK_INTERVAL: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);
/// Binaries an update archive may carry, swapped as a set so the
/// GUI, CLI and MCP server never end up on different versions.
pub(crate) const BINARIES: [&str; 3] = ["markdown-editor", "mindvault", "mindvault-mcp"];

// ---- versions -------------------------------------------------------------

/// One prerelease identifier (`alpha`, `1`, `rc.2`'s halves).
#[derive(Clone, Debug, PartialEq, Eq)]
enum PreIdent {
    Numeric(u64),
    Text(String),
}

/// A semantic version, parsed from a release tag (`v0.2.0`) or
/// `CARGO_PKG_VERSION`. Hand-rolled: the comparison rules are small
/// and this keeps the updater free of a new dependency.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Version {
    major: u64,
    minor: u64,
    patch: u64,
    pre: Vec<PreIdent>,
}

impl Version {
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        let raw = raw.trim();
        let raw = raw
            .strip_prefix('v')
            .or_else(|| raw.strip_prefix('V'))
            .unwrap_or(raw);
        // Build metadata (`+...`) never affects precedence.
        let raw = raw.split('+').next().unwrap_or(raw);
        let (core, pre) = match raw.split_once('-') {
            Some((core, pre)) => (core, Some(pre)),
            None => (raw, None),
        };
        let mut parts = core.split('.');
        let mut number = |label: &str| -> Result<u64, String> {
            match parts.next() {
                Some(part) if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) => part
                    .parse::<u64>()
                    .map_err(|_| format!("Version {raw:?} has an oversized {label}")),
                _ => Err(format!("Version {raw:?} is not a semantic version")),
            }
        };
        let major = number("major")?;
        // `v0.2` and `v1` are tolerated; missing parts read as zero.
        let minor = if core.contains('.') {
            number("minor")?
        } else {
            0
        };
        let patch = if core.matches('.').count() >= 2 {
            number("patch")?
        } else {
            0
        };
        if parts.next().is_some() {
            return Err(format!("Version {raw:?} is not a semantic version"));
        }
        let mut idents = Vec::new();
        if let Some(pre) = pre {
            if pre.is_empty() {
                return Err(format!("Version {raw:?} has an empty prerelease"));
            }
            for ident in pre.split('.') {
                if ident.is_empty()
                    || !ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
                {
                    return Err(format!("Version {raw:?} has a bad prerelease"));
                }
                if ident.bytes().all(|b| b.is_ascii_digit()) {
                    let value = ident
                        .parse::<u64>()
                        .map_err(|_| format!("Version {raw:?} prerelease is oversized"))?;
                    idents.push(PreIdent::Numeric(value));
                } else {
                    idents.push(PreIdent::Text(ident.to_ascii_lowercase()));
                }
            }
        }
        Ok(Self {
            major,
            minor,
            patch,
            pre: idents,
        })
    }

    /// A development build (`0.1.0-dev`, `0.2.0-nightly.3`): it was
    /// never a release, so there is nothing to update *from*.
    pub(crate) fn is_dev(&self) -> bool {
        self.pre.iter().any(|ident| match ident {
            PreIdent::Text(text) => matches!(
                text.as_str(),
                "dev" | "nightly" | "snapshot" | "dirty" | "local"
            ),
            PreIdent::Numeric(_) => false,
        })
    }

    pub(crate) fn is_prerelease(&self) -> bool {
        !self.pre.is_empty()
    }
}

impl std::fmt::Display for Version {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if !self.pre.is_empty() {
            let parts: Vec<String> = self
                .pre
                .iter()
                .map(|ident| match ident {
                    PreIdent::Numeric(value) => value.to_string(),
                    PreIdent::Text(text) => text.clone(),
                })
                .collect();
            write!(f, "-{}", parts.join("."))?;
        }
        Ok(())
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let core =
            (self.major, self.minor, self.patch).cmp(&(other.major, other.minor, other.patch));
        if core != Ordering::Equal {
            return core;
        }
        // Semver: a release outranks every prerelease of itself.
        match (self.pre.is_empty(), other.pre.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                for (mine, theirs) in self.pre.iter().zip(other.pre.iter()) {
                    let order = match (mine, theirs) {
                        (PreIdent::Numeric(a), PreIdent::Numeric(b)) => a.cmp(b),
                        // Numeric identifiers rank below text ones.
                        (PreIdent::Numeric(_), PreIdent::Text(_)) => Ordering::Less,
                        (PreIdent::Text(_), PreIdent::Numeric(_)) => Ordering::Greater,
                        (PreIdent::Text(a), PreIdent::Text(b)) => a.cmp(b),
                    };
                    if order != Ordering::Equal {
                        return order;
                    }
                }
                // A longer prerelease list outranks its prefix.
                self.pre.len().cmp(&other.pre.len())
            }
        }
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// This build's version, from the package manifest.
pub(crate) fn current_version() -> Version {
    // The manifest version is authored in-repo; if it ever stops
    // parsing, 0.0.0 keeps every release "newer" instead of hiding
    // updates behind a panic.
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version {
        major: 0,
        minor: 0,
        patch: 0,
        pre: Vec::new(),
    })
}

// ---- platform / assets ------------------------------------------------------

/// A platform the release workflow publishes an archive for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Platform {
    LinuxX86_64,
    MacosArm64,
    WindowsX86_64,
}

impl Platform {
    pub(crate) fn current() -> Option<Self> {
        match (std::env::consts::OS, std::env::consts::ARCH) {
            ("linux", "x86_64") => Some(Self::LinuxX86_64),
            ("macos", "aarch64") => Some(Self::MacosArm64),
            ("windows", "x86_64") => Some(Self::WindowsX86_64),
            _ => None,
        }
    }

    /// `<os>-<arch>` as spelled in asset names.
    pub(crate) fn slug(self) -> &'static str {
        match self {
            Self::LinuxX86_64 => "linux-x86_64",
            Self::MacosArm64 => "macos-arm64",
            Self::WindowsX86_64 => "windows-x86_64",
        }
    }

    pub(crate) fn archive_ext(self) -> &'static str {
        match self {
            Self::LinuxX86_64 | Self::MacosArm64 => "tar.gz",
            Self::WindowsX86_64 => "zip",
        }
    }

    /// The exact asset name the release contract promises.
    pub(crate) fn asset_name(self, version: &Version) -> String {
        format!(
            "mindvault-v{version}-{}.{}",
            self.slug(),
            self.archive_ext()
        )
    }
}

/// One downloadable file on a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Asset {
    pub(crate) name: String,
    pub(crate) url: String,
    pub(crate) size: u64,
}

/// A parsed GitHub release (only the fields the updater reads).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Release {
    pub(crate) tag: String,
    pub(crate) name: String,
    pub(crate) html_url: String,
    pub(crate) draft: bool,
    pub(crate) prerelease: bool,
    /// Release-notes markdown (GitHub `body`): the auto-generated
    /// changelog since the previous release. Empty when the
    /// release carries no notes.
    pub(crate) notes: String,
    pub(crate) assets: Vec<Asset>,
}

#[derive(serde::Deserialize)]
struct ReleaseJson {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<AssetJson>,
}

#[derive(serde::Deserialize)]
struct AssetJson {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

pub(crate) fn parse_release(json: &str) -> Result<Release, String> {
    let parsed: ReleaseJson =
        serde_json::from_str(json).map_err(|error| format!("Unreadable release feed: {error}"))?;
    Ok(Release {
        name: parsed
            .name
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| parsed.tag_name.clone()),
        tag: parsed.tag_name,
        html_url: parsed.html_url,
        draft: parsed.draft,
        prerelease: parsed.prerelease,
        notes: parsed.body.unwrap_or_default().trim().to_string(),
        assets: parsed
            .assets
            .into_iter()
            .map(|asset| Asset {
                name: asset.name,
                url: asset.browser_download_url,
                size: asset.size,
            })
            .collect(),
    })
}

/// The archive for `platform`: the contract name first, then any
/// asset ending in `-<slug>.<ext>` so a renamed prefix still works.
pub(crate) fn pick_asset<'a>(
    release: &'a Release,
    version: &Version,
    platform: Platform,
) -> Option<&'a Asset> {
    let exact = platform.asset_name(version);
    release
        .assets
        .iter()
        .find(|asset| asset.name == exact)
        .or_else(|| {
            let suffix = format!("-{}.{}", platform.slug(), platform.archive_ext());
            release
                .assets
                .iter()
                .find(|asset| asset.name.ends_with(&suffix))
        })
}

/// The checksum manifest asset (`SHA256SUMS`, tolerating `.txt`).
pub(crate) fn pick_sums(release: &Release) -> Option<&Asset> {
    release
        .assets
        .iter()
        .find(|asset| asset.name == "SHA256SUMS")
        .or_else(|| {
            release.assets.iter().find(|asset| {
                asset.name.eq_ignore_ascii_case("sha256sums.txt")
                    || asset.name.eq_ignore_ascii_case("sha256sums")
            })
        })
}

/// An update the user can choose to install.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AvailableUpdate {
    pub(crate) version: Version,
    pub(crate) tag: String,
    pub(crate) release_name: String,
    pub(crate) html_url: String,
    /// "What's new" markdown from the release body.
    pub(crate) notes: String,
    pub(crate) asset: Asset,
    pub(crate) sums: Option<Asset>,
    /// The feed was overridden for testing, so `file://`/http asset
    /// URLs are acceptable; the default feed is https-only.
    pub(crate) allow_local_urls: bool,
}

/// What one check concluded. Only `Available` ever paints a banner;
/// the rest are answers for a manual check's notice (auto checks
/// stay silent unless there is something to install).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CheckOutcome {
    UpToDate {
        current: Version,
        latest: Version,
    },
    Available(Box<AvailableUpdate>),
    /// The feed has no stable release yet (GitHub 404, a draft, or
    /// only prereleases).
    NoReleases {
        current: Version,
    },
    /// This build is a dev build; updates do not apply to it.
    DevBuild {
        current: Version,
    },
    /// A newer release exists but publishes nothing for this
    /// OS/architecture (or no archive at all).
    NoAsset {
        current: Version,
        latest: Version,
        platform: Option<Platform>,
    },
}

impl CheckOutcome {
    /// The honest one-liner a manual check reports.
    pub(crate) fn notice(&self) -> String {
        match self {
            Self::UpToDate { current, latest } => {
                if current == latest {
                    format!("MindVault is up to date (v{current}).")
                } else {
                    format!("MindVault v{current} is newer than the latest release (v{latest}).")
                }
            }
            Self::Available(update) => {
                format!("Update available: MindVault v{}.", update.version)
            }
            Self::NoReleases { current } => format!(
                "No releases yet \u{2014} you're running v{current}, and nothing has been published to update to."
            ),
            Self::DevBuild { current } => format!(
                "Development build (v{current}) \u{2014} no releases yet apply to it; updates are for release builds."
            ),
            Self::NoAsset {
                latest, platform, ..
            } => match platform {
                Some(platform) => format!(
                    "MindVault v{latest} is out, but it publishes no {} archive to install.",
                    platform.slug()
                ),
                None => format!(
                    "MindVault v{latest} is out, but there is no build for {} {}.",
                    std::env::consts::OS,
                    std::env::consts::ARCH
                ),
            },
        }
    }
}

/// Decide what a fetched release means for this build. Pure, so
/// every branch is unit-tested without the network.
pub(crate) fn evaluate(
    current: &Version,
    release: Option<&Release>,
    platform: Option<Platform>,
    allow_local_urls: bool,
) -> Result<CheckOutcome, String> {
    if current.is_dev() {
        return Ok(CheckOutcome::DevBuild {
            current: current.clone(),
        });
    }
    let Some(release) = release.filter(|release| !release.draft && !release.prerelease) else {
        return Ok(CheckOutcome::NoReleases {
            current: current.clone(),
        });
    };
    let latest = Version::parse(&release.tag)
        .map_err(|error| format!("Latest release tag {:?}: {error}", release.tag))?;
    if latest.is_prerelease() {
        return Ok(CheckOutcome::NoReleases {
            current: current.clone(),
        });
    }
    if latest <= *current {
        return Ok(CheckOutcome::UpToDate {
            current: current.clone(),
            latest,
        });
    }
    let Some(platform) = platform else {
        return Ok(CheckOutcome::NoAsset {
            current: current.clone(),
            latest,
            platform: None,
        });
    };
    let Some(asset) = pick_asset(release, &latest, platform) else {
        return Ok(CheckOutcome::NoAsset {
            current: current.clone(),
            latest,
            platform: Some(platform),
        });
    };
    Ok(CheckOutcome::Available(Box::new(AvailableUpdate {
        version: latest,
        tag: release.tag.clone(),
        release_name: release.name.clone(),
        html_url: release.html_url.clone(),
        notes: release.notes.clone(),
        asset: asset.clone(),
        sums: pick_sums(release).cloned(),
        allow_local_urls,
    })))
}

// ---- feed fetching (curl subprocess, like web.rs) ---------------------------

/// The feed to check: `MINDVAULT_UPDATE_FEED` when set (`off`/`none`
/// disables), else the GitHub latest-release endpoint.
pub(crate) fn feed() -> Option<String> {
    match std::env::var("MINDVAULT_UPDATE_FEED") {
        Ok(value) => {
            let value = value.trim().to_string();
            if value.is_empty() || value.eq_ignore_ascii_case("off") || value == "none" {
                None
            } else {
                Some(value)
            }
        }
        Err(_) => Some(DEFAULT_FEED.to_string()),
    }
}

fn curl_error(error: &std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::NotFound {
        "curl is not installed; the updater fetches with the system curl".to_string()
    } else {
        format!("Could not run curl: {error}")
    }
}

fn check_url(url: &str, allow_local: bool) -> Result<(), String> {
    if url.chars().any(|c| c.is_control() || c == ' ') || url.starts_with('-') {
        return Err(format!("Refusing a malformed update URL: {url:?}"));
    }
    if url.starts_with("https://") {
        return Ok(());
    }
    if allow_local && (url.starts_with("http://") || url.starts_with("file://")) {
        return Ok(());
    }
    Err(format!(
        "Refusing a non-https update URL from the release feed: {url}"
    ))
}

/// Fetch the latest release. `Ok(None)` is "no release published"
/// (GitHub answers 404 for `/releases/latest` until one exists).
/// Blocking — call on a background executor.
pub(crate) fn fetch_release(feed: &str) -> Result<Option<Release>, String> {
    // A plain path (or file://) feed is a local fixture release.
    let local_path = feed
        .strip_prefix("file://")
        .map(PathBuf::from)
        .or_else(|| (!feed.contains("://")).then(|| PathBuf::from(feed)));
    if let Some(path) = local_path {
        let text = std::fs::read_to_string(&path)
            .map_err(|error| format!("Could not read update feed {}: {error}", path.display()))?;
        return parse_release(&text).map(Some);
    }
    let allow_local = feed != DEFAULT_FEED;
    check_url(feed, allow_local)?;
    let protos = if allow_local { "=https,http" } else { "=https" };
    let output = std::process::Command::new("curl")
        .args([
            "-q",
            "-sSL",
            "--compressed",
            "--max-time",
            "30",
            "--connect-timeout",
            "10",
            "--max-redirs",
            "5",
            "--max-filesize",
            "4194304",
            "--proto",
            protos,
            "--proto-redir",
            protos,
            "-A",
            &format!("MindVault/{} (updater)", env!("CARGO_PKG_VERSION")),
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            "X-GitHub-Api-Version: 2022-11-28",
            "-w",
            "\n%{http_code}",
            "--",
            feed,
        ])
        .output()
        .map_err(|error| curl_error(&error))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let (body, status) = match stdout.rsplit_once('\n') {
        Some((body, status)) => (body, status.trim().to_string()),
        None => (stdout.as_ref(), String::new()),
    };
    let code: u32 = status.parse().unwrap_or(0);
    if code == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&code) {
        if code == 403 || code == 429 {
            return Err("GitHub rate-limited the update check; try again later".to_string());
        }
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim().lines().last().unwrap_or("network error");
        return Err(format!("Update check failed (HTTP {code}): {detail}"));
    }
    parse_release(body).map(Some)
}

/// One full check against `feed`. Blocking — background executor.
pub(crate) fn check(feed: &str) -> Result<CheckOutcome, String> {
    let current = current_version();
    if current.is_dev() {
        return evaluate(&current, None, Platform::current(), false);
    }
    let release = fetch_release(feed)?;
    evaluate(
        &current,
        release.as_ref(),
        Platform::current(),
        feed != DEFAULT_FEED,
    )
}

// ---- checksums ---------------------------------------------------------------

/// Parse a `SHA256SUMS` manifest: `<hex>  <name>` per line (the
/// `*name` binary marker and `./` prefixes are tolerated). Names
/// are keyed by basename, which is how assets are looked up.
pub(crate) fn parse_sums(text: &str) -> HashMap<String, String> {
    let mut sums = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((hex, name)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let hex = hex.trim().to_ascii_lowercase();
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let name = name.trim().trim_start_matches('*').trim();
        let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
        if !base.is_empty() {
            sums.insert(base.to_string(), hex);
        }
    }
    sums
}

/// SHA-256 of a file, hex-encoded, streamed so a large archive
/// never sits in memory whole.
pub(crate) fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read as _;
    let mut file = std::fs::File::open(path)
        .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("Could not read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

/// Verify `path` against the manifest entry for `asset_name`.
/// A missing entry is a refusal, never a pass.
pub(crate) fn verify_checksum(
    path: &Path,
    asset_name: &str,
    sums_text: &str,
) -> Result<(), String> {
    let sums = parse_sums(sums_text);
    let Some(expected) = sums.get(asset_name) else {
        return Err(format!(
            "SHA256SUMS has no entry for {asset_name}; refusing to install an unverified download"
        ));
    };
    let actual = sha256_file(path)?;
    if actual != *expected {
        return Err(format!(
            "Checksum mismatch for {asset_name} (expected {expected}, got {actual}); the download was discarded"
        ));
    }
    Ok(())
}

// ---- download + install --------------------------------------------------------

/// Where an update is staged: `<temp>/mindvault-update-<version>`.
/// Deterministic so the banner can poll the archive's size for
/// progress while curl writes it.
pub(crate) fn staging_dir(version: &Version) -> PathBuf {
    std::env::temp_dir().join(format!("mindvault-update-{version}"))
}

pub(crate) fn staged_asset_path(update: &AvailableUpdate) -> PathBuf {
    staging_dir(&update.version).join(&update.asset.name)
}

/// Download `url` to `path` with curl. Blocking.
fn download(url: &str, path: &Path, allow_local: bool) -> Result<(), String> {
    check_url(url, allow_local)?;
    let protos = if allow_local {
        "=https,http,file"
    } else {
        "=https"
    };
    let output = std::process::Command::new("curl")
        .args([
            "-q",
            "-sSL",
            "--max-time",
            "900",
            "--connect-timeout",
            "15",
            "--max-redirs",
            "10",
            "--proto",
            protos,
            "--proto-redir",
            protos,
            "-A",
            &format!("MindVault/{} (updater)", env!("CARGO_PKG_VERSION")),
            "-o",
        ])
        .arg(path)
        .args(["-w", "%{http_code}", "--", url])
        .output()
        .map_err(|error| curl_error(&error))?;
    let code: u32 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap_or(0);
    // file:// downloads report 000; success is curl's exit + a file.
    let ok = output.status.success() && path.is_file() && (code == 0 || (200..300).contains(&code));
    if !ok {
        let detail = String::from_utf8_lossy(&output.stderr);
        let detail = detail.trim().lines().last().unwrap_or("network error");
        return Err(format!("Download failed (HTTP {code}): {detail}"));
    }
    Ok(())
}

/// Whether an archive entry is safe to extract: relative, no `..`
/// escape, and not a link (links are how a tarball writes outside
/// its destination). `listing` is one `tar -tvf` line.
fn entry_is_safe(listing: &str) -> bool {
    // Verbose tar lines start with the type character: `-` file,
    // `d` directory, `l`/`h` links (refused), others refused too.
    let Some(kind) = listing.chars().next() else {
        return false;
    };
    if !matches!(kind, '-' | 'd') {
        return false;
    }
    // The name is the last whitespace-separated field in both GNU
    // and bsdtar verbose listings for our asset names (no spaces).
    let Some(name) = listing.split_whitespace().last() else {
        return false;
    };
    !name.starts_with('/')
        && !name.starts_with('\\')
        && !name
            .split(['/', '\\'])
            .any(|part| part == ".." || part.contains(':'))
}

/// Extract `archive` into `dest` with the system tar, after
/// vetting every entry. Blocking.
fn extract_archive(archive: &Path, dest: &Path) -> Result<(), String> {
    let listing = std::process::Command::new("tar")
        .arg("-tvf")
        .arg(archive)
        .output()
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                "tar is not installed; the updater extracts with the system tar".to_string()
            } else {
                format!("Could not run tar: {error}")
            }
        })?;
    if !listing.status.success() {
        return Err(format!(
            "Could not read the update archive {}",
            archive.display()
        ));
    }
    for line in String::from_utf8_lossy(&listing.stdout).lines() {
        if !line.trim().is_empty() && !entry_is_safe(line) {
            return Err(format!(
                "Refusing the update archive: unsafe entry {line:?}"
            ));
        }
    }
    std::fs::create_dir_all(dest)
        .map_err(|error| format!("Could not create {}: {error}", dest.display()))?;
    let status = std::process::Command::new("tar")
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .status()
        .map_err(|error| format!("Could not run tar: {error}"))?;
    if !status.success() {
        return Err("Extracting the update archive failed".to_string());
    }
    Ok(())
}

/// The known binaries inside an extracted archive, shallowest path
/// per name (an `.app` bundle nests them; a flat tarball does not).
fn find_binaries(root: &Path) -> Vec<(String, PathBuf)> {
    fn walk(dir: &Path, depth: usize, found: &mut Vec<(String, PathBuf, usize)>) {
        if depth > 6 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, depth + 1, found);
            } else if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                let stem = name.strip_suffix(".exe").unwrap_or(name);
                if BINARIES.contains(&stem) {
                    found.push((name.to_string(), path, depth));
                }
            }
        }
    }
    let mut found = Vec::new();
    walk(root, 0, &mut found);
    let mut chosen: Vec<(String, PathBuf)> = Vec::new();
    for name in BINARIES {
        let best = found
            .iter()
            .filter(|(held, _, _)| held.strip_suffix(".exe").unwrap_or(held) == name)
            .min_by_key(|(_, _, depth)| *depth);
        if let Some((held, path, _)) = best {
            chosen.push((held.clone(), path.clone()));
        }
    }
    chosen
}

/// Atomically-ish swap staged binaries into `exe_dir`: each new
/// binary is copied beside its target first (same filesystem, so
/// the rename is atomic), the old one moves to `<name>.old`, then
/// the new one renames into place. Any failure rolls the set back
/// so the install is never half one version, half another.
pub(crate) fn swap_binaries(
    staged: &[(String, PathBuf)],
    exe_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let pid = std::process::id();
    let mut done: Vec<(PathBuf, PathBuf)> = Vec::new(); // (target, backup)
    let rollback = |done: &[(PathBuf, PathBuf)]| {
        for (target, backup) in done.iter().rev() {
            let _ = std::fs::remove_file(target);
            if backup.exists() {
                let _ = std::fs::rename(backup, target);
            }
        }
    };
    for (name, source) in staged {
        let target = exe_dir.join(name);
        let incoming = exe_dir.join(format!(".{name}.new-{pid}"));
        let backup = exe_dir.join(format!("{name}.old"));
        let step = (|| -> Result<(), String> {
            std::fs::copy(source, &incoming).map_err(|error| {
                format!(
                    "Could not stage {name} into {} (is the install folder writable?): {error}",
                    exe_dir.display()
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = std::fs::set_permissions(&incoming, std::fs::Permissions::from_mode(0o755));
            }
            if target.exists() {
                let _ = std::fs::remove_file(&backup);
                std::fs::rename(&target, &backup)
                    .map_err(|error| format!("Could not back up {name}: {error}"))?;
            }
            std::fs::rename(&incoming, &target).map_err(|error| {
                // Put the old binary back before reporting.
                if backup.exists() && !target.exists() {
                    let _ = std::fs::rename(&backup, &target);
                }
                format!("Could not install {name}: {error}")
            })?;
            Ok(())
        })();
        match step {
            Ok(()) => done.push((target, backup)),
            Err(error) => {
                let _ = std::fs::remove_file(&incoming);
                rollback(&done);
                return Err(error);
            }
        }
    }
    Ok(done.into_iter().map(|(target, _)| target).collect())
}

/// The Windows helper: a running `.exe` cannot be replaced, so the
/// swap waits for this process to exit, then moves the staged
/// binaries in (keeping `.old` backups) and relaunches. Pure text
/// generation so it is testable off Windows.
pub(crate) fn windows_helper_script(
    pid: u32,
    staged: &[(String, PathBuf)],
    exe_dir: &Path,
    relaunch: &Path,
) -> String {
    let quote = |path: &Path| path.display().to_string().replace('\'', "''");
    let mut script = String::from(
        "# MindVault update helper: swaps binaries after the app exits.\n\
         $ErrorActionPreference = 'Stop'\n",
    );
    script.push_str(&format!(
        "for ($i = 0; $i -lt 240; $i++) {{\n  if (-not (Get-Process -Id {pid} -ErrorAction SilentlyContinue)) {{ break }}\n  Start-Sleep -Milliseconds 500\n}}\n"
    ));
    for (name, source) in staged {
        let target = exe_dir.join(name);
        script.push_str(&format!(
            "if (Test-Path -LiteralPath '{target}') {{\n  Remove-Item -LiteralPath '{target}.old' -Force -ErrorAction SilentlyContinue\n  Move-Item -LiteralPath '{target}' -Destination '{target}.old' -Force\n}}\nMove-Item -LiteralPath '{source}' -Destination '{target}' -Force\n",
            target = quote(&target),
            source = quote(source),
        ));
    }
    script.push_str(&format!("Start-Process -FilePath '{}'\n", quote(relaunch)));
    script
}

/// What a finished download+install needs from the shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum InstallOutcome {
    /// Binaries swapped in place; spawn `exe` and quit.
    Restart { exe: PathBuf },
    /// Windows: spawn the helper (hidden PowerShell), then quit;
    /// it swaps after exit and relaunches `exe`.
    StagedWindows { helper: PathBuf, exe: PathBuf },
    /// Downloaded and verified, but not swapped (e.g. macOS
    /// outside an `.app` bundle): say where it is, honestly.
    Notice(String),
}

/// Download, verify, extract and install `update` over the
/// binaries beside `current_exe`. Blocking — background executor.
/// Only ever called after the user's explicit click.
pub(crate) fn download_and_install(
    update: &AvailableUpdate,
    current_exe: &Path,
) -> Result<InstallOutcome, String> {
    let Some(sums) = &update.sums else {
        return Err(format!(
            "MindVault v{} publishes no SHA256SUMS, so the download cannot be verified; refusing to install it",
            update.version
        ));
    };
    let staging = staging_dir(&update.version);
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)
        .map_err(|error| format!("Could not create {}: {error}", staging.display()))?;

    let archive = staged_asset_path(update);
    download(&update.asset.url, &archive, update.allow_local_urls)?;
    let sums_path = staging.join(&sums.name);
    download(&sums.url, &sums_path, update.allow_local_urls)?;
    let sums_text = std::fs::read_to_string(&sums_path)
        .map_err(|error| format!("Could not read SHA256SUMS: {error}"))?;
    if let Err(error) = verify_checksum(&archive, &update.asset.name, &sums_text) {
        let _ = std::fs::remove_file(&archive);
        return Err(error);
    }

    let extracted = staging.join("extracted");
    extract_archive(&archive, &extracted)?;
    let staged = find_binaries(&extracted);
    let has_main = staged.iter().any(|(name, _)| {
        matches!(
            name.strip_suffix(".exe").unwrap_or(name),
            "markdown-editor" | "mindvault"
        )
    });
    if !has_main {
        return Err(format!(
            "The v{} archive holds no MindVault binary; nothing was installed",
            update.version
        ));
    }
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "Could not locate the install folder".to_string())?
        .to_path_buf();

    if cfg!(target_os = "windows") {
        let helper = staging.join("mindvault-update.ps1");
        let script = windows_helper_script(std::process::id(), &staged, &exe_dir, current_exe);
        std::fs::write(&helper, script)
            .map_err(|error| format!("Could not write the update helper: {error}"))?;
        return Ok(InstallOutcome::StagedWindows {
            helper,
            exe: current_exe.to_path_buf(),
        });
    }
    if cfg!(target_os = "macos") && !is_in_app_bundle(current_exe) {
        return Ok(InstallOutcome::Notice(format!(
            "MindVault v{} downloaded and verified, but this copy is not inside an .app bundle, so it was not swapped in place. The new binaries are in {}.",
            update.version,
            extracted.display()
        )));
    }
    swap_binaries(&staged, &exe_dir)?;
    Ok(InstallOutcome::Restart {
        exe: current_exe.to_path_buf(),
    })
}

/// `…/MindVault.app/Contents/MacOS/<binary>` — the layout where an
/// in-place binary swap is the whole install.
fn is_in_app_bundle(exe: &Path) -> bool {
    let parts: Vec<String> = exe
        .components()
        .map(|part| part.as_os_str().to_string_lossy().to_string())
        .collect();
    parts.windows(3).any(|window| {
        window[0].ends_with(".app") && window[1] == "Contents" && window[2] == "MacOS"
    })
}

// ---- release notes rendering model ---------------------------------------------

/// One display line of release-notes markdown. The banner renders
/// these as plain styled text only: raw HTML, images and link
/// targets from the feed are never executed or fetched, links keep
/// their label (the banner's "Release notes" button opens the
/// release page for the full text).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NotesLine {
    Heading(String),
    Bullet(String),
    Text(String),
}

/// Strip inline markdown/HTML from one line, keeping readable text:
/// `**bold**`/`code` markers drop, `[label](url)` keeps the label,
/// `<tag>`/comments vanish, emphasis underscores drop.
fn notes_inline(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '<' => {
                // Skip to the closing '>' (tags and <!-- comments -->).
                for next in chars.by_ref() {
                    if next == '>' {
                        break;
                    }
                }
            }
            '[' => {
                let label: String = chars.by_ref().take_while(|c| *c != ']').collect();
                if chars.peek() == Some(&'(') {
                    for next in chars.by_ref() {
                        if next == ')' {
                            break;
                        }
                    }
                    out.push_str(&label);
                } else {
                    out.push('[');
                    out.push_str(&label);
                    out.push(']');
                }
            }
            '*' | '`' => {}
            '!' if chars.peek() == Some(&'[') => {}
            _ => out.push(ch),
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parse release-notes markdown into display lines (headings,
/// bullets, paragraphs). Blank lines and horizontal rules drop;
/// the partial-warning blockquote is kept as text. Capped so a
/// pathological body cannot paint unbounded rows.
pub(crate) fn notes_lines(notes: &str) -> Vec<NotesLine> {
    let mut lines = Vec::new();
    let mut in_comment = false;
    for raw in notes.lines() {
        let trimmed = raw.trim();
        if in_comment {
            if trimmed.contains("-->") {
                in_comment = false;
            }
            continue;
        }
        if trimmed.starts_with("<!--") {
            if !trimmed.contains("-->") {
                in_comment = true;
            }
            continue;
        }
        if trimmed.is_empty() || matches!(trimmed, "---" | "***" | "___") {
            continue;
        }
        let line = if let Some(heading) = trimmed
            .strip_prefix("### ")
            .or_else(|| trimmed.strip_prefix("## "))
            .or_else(|| trimmed.strip_prefix("# "))
        {
            NotesLine::Heading(notes_inline(heading))
        } else if let Some(bullet) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            NotesLine::Bullet(notes_inline(bullet))
        } else {
            NotesLine::Text(notes_inline(trimmed.trim_start_matches("> ")))
        };
        let empty = match &line {
            NotesLine::Heading(text) | NotesLine::Bullet(text) | NotesLine::Text(text) => {
                text.is_empty()
            }
        };
        if !empty {
            lines.push(line);
        }
        if lines.len() >= 400 {
            lines.push(NotesLine::Text(
                "… (truncated — open Release notes for the full list)".to_string(),
            ));
            break;
        }
    }
    lines
}

// ---- shell state ---------------------------------------------------------------

/// Where the updater is, for the banner. `Available` is the only
/// state that asks the user anything; installing never starts
/// without the click that moves it to `Downloading`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdateState {
    Idle,
    Checking,
    Available(Box<AvailableUpdate>),
    Downloading {
        update: Box<AvailableUpdate>,
        downloaded: u64,
    },
    Installing {
        update: Box<AvailableUpdate>,
    },
    /// Downloaded, verified and installed (or, on Windows, staged
    /// with its swap helper). The app never restarts itself: this
    /// state waits for the user to click "Restart now" (Zed-style),
    /// however long that takes. `exe` is what to relaunch;
    /// `windows_helper`, when present, must run first and performs
    /// the swap + relaunch after this process exits.
    ReadyToRestart {
        update: Box<AvailableUpdate>,
        exe: std::path::PathBuf,
        windows_helper: Option<std::path::PathBuf>,
    },
    /// The last attempt failed; the update is kept for a retry
    /// click when there is one.
    Failed {
        message: String,
        update: Option<Box<AvailableUpdate>>,
    },
}

/// Updater state held by the shell, including the version the user
/// dismissed (a periodic re-check must not resurrect its banner;
/// a newer release still may).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Updater {
    pub(crate) state: UpdateState,
    pub(crate) dismissed: Option<Version>,
    /// Prompt "What's new" expansion (release notes panel).
    pub(crate) show_notes: bool,
    /// The compact prompt was dismissed with "Later" while an
    /// update is ready to restart into. The state (and the
    /// installed update) is kept; a manual check re-shows it.
    pub(crate) prompt_hidden: bool,
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            state: UpdateState::Idle,
            dismissed: None,
            show_notes: false,
            prompt_hidden: false,
        }
    }
}

impl Updater {
    /// Fold a check outcome in. Returns the notice to show for a
    /// manual check (`None` for silent auto checks and for the
    /// banner case, which speaks for itself).
    pub(crate) fn apply_outcome(&mut self, outcome: CheckOutcome, manual: bool) -> Option<String> {
        // A download/install/ready-to-restart is never replaced by
        // a (periodic) re-check finding the same or a newer release.
        if matches!(
            self.state,
            UpdateState::Downloading { .. }
                | UpdateState::Installing { .. }
                | UpdateState::ReadyToRestart { .. }
        ) {
            return None;
        }
        match outcome {
            CheckOutcome::Available(update) => {
                if !manual && self.dismissed.as_ref() == Some(&update.version) {
                    self.state = UpdateState::Idle;
                    return None;
                }
                // The banner speaks for itself; no duplicate notice.
                self.state = UpdateState::Available(update);
                None
            }
            other @ (CheckOutcome::UpToDate { .. }
            | CheckOutcome::NoReleases { .. }
            | CheckOutcome::DevBuild { .. }
            | CheckOutcome::NoAsset { .. }) => {
                // A re-check that finds nothing newer clears a
                // stale banner, but never interrupts a download.
                if !matches!(
                    self.state,
                    UpdateState::Downloading { .. } | UpdateState::Installing { .. }
                ) {
                    self.state = UpdateState::Idle;
                }
                manual.then(|| other.notice())
            }
        }
    }

    pub(crate) fn busy(&self) -> bool {
        matches!(
            self.state,
            UpdateState::Checking
                | UpdateState::Downloading { .. }
                | UpdateState::Installing { .. }
        )
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn release(tag: &str, assets: &[&str]) -> Release {
        Release {
            tag: tag.to_string(),
            name: format!("MindVault {tag}"),
            html_url: "https://example.invalid/releases".to_string(),
            draft: false,
            prerelease: false,
            notes: "## What's new\n\n### Bug fixes\n\n- **icon:** dock icon".to_string(),
            assets: assets
                .iter()
                .map(|name| Asset {
                    name: name.to_string(),
                    url: format!("https://example.invalid/{name}"),
                    size: 42,
                })
                .collect(),
        }
    }

    #[test]
    fn semver_orders_releases_and_prereleases() {
        let v = |raw: &str| Version::parse(raw).unwrap();
        assert!(v("v0.2.0") > v("0.1.0"));
        assert!(v("1.0.0") > v("0.99.99"));
        assert!(v("0.1.1") > v("0.1.0"));
        assert_eq!(v("v1.2"), v("1.2.0"));
        assert_eq!(v("1.0.0+build.5"), v("1.0.0"));
        // Prerelease precedence, semver.org's own chain.
        assert!(v("1.0.0-alpha") < v("1.0.0-alpha.1"));
        assert!(v("1.0.0-alpha.1") < v("1.0.0-alpha.beta"));
        assert!(v("1.0.0-alpha.beta") < v("1.0.0-beta"));
        assert!(v("1.0.0-beta") < v("1.0.0-beta.2"));
        assert!(v("1.0.0-beta.2") < v("1.0.0-beta.11"));
        assert!(v("1.0.0-beta.11") < v("1.0.0-rc.1"));
        assert!(v("1.0.0-rc.1") < v("1.0.0"));
        assert!(Version::parse("banana").is_err());
        assert!(Version::parse("1.2.3.4").is_err());
        assert!(Version::parse("").is_err());
        assert!(v("0.1.0-dev").is_dev());
        assert!(!v("0.1.0").is_dev());
        assert_eq!(v("v0.2.0").to_string(), "0.2.0");
    }

    #[test]
    fn asset_pick_matches_the_release_contract() {
        let version = Version::parse("0.2.0").unwrap();
        let held = release(
            "v0.2.0",
            &[
                "mindvault-v0.2.0-linux-x86_64.tar.gz",
                "mindvault-v0.2.0-macos-arm64.tar.gz",
                "mindvault-v0.2.0-windows-x86_64.zip",
                "SHA256SUMS",
            ],
        );
        assert_eq!(
            pick_asset(&held, &version, Platform::LinuxX86_64).map(|a| a.name.as_str()),
            Some("mindvault-v0.2.0-linux-x86_64.tar.gz")
        );
        assert_eq!(
            pick_asset(&held, &version, Platform::MacosArm64).map(|a| a.name.as_str()),
            Some("mindvault-v0.2.0-macos-arm64.tar.gz")
        );
        assert_eq!(
            pick_asset(&held, &version, Platform::WindowsX86_64).map(|a| a.name.as_str()),
            Some("mindvault-v0.2.0-windows-x86_64.zip")
        );
        assert_eq!(
            pick_sums(&held).map(|a| a.name.as_str()),
            Some("SHA256SUMS")
        );
        // A renamed prefix still resolves by suffix; a missing
        // platform does not resolve to another platform's archive.
        let renamed = release("v0.2.0", &["MindVault-linux-x86_64.tar.gz"]);
        assert!(pick_asset(&renamed, &version, Platform::LinuxX86_64).is_some());
        assert!(pick_asset(&renamed, &version, Platform::MacosArm64).is_none());
        assert!(pick_sums(&renamed).is_none());
    }

    #[test]
    fn release_json_parses_github_shape() {
        let json = r#"{
            "tag_name": "v0.2.0",
            "name": "MindVault 0.2.0",
            "html_url": "https://github.com/JaberChowdhury/MindVault/releases/tag/v0.2.0",
            "draft": false,
            "prerelease": false,
            "assets": [
                {"name": "mindvault-v0.2.0-linux-x86_64.tar.gz",
                 "browser_download_url": "https://example.invalid/a.tar.gz",
                 "size": 12345},
                {"name": "SHA256SUMS",
                 "browser_download_url": "https://example.invalid/SHA256SUMS",
                 "size": 200}
            ]
        }"#;
        let parsed = parse_release(json).unwrap();
        assert_eq!(parsed.tag, "v0.2.0");
        assert_eq!(parsed.assets.len(), 2);
        assert_eq!(parsed.assets[0].size, 12345);
        assert!(parse_release("not json").is_err());
        assert!(parse_release("{}").is_err());
    }

    #[test]
    fn evaluate_covers_no_release_dev_and_newer() {
        let current = Version::parse("0.1.0").unwrap();
        // No release published yet.
        let outcome = evaluate(&current, None, Some(Platform::LinuxX86_64), false).unwrap();
        assert!(matches!(outcome, CheckOutcome::NoReleases { .. }));
        assert!(outcome.notice().contains("No releases yet"));
        // Dev build: honest, never offered an install.
        let dev = Version::parse("0.1.0-dev").unwrap();
        let newer = release("v9.9.9", &["mindvault-v9.9.9-linux-x86_64.tar.gz"]);
        let outcome = evaluate(&dev, Some(&newer), Some(Platform::LinuxX86_64), false).unwrap();
        assert!(matches!(outcome, CheckOutcome::DevBuild { .. }));
        // Same version: up to date.
        let same = release("v0.1.0", &[]);
        let outcome = evaluate(&current, Some(&same), Some(Platform::LinuxX86_64), false).unwrap();
        assert!(matches!(outcome, CheckOutcome::UpToDate { .. }));
        // Newer with our asset: available, sums attached.
        let next = release(
            "v0.2.0",
            &["mindvault-v0.2.0-linux-x86_64.tar.gz", "SHA256SUMS"],
        );
        let outcome = evaluate(&current, Some(&next), Some(Platform::LinuxX86_64), false).unwrap();
        match outcome {
            CheckOutcome::Available(update) => {
                assert_eq!(update.version.to_string(), "0.2.0");
                assert!(update.sums.is_some());
            }
            other @ (CheckOutcome::UpToDate { .. }
            | CheckOutcome::NoReleases { .. }
            | CheckOutcome::DevBuild { .. }
            | CheckOutcome::NoAsset { .. }) => panic!("expected Available, got {other:?}"),
        }
        // Newer without our platform's archive: honest NoAsset.
        let outcome =
            evaluate(&current, Some(&next), Some(Platform::WindowsX86_64), false).unwrap();
        assert!(matches!(outcome, CheckOutcome::NoAsset { .. }));
        // Prerelease-only feed reads as no stable release.
        let mut pre = release("v0.2.0-rc.1", &[]);
        pre.prerelease = true;
        let outcome = evaluate(&current, Some(&pre), Some(Platform::LinuxX86_64), false).unwrap();
        assert!(matches!(outcome, CheckOutcome::NoReleases { .. }));
    }

    #[test]
    fn checksum_parse_and_verify() {
        let dir =
            std::env::temp_dir().join(format!("mindvault-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("mindvault-v0.2.0-linux-x86_64.tar.gz");
        std::fs::write(&file, b"fake archive bytes").unwrap();
        let digest = sha256_file(&file).unwrap();
        assert_eq!(digest.len(), 64);
        // GNU format, binary marker, ./ prefix, comment, junk lines.
        let sums = format!(
            "# sums\n{digest} *./mindvault-v0.2.0-linux-x86_64.tar.gz\nnot-a-sum line\n{}  other.tar.gz\n",
            "0".repeat(64)
        );
        assert!(verify_checksum(&file, "mindvault-v0.2.0-linux-x86_64.tar.gz", &sums).is_ok());
        // Wrong digest and missing entry both refuse.
        let wrong = format!("{}  mindvault-v0.2.0-linux-x86_64.tar.gz\n", "0".repeat(64));
        assert!(verify_checksum(&file, "mindvault-v0.2.0-linux-x86_64.tar.gz", &wrong).is_err());
        assert!(verify_checksum(&file, "absent.tar.gz", &sums).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn swap_replaces_binaries_and_keeps_old() {
        let base = std::env::temp_dir().join(format!("mindvault-swap-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let staged_dir = base.join("staged");
        let install_dir = base.join("install");
        std::fs::create_dir_all(&staged_dir).unwrap();
        std::fs::create_dir_all(&install_dir).unwrap();
        std::fs::write(install_dir.join("markdown-editor"), b"old gui").unwrap();
        std::fs::write(staged_dir.join("markdown-editor"), b"new gui").unwrap();
        std::fs::write(staged_dir.join("mindvault"), b"new cli").unwrap();
        let staged = vec![
            (
                "markdown-editor".to_string(),
                staged_dir.join("markdown-editor"),
            ),
            ("mindvault".to_string(), staged_dir.join("mindvault")),
        ];
        let installed = swap_binaries(&staged, &install_dir).unwrap();
        assert_eq!(installed.len(), 2);
        assert_eq!(
            std::fs::read(install_dir.join("markdown-editor")).unwrap(),
            b"new gui"
        );
        assert_eq!(
            std::fs::read(install_dir.join("markdown-editor.old")).unwrap(),
            b"old gui"
        );
        assert_eq!(
            std::fs::read(install_dir.join("mindvault")).unwrap(),
            b"new cli"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn windows_helper_waits_swaps_and_relaunches() {
        let staged = vec![(
            "markdown-editor.exe".to_string(),
            PathBuf::from(r"C:\Temp\mindvault-update\extracted\markdown-editor.exe"),
        )];
        let script = windows_helper_script(
            4242,
            &staged,
            Path::new(r"C:\Program Files\MindVault"),
            Path::new(r"C:\Program Files\MindVault\markdown-editor.exe"),
        );
        assert!(script.contains("Get-Process -Id 4242"), "{script}");
        assert!(script.contains("markdown-editor.exe.old"), "{script}");
        assert!(script.contains("Move-Item"), "{script}");
        assert!(script.contains("Start-Process"), "{script}");
    }

    #[test]
    fn archive_entries_are_vetted() {
        assert!(entry_is_safe(
            "-rw-r--r-- user/group 123 2026-01-01 00:00 markdown-editor"
        ));
        assert!(entry_is_safe(
            "drwxr-xr-x user/group 0 2026-01-01 00:00 MindVault.app/"
        ));
        assert!(!entry_is_safe(
            "-rw-r--r-- user/group 123 2026-01-01 00:00 ../evil"
        ));
        assert!(!entry_is_safe(
            "-rw-r--r-- user/group 123 2026-01-01 00:00 /etc/passwd"
        ));
        assert!(!entry_is_safe(
            "lrwxrwxrwx user/group 0 2026-01-01 00:00 link -> /etc"
        ));
        assert!(!entry_is_safe(
            "hrw-r--r-- user/group 0 2026-01-01 00:00 hardlink"
        ));
    }

    #[test]
    fn download_verify_extract_swap_end_to_end() {
        // A fixture release on disk, exercised through the real
        // curl/tar pipeline via file:// URLs (the testing feed).
        let base = std::env::temp_dir().join(format!("mindvault-e2e-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let payload = base.join("payload");
        let install = base.join("install");
        std::fs::create_dir_all(&payload).unwrap();
        std::fs::create_dir_all(&install).unwrap();
        for name in BINARIES {
            std::fs::write(payload.join(name), format!("new {name}")).unwrap();
        }
        std::fs::write(install.join("markdown-editor"), b"old gui").unwrap();
        let asset_name = "mindvault-v0.9.9-linux-x86_64.tar.gz";
        let archive = base.join(asset_name);
        let status = std::process::Command::new("tar")
            .arg("-czf")
            .arg(&archive)
            .arg("-C")
            .arg(&payload)
            .arg(".")
            .status()
            .unwrap();
        assert!(status.success());
        let sums = base.join("SHA256SUMS");
        std::fs::write(
            &sums,
            format!("{}  {asset_name}\n", sha256_file(&archive).unwrap()),
        )
        .unwrap();
        let update = AvailableUpdate {
            version: Version::parse("0.9.9").unwrap(),
            tag: "v0.9.9".to_string(),
            release_name: "fixture".to_string(),
            html_url: String::new(),
            notes: String::new(),
            asset: Asset {
                name: asset_name.to_string(),
                url: format!("file://{}", archive.display()),
                size: std::fs::metadata(&archive).unwrap().len(),
            },
            sums: Some(Asset {
                name: "SHA256SUMS".to_string(),
                url: format!("file://{}", sums.display()),
                size: 0,
            }),
            allow_local_urls: true,
        };
        let exe = install.join("markdown-editor");
        let outcome = download_and_install(&update, &exe).unwrap();
        assert_eq!(outcome, InstallOutcome::Restart { exe: exe.clone() });
        assert_eq!(std::fs::read(&exe).unwrap(), b"new markdown-editor");
        assert_eq!(
            std::fs::read(install.join("markdown-editor.old")).unwrap(),
            b"old gui"
        );
        assert_eq!(
            std::fs::read(install.join("mindvault-mcp")).unwrap(),
            b"new mindvault-mcp"
        );
        let _ = std::fs::remove_dir_all(&base);
        let _ = std::fs::remove_dir_all(staging_dir(&update.version));
    }

    #[test]
    fn release_body_becomes_available_update_notes() {
        let json = r###"{"tag_name":"v0.2.0","name":"v0.2.0",
            "html_url":"https://example.invalid/r",
            "body":"## What's new\n\n- **icon:** fixed",
            "assets":[{"name":"mindvault-v0.2.0-linux-x86_64.tar.gz",
            "browser_download_url":"https://example.invalid/a","size":1}]}"###;
        let release = parse_release(json).unwrap();
        assert!(release.notes.contains("**icon:** fixed"));
        let current = Version::parse("0.0.1").unwrap();
        match evaluate(&current, Some(&release), Some(Platform::LinuxX86_64), false).unwrap() {
            CheckOutcome::Available(update) => {
                assert_eq!(update.notes, release.notes);
            }
            other @ (CheckOutcome::UpToDate { .. }
            | CheckOutcome::NoReleases { .. }
            | CheckOutcome::DevBuild { .. }
            | CheckOutcome::NoAsset { .. }) => panic!("expected Available, got {other:?}"),
        }
        // A body-less release parses with empty notes.
        let bare = parse_release(r#"{"tag_name":"v0.2.0","assets":[]}"#).unwrap();
        assert_eq!(bare.notes, "");
    }

    #[test]
    fn notes_lines_render_safely() {
        let notes = "<!-- mindvault-changelog -->\n## What's new in v0.0.2\n\n\
            ### \u{1f41b} Bug fixes\n\n\
            - **icon:** dock icon (`369fea6`)\n\
            - see [compare](https://example.invalid/x) <script>alert(1)</script>\n\n\
            > [!WARNING]\n> Partial release\n\n\
            **Full changelog:** https://example.invalid/compare\n\
            <!-- /mindvault-changelog -->";
        assert_eq!(
            notes_lines(notes),
            vec![
                NotesLine::Heading("What's new in v0.0.2".to_string()),
                NotesLine::Heading("\u{1f41b} Bug fixes".to_string()),
                NotesLine::Bullet("icon: dock icon (369fea6)".to_string()),
                NotesLine::Bullet("see compare alert(1)".to_string()),
                NotesLine::Text("[!WARNING]".to_string()),
                NotesLine::Text("Partial release".to_string()),
                NotesLine::Text("Full changelog: https://example.invalid/compare".to_string()),
            ]
        );
        assert!(notes_lines("").is_empty());
    }

    #[test]
    fn ready_to_restart_is_never_replaced_by_a_recheck() {
        // After install the app asks before restarting; a periodic
        // re-check must not clobber that state (or auto-restart).
        let current = Version::parse("0.1.0").unwrap();
        let next = release(
            "v0.2.0",
            &["mindvault-v0.2.0-linux-x86_64.tar.gz", "SHA256SUMS"],
        );
        let outcome = evaluate(&current, Some(&next), Some(Platform::LinuxX86_64), false).unwrap();
        let CheckOutcome::Available(update) = outcome.clone() else {
            panic!("expected Available");
        };
        let mut updater = Updater {
            state: UpdateState::ReadyToRestart {
                update,
                exe: std::path::PathBuf::from("/tmp/mindvault"),
                windows_helper: None,
            },
            prompt_hidden: true,
            ..Updater::default()
        };
        assert!(updater.apply_outcome(outcome, false).is_none());
        assert!(matches!(updater.state, UpdateState::ReadyToRestart { .. }));
        assert!(updater.prompt_hidden, "Later stays hidden until asked");
        assert!(!updater.busy());
    }

    #[test]
    fn dismissed_version_stays_dismissed_until_newer() {
        let current = Version::parse("0.1.0").unwrap();
        let next = release(
            "v0.2.0",
            &["mindvault-v0.2.0-linux-x86_64.tar.gz", "SHA256SUMS"],
        );
        let outcome = evaluate(&current, Some(&next), Some(Platform::LinuxX86_64), false).unwrap();
        let mut updater = Updater {
            dismissed: Some(Version::parse("0.2.0").unwrap()),
            ..Updater::default()
        };
        // Auto check: dismissed version does not re-banner.
        assert!(updater.apply_outcome(outcome.clone(), false).is_none());
        assert_eq!(updater.state, UpdateState::Idle);
        // Manual check: the user asked, so it shows again.
        assert!(updater.apply_outcome(outcome, true).is_none());
        assert!(matches!(updater.state, UpdateState::Available(_)));
    }
}
