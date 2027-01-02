//! OCR search core.
//!
//! Two engines, chosen by [`engine::choose_engine`]: a system
//! `tesseract` when present (faster, multilingual), else the
//! built-in ocrs engine ([`engine`]) whose models download once
//! (~12 MiB, SHA-256 pinned, deletable) like voice-to-text's.
//! With neither, the feature is honestly inert until the user
//! downloads the models or installs tesseract; PDFs still
//! contribute their embedded text layer. OCR text is cached by
//! content hash in `<vault>/.mindvault/ocr-cache.json`, so each
//! distinct file is OCR'd once ever.
//!
//! Everything here is pure: detection takes the PATH string and an
//! existence probe, the cache serialises to/from a string, the
//! queue is a value, and tesseract output parsing is fixture-tested
//! with no binary present. The app owns processes and files.

pub mod engine;
pub use engine::{BuiltInEngine, EngineChoice, choose_engine};

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

/// Cache file inside `<vault>/.mindvault/`.
pub const CACHE_FILE: &str = "ocr-cache.json";
/// Honest Settings copy when no engine is ready yet.
pub const INSTALL_HINT: &str = "OCR models are not downloaded yet. Download the built-in \
     OCR models in Settings \u{2192} OCR search (one-time, about 12 MiB, runs \
     locally), or install tesseract; until then images are not OCR'd and \
     PDFs contribute only their embedded text layer.";

/// Content identity: FNV-1a 64 over the bytes plus the length, as
/// hex. A cache key, not a security hash — a collision would show
/// one file's OCR text for another, so length is folded in and the
/// cached entry also records its path for display.
pub fn content_hash(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}-{}", bytes.len())
}

/// Extensions tesseract reads directly.
pub fn is_ocr_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "tif" | "tiff" | "bmp" | "webp" | "gif" | "pnm" | "ppm"
            )
        })
}

pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
}

/// Find `tesseract` on a PATH string. `exists` probes a candidate
/// path (the app passes `Path::is_file`); pure for tests. Windows
/// gets the `.exe` candidate too.
pub fn find_tesseract(path_var: &str, exists: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["tesseract.exe", "tesseract"]
    } else {
        &["tesseract"]
    };
    for dir in std::env::split_paths(path_var) {
        for name in names {
            let candidate = dir.join(name);
            if exists(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

/// Where an entry's text came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// tesseract over an image.
    Ocr,
    /// A PDF's embedded text layer (existing app extractor).
    PdfText,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CachedText {
    /// Vault-relative path at scan time (display + open target;
    /// refreshed when the same hash is seen at a new path).
    pub path: String,
    pub text: String,
    pub source: Source,
}

/// Hash-keyed OCR cache, persisted as JSON by the app.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OcrCache {
    #[serde(default)]
    pub entries: BTreeMap<String, CachedText>,
}

impl OcrCache {
    /// Parse persisted JSON; any problem yields an empty cache
    /// (it rebuilds — a corrupt cache must never break a vault).
    pub fn from_json(raw: &str) -> Self {
        serde_json::from_str(raw).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn get(&self, hash: &str) -> Option<&CachedText> {
        self.entries.get(hash)
    }

    pub fn insert(&mut self, hash: String, entry: CachedText) {
        self.entries.insert(hash, entry);
    }

    /// Drop entries whose path is no longer in the vault.
    pub fn retain_paths(&mut self, live: &HashSet<String>) {
        self.entries.retain(|_, entry| live.contains(&entry.path));
    }

    /// Case-insensitive substring hits with a snippet around the
    /// first match, best (most matches) first, capped.
    pub fn search(&self, query: &str, cap: usize) -> Vec<Hit> {
        let needle = query.trim().to_lowercase();
        if needle.is_empty() {
            return Vec::new();
        }
        let mut hits: Vec<Hit> = self
            .entries
            .values()
            .filter_map(|entry| {
                let count = entry.text.to_lowercase().matches(&needle).count();
                (count > 0).then(|| Hit {
                    path: entry.path.clone(),
                    source: entry.source,
                    matches: count,
                    snippet: snippet(&entry.text, &needle, 140).unwrap_or_default(),
                })
            })
            .collect();
        hits.sort_by(|a, b| b.matches.cmp(&a.matches).then_with(|| a.path.cmp(&b.path)));
        hits.truncate(cap);
        hits
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub path: String,
    pub source: Source,
    pub matches: usize,
    pub snippet: String,
}

/// A whitespace-collapsed window of `text` around the first
/// case-insensitive match of `needle_lower`, ellipsised at cut
/// edges. Char-boundary safe.
pub fn snippet(text: &str, needle_lower: &str, width: usize) -> Option<String> {
    let lower = text.to_lowercase();
    let at = lower.find(needle_lower)?;
    // Byte offsets in `lower` may differ from `text` for exotic
    // case folds; clamp to char boundaries of the original.
    let mut start = at.saturating_sub(width / 3);
    while start > 0 && !text.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (at + needle_lower.len() + width * 2 / 3).min(text.len());
    while end < text.len() && !text.is_char_boundary(end) {
        end += 1;
    }
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.push_str(
        &text[start..end]
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" "),
    );
    if end < text.len() {
        out.push('…');
    }
    Some(out)
}

/// One file waiting for OCR.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub path: PathBuf,
    pub hash: String,
}

/// Deduplicating FIFO: the same content hash (or path) enqueues
/// once, however many scans notice it.
#[derive(Debug, Default)]
pub struct Queue {
    jobs: VecDeque<Job>,
    queued_hashes: HashSet<String>,
    queued_paths: HashSet<PathBuf>,
}

impl Queue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns true when the job was actually added.
    pub fn push(&mut self, job: Job) -> bool {
        if self.queued_hashes.contains(&job.hash) || self.queued_paths.contains(&job.path) {
            return false;
        }
        self.queued_hashes.insert(job.hash.clone());
        self.queued_paths.insert(job.path.clone());
        self.jobs.push_back(job);
        true
    }

    pub fn pop(&mut self) -> Option<Job> {
        let job = self.jobs.pop_front()?;
        self.queued_hashes.remove(&job.hash);
        self.queued_paths.remove(&job.path);
        Some(job)
    }

    pub fn len(&self) -> usize {
        self.jobs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.jobs.is_empty()
    }
}

/// Clean tesseract's plain-text stdout: trim, drop the form-feed
/// page terminator and collapse 3+ blank lines.
pub fn parse_tesseract_text(stdout: &str) -> String {
    let mut lines: Vec<&str> = Vec::new();
    let mut blanks = 0usize;
    let cleaned = stdout.replace('\u{c}', "\n");
    for line in cleaned.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            blanks += 1;
            if blanks <= 1 && !lines.is_empty() {
                lines.push("");
            }
        } else {
            blanks = 0;
            lines.push(line);
        }
    }
    while lines.last().is_some_and(|line| line.is_empty()) {
        lines.pop();
    }
    lines.join("\n")
}

/// Parse tesseract TSV output (`tesseract img stdout tsv`), keeping
/// words at or above `min_confidence` (0–100; -1 structural rows
/// drop). Words are rejoined per line. Fixture-tested; the app uses
/// plain text today, this is the confidence-filtered seam.
pub fn parse_tesseract_tsv(tsv: &str, min_confidence: f32) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut current_line: Option<(String, String, String)> = None;
    for row in tsv.lines().skip(1) {
        let cols: Vec<&str> = row.split('\t').collect();
        if cols.len() < 12 {
            continue;
        }
        let (block, par, line, conf, text) = (cols[2], cols[3], cols[4], cols[10], cols[11]);
        let Ok(conf) = conf.parse::<f32>() else {
            continue;
        };
        if conf < min_confidence || text.trim().is_empty() {
            continue;
        }
        let key = (block.to_string(), par.to_string(), line.to_string());
        if current_line.as_ref() != Some(&key) {
            out.push(String::new());
            current_line = Some(key);
        }
        if let Some(last) = out.last_mut() {
            if !last.is_empty() {
                last.push(' ');
            }
            last.push_str(text.trim());
        }
    }
    out.retain(|line| !line.is_empty());
    out.join("\n")
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn hash_is_stable_and_length_sensitive() {
        assert_eq!(content_hash(b"hello"), content_hash(b"hello"));
        assert_ne!(content_hash(b"hello"), content_hash(b"hellp"));
        assert!(content_hash(b"hello").ends_with("-5"));
    }

    #[test]
    fn cache_round_trips_and_survives_garbage() {
        let mut cache = OcrCache::default();
        let hash = content_hash(b"img-bytes");
        cache.insert(
            hash.clone(),
            CachedText {
                path: "attachments/scan.png".into(),
                text: "Invoice total 42".into(),
                source: Source::Ocr,
            },
        );
        let back = OcrCache::from_json(&cache.to_json());
        assert_eq!(back, cache);
        assert_eq!(back.get(&hash).unwrap().text, "Invoice total 42");
        assert!(OcrCache::from_json("not json").entries.is_empty());
        let mut pruned = cache.clone();
        pruned.retain_paths(&HashSet::new());
        assert!(pruned.entries.is_empty());
    }

    #[test]
    fn queue_dedupes_by_hash_and_path() {
        let mut queue = Queue::new();
        assert!(queue.push(Job {
            path: "a.png".into(),
            hash: "h1".into()
        }));
        assert!(
            !queue.push(Job {
                path: "b.png".into(),
                hash: "h1".into()
            }),
            "same content"
        );
        assert!(
            !queue.push(Job {
                path: "a.png".into(),
                hash: "h2".into()
            }),
            "same path"
        );
        assert!(queue.push(Job {
            path: "b.png".into(),
            hash: "h2".into()
        }));
        assert_eq!(queue.len(), 2);
        assert_eq!(queue.pop().unwrap().hash, "h1");
        // After popping, the hash may queue again (file changed back).
        assert!(queue.push(Job {
            path: "a.png".into(),
            hash: "h1".into()
        }));
    }

    #[test]
    fn snippet_centres_on_match() {
        let text = "the quick brown fox jumps over the lazy dog near the river bank";
        let snip = snippet(text, "lazy", 30).unwrap();
        assert!(snip.contains("lazy dog"), "{snip}");
        assert!(snippet(text, "zebra", 30).is_none());
        let hits_text = "Total: 42\ntotal again";
        let mut cache = OcrCache::default();
        cache.insert(
            "h".into(),
            CachedText {
                path: "a.png".into(),
                text: hits_text.into(),
                source: Source::Ocr,
            },
        );
        let hits = cache.search("TOTAL", 10);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].matches, 2);
        assert!(hits[0].snippet.contains("Total"));
    }

    #[test]
    fn tesseract_output_parsing() {
        assert_eq!(
            parse_tesseract_text("  Hello world  \n\n\n\nSecond page\u{c}\n"),
            "  Hello world\n\nSecond page"
        );
        let tsv = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext\n\
                   5\t1\t1\t1\t1\t1\t0\t0\t10\t10\t96.5\tHello\n\
                   5\t1\t1\t1\t1\t2\t0\t0\t10\t10\t12.0\tgarbage\n\
                   5\t1\t1\t1\t1\t3\t0\t0\t10\t10\t88.0\tworld\n\
                   5\t1\t1\t1\t2\t1\t0\t0\t10\t10\t-1\t\n\
                   5\t1\t1\t1\t2\t2\t0\t0\t10\t10\t91.0\tAgain";
        assert_eq!(parse_tesseract_tsv(tsv, 50.0), "Hello world\nAgain");
    }

    #[test]
    fn detection_and_extensions() {
        // Platform PATH separator and exe suffix: the Unix-only
        // fixture failed on Windows and aborted the whole test job.
        let (path, exe) = if cfg!(windows) {
            (r"C:\nope;C:\opt\bin", r"C:\opt\bin\tesseract.exe")
        } else {
            ("/nope:/opt/bin", "/opt/bin/tesseract")
        };
        let found = find_tesseract(path, |p| p == Path::new(exe));
        assert_eq!(found, Some(PathBuf::from(exe)));
        assert!(find_tesseract("/nope", |_| false).is_none());
        assert!(is_ocr_image(Path::new("a.JPG")));
        assert!(!is_ocr_image(Path::new("a.md")));
        assert!(is_pdf(Path::new("a.PDF")));
    }
}
