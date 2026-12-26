//! Voice-to-text (optional feature 7): detect a system whisper
//! engine (`whisper-cli` / `whisper.cpp` / `main` from whisper.cpp,
//! or OpenAI `whisper`) and ggml model files, offer an on-demand
//! model download (never bundled, size + SHA-256 shown, explicit
//! user confirm in the app), and format transcripts for insertion
//! with a link to the audio attachment.
//!
//! Recording honesty: `cpal` was evaluated and rejected — it is
//! not in the workspace lockfile and pulls ALSA/CoreAudio/WASAPI
//! native deps for what the app already does via system tools
//! (`arecord`/`parecord`/`ffmpeg`, see app `media.rs` recorder).
//! This crate detects those recorders; the app also accepts an
//! imported audio file. Transcription itself is the system
//! engine's job — no model or inference code ships in MindVault.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineKind {
    /// whisper.cpp CLI: `whisper-cli -m model -f audio.wav -otxt`.
    WhisperCpp,
    /// OpenAI whisper python CLI: `whisper audio --model tiny.en`.
    OpenAiWhisper,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Engine {
    pub kind: EngineKind,
    pub path: PathBuf,
}

impl Engine {
    pub fn label(&self) -> &'static str {
        match self.kind {
            EngineKind::WhisperCpp => "whisper.cpp",
            EngineKind::OpenAiWhisper => "OpenAI whisper",
        }
    }

    /// Argv to transcribe `audio` with `model` (model ignored for
    /// OpenAI whisper, which manages its own downloads), writing
    /// plain text next to `out_prefix` (`<prefix>.txt`).
    pub fn transcribe_args(
        &self,
        model: Option<&Path>,
        audio: &Path,
        out_prefix: &Path,
    ) -> Vec<String> {
        match self.kind {
            EngineKind::WhisperCpp => {
                let mut args = Vec::new();
                if let Some(model) = model {
                    args.push("-m".to_string());
                    args.push(model.display().to_string());
                }
                args.push("-f".to_string());
                args.push(audio.display().to_string());
                args.push("-otxt".to_string());
                args.push("-of".to_string());
                args.push(out_prefix.display().to_string());
                args.push("-nt".to_string());
                args
            }
            EngineKind::OpenAiWhisper => {
                let dir = out_prefix
                    .parent()
                    .map(|parent| parent.display().to_string())
                    .unwrap_or_else(|| ".".to_string());
                vec![
                    audio.display().to_string(),
                    "--model".to_string(),
                    "tiny.en".to_string(),
                    "--output_format".to_string(),
                    "txt".to_string(),
                    "--output_dir".to_string(),
                    dir,
                ]
            }
        }
    }
}

const ENGINE_CANDIDATES: &[(&str, EngineKind)] = &[
    ("whisper-cli", EngineKind::WhisperCpp),
    ("whisper.cpp", EngineKind::WhisperCpp),
    ("whisper", EngineKind::OpenAiWhisper),
];

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path)
            .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

/// Find a whisper engine in `dirs` (PATH entries in production).
pub fn detect_engine_in(dirs: &[PathBuf]) -> Option<Engine> {
    for (name, kind) in ENGINE_CANDIDATES {
        for dir in dirs {
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(Engine {
                    kind: *kind,
                    path: candidate,
                });
            }
            #[cfg(windows)]
            {
                let exe = dir.join(format!("{name}.exe"));
                if is_executable(&exe) {
                    return Some(Engine {
                        kind: *kind,
                        path: exe,
                    });
                }
            }
        }
    }
    None
}

pub fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default()
}

pub fn detect_engine() -> Option<Engine> {
    detect_engine_in(&path_dirs())
}

/// Parse a version banner (`whisper.cpp` / `whisper --version`
/// output) into a short display string; `None` if unrecognisable.
pub fn parse_version_output(output: &str) -> Option<String> {
    for line in output.lines() {
        let line = line.trim();
        let lower = line.to_lowercase();
        if lower.contains("whisper") {
            // First version-looking token (digits and dots).
            for token in line.split_whitespace() {
                let token = token.trim_start_matches('v').trim_matches(',');
                if token.chars().next().is_some_and(|c| c.is_ascii_digit())
                    && token.contains('.')
                    && token.chars().all(|c| c.is_ascii_digit() || c == '.')
                {
                    return Some(token.to_string());
                }
            }
            return Some(line.chars().take(60).collect());
        }
    }
    None
}

/// ggml model files (`ggml-*.bin`) in `dirs`, sorted by name.
pub fn find_models_in(dirs: &[PathBuf]) -> Vec<PathBuf> {
    let mut models = Vec::new();
    for dir in dirs {
        if let Ok(entries) = fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.starts_with("ggml-") && name.ends_with(".bin") && path.is_file() {
                    models.push(path);
                }
            }
        }
    }
    models.sort();
    models.dedup();
    models
}

/// Where MindVault looks for / downloads models: `<vault>/.mindvault/models`
/// plus `~/.cache/whisper.cpp` (the whisper.cpp convention).
pub fn model_dirs(vault: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![vault.join(".mindvault").join("models")];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join(".cache").join("whisper.cpp"));
    }
    dirs
}

/// A downloadable model: exact size + SHA-256 pinned, so the app
/// can show the size before asking and verify after downloading.
/// Never bundled; download happens only on explicit user confirm.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelManifest {
    pub name: &'static str,
    pub file_name: &'static str,
    pub url: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

/// The one model MindVault offers to fetch: whisper tiny.en from
/// the official whisper.cpp Hugging Face repo, revision-pinned.
/// Size/SHA-256 verified against the pinned revision listing.
pub const TINY_EN: ModelManifest = ModelManifest {
    name: "Whisper tiny.en (English, fastest)",
    file_name: "ggml-tiny.en.bin",
    url: "https://huggingface.co/ggerganov/whisper.cpp/resolve/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny.en.bin",
    size_bytes: 77_704_715,
    sha256: "921e4cf8686fdd993dcd081a5da5b6c365bfde1162e72b08d75ac75289920b1f",
};

pub const KNOWN_MODELS: &[ModelManifest] = &[TINY_EN];

pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

pub fn sha256_file_hex(path: &Path) -> io::Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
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

/// Verify downloaded bytes against the manifest (size + SHA-256).
pub fn verify_manifest_bytes(manifest: &ModelManifest, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 != manifest.size_bytes {
        return Err(format!(
            "size mismatch: got {} bytes, expected {}",
            bytes.len(),
            manifest.size_bytes
        ));
    }
    let actual = sha256_hex(bytes);
    if actual != manifest.sha256 {
        return Err(format!(
            "SHA-256 mismatch: got {actual}, expected {}",
            manifest.sha256
        ));
    }
    Ok(())
}

pub fn verify_manifest_file(manifest: &ModelManifest, path: &Path) -> Result<(), String> {
    let size = fs::metadata(path)
        .map_err(|error| format!("cannot stat {}: {error}", path.display()))?
        .len();
    if size != manifest.size_bytes {
        return Err(format!(
            "size mismatch: got {size} bytes, expected {}",
            manifest.size_bytes
        ));
    }
    let actual = sha256_file_hex(path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    if actual != manifest.sha256 {
        return Err(format!(
            "SHA-256 mismatch: got {actual}, expected {}",
            manifest.sha256
        ));
    }
    Ok(())
}

/// System recorders the app can drive (no cpal; see module docs).
pub const RECORDERS: &[&str] = &["arecord", "parecord", "ffmpeg"];

pub fn detect_recorder_in(dirs: &[PathBuf]) -> Option<PathBuf> {
    for name in RECORDERS {
        for dir in dirs {
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

pub fn detect_recorder() -> Option<PathBuf> {
    detect_recorder_in(&path_dirs())
}

/// Markdown inserted for a transcript: a heading with the
/// timestamp, the audio attachment embed, then the text.
/// `audio_rel` is vault-relative (e.g. `attachments/rec.wav`).
pub fn format_transcript(timestamp: &str, audio_rel: &str, transcript: &str) -> String {
    let text = transcript.trim();
    format!("## Voice note {timestamp}\n\n![[{audio_rel}]]\n\n{text}\n")
}

/// Human size for the download-confirm UI (`74.1 MiB`).
pub fn human_size(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("feat-voice-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fake_tool(dir: &Path, name: &str) {
        let path = dir.join(name);
        fs::write(&path, "#!/bin/sh\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn detection_prefers_whisper_cpp_and_finds_models() {
        let dir = temp_dir("detect");
        assert!(detect_engine_in(std::slice::from_ref(&dir)).is_none());
        fake_tool(&dir, "whisper");
        fake_tool(&dir, "whisper-cli");
        fake_tool(&dir, "arecord");
        let engine = detect_engine_in(std::slice::from_ref(&dir)).unwrap();
        assert_eq!(engine.kind, EngineKind::WhisperCpp);
        assert!(detect_recorder_in(std::slice::from_ref(&dir)).is_some());
        fs::write(dir.join("ggml-tiny.en.bin"), b"model").unwrap();
        fs::write(dir.join("notes.txt"), b"x").unwrap();
        let models = find_models_in(std::slice::from_ref(&dir));
        assert_eq!(models.len(), 1);
        let args = engine.transcribe_args(Some(&models[0]), Path::new("a.wav"), Path::new("out/a"));
        assert!(args.contains(&"-otxt".to_string()));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn version_parse_and_transcript_format() {
        assert_eq!(
            parse_version_output("whisper.cpp version 1.7.4\nusage: ...").as_deref(),
            Some("1.7.4")
        );
        assert_eq!(parse_version_output("nothing here"), None);
        let md = format_transcript(
            "2026-12-26 21:00",
            "attachments/rec.wav",
            "  hello world \n",
        );
        assert_eq!(
            md,
            "## Voice note 2026-12-26 21:00\n\n![[attachments/rec.wav]]\n\nhello world\n"
        );
        assert_eq!(human_size(TINY_EN.size_bytes), "74.1 MiB");
    }

    #[test]
    fn manifest_verify_fixture() {
        // Fixture manifest over known bytes ("abc" SHA-256 is a
        // published test vector).
        let fixture = ModelManifest {
            name: "fixture",
            file_name: "ggml-fixture.bin",
            url: "https://example.invalid/ggml-fixture.bin",
            size_bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        assert!(verify_manifest_bytes(&fixture, b"abc").is_ok());
        assert!(verify_manifest_bytes(&fixture, b"abd").is_err());
        assert!(verify_manifest_bytes(&fixture, b"ab").is_err());
        let dir = temp_dir("manifest");
        let path = dir.join("ggml-fixture.bin");
        fs::write(&path, b"abc").unwrap();
        assert!(verify_manifest_file(&fixture, &path).is_ok());
        fs::write(&path, b"xyz").unwrap();
        assert!(verify_manifest_file(&fixture, &path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
