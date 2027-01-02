//! Built-in OCR engine: ocrs (pure Rust, MIT/Apache-2.0) with its
//! detection + recognition models downloaded once — the tinyasr
//! pattern from voice-to-text. Nothing is bundled; the first use
//! downloads ~12 MiB into the per-user cache, SHA-256 pinned and
//! verified before install, deletable from Settings. Recognition
//! runs locally; images never leave the device. This removes the
//! old hard dependency on a system `tesseract` install (tesseract
//! is still used when present — it is faster and multilingual;
//! ocrs' stock model reads Latin script).
//!
//! Downloading itself is the app's job (it owns the network and
//! the confirm dialog); this module owns the manifest, install
//! verification, and running the engine.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// One downloadable model file: exact size + SHA-256 pinned, so
/// the app shows the size before asking and verifies after.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelManifest {
    pub name: &'static str,
    pub file_name: &'static str,
    pub url: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

/// ocrs text-detection model (ONNX), upstream S3 distribution.
pub const DETECTION: ModelManifest = ModelManifest {
    name: "Text detection",
    file_name: "text-detection.onnx",
    url: "https://ocrs-models.s3-accelerate.amazonaws.com/text-detection.onnx",
    size_bytes: 2_499_479,
    sha256: "a917b23dbd9524b465df7e922641b3ff2981623df4ded5a0234004ef2fee7cfe",
};

/// ocrs text-recognition model (ONNX), upstream S3 distribution.
pub const RECOGNITION: ModelManifest = ModelManifest {
    name: "Text recognition",
    file_name: "text-recognition.onnx",
    url: "https://ocrs-models.s3-accelerate.amazonaws.com/text-recognition.onnx",
    size_bytes: 9_713_177,
    sha256: "86c145c2edb96c8caed5b1ebb8f44d706408922211451c309c625157dd6061c5",
};

pub const MODELS: [ModelManifest; 2] = [DETECTION, RECOGNITION];

/// Per-user model cache, beside the voice models:
/// `~/.cache/mindvault/models/ocr` on Linux (etc.). One download
/// serves every vault.
pub fn cache_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(dir)
                .join("MindVault")
                .join("models")
                .join("ocr");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Caches/MindVault/models/ocr");
        }
    }
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(dir)
            .join("mindvault")
            .join("models")
            .join("ocr");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".cache/mindvault/models/ocr");
    }
    PathBuf::from(".mindvault-ocr-models")
}

pub fn installed_path(dir: &Path, manifest: &ModelManifest) -> PathBuf {
    dir.join(manifest.file_name)
}

pub fn is_installed(dir: &Path) -> bool {
    MODELS
        .iter()
        .all(|m| fs::metadata(installed_path(dir, m)).is_ok_and(|meta| meta.len() == m.size_bytes))
}

/// Bytes still to download (0 when ready).
pub fn download_size(dir: &Path) -> u64 {
    MODELS
        .iter()
        .filter(|m| {
            !fs::metadata(installed_path(dir, m)).is_ok_and(|meta| meta.len() == m.size_bytes)
        })
        .map(|m| m.size_bytes)
        .sum()
}

/// Verify a downloaded file against its manifest (size + SHA-256)
/// and move it into place. A mismatch deletes nothing already
/// installed and reports honestly.
pub fn install_download(
    dir: &Path,
    manifest: &ModelManifest,
    downloaded: &Path,
) -> Result<PathBuf, String> {
    let meta =
        fs::metadata(downloaded).map_err(|e| format!("{} download missing: {e}", manifest.name))?;
    if meta.len() != manifest.size_bytes {
        return Err(format!(
            "{} download is {} bytes, expected {} — not installed",
            manifest.name,
            meta.len(),
            manifest.size_bytes
        ));
    }
    let mut file =
        fs::File::open(downloaded).map_err(|e| format!("open {} download: {e}", manifest.name))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("read {} download: {e}", manifest.name))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = format!("{:x}", hasher.finalize());
    if digest != manifest.sha256 {
        return Err(format!(
            "{} download failed SHA-256 verification — not installed",
            manifest.name
        ));
    }
    fs::create_dir_all(dir).map_err(|e| format!("create model cache: {e}"))?;
    let target = installed_path(dir, manifest);
    // Rename when possible (same fs), else copy.
    if fs::rename(downloaded, &target).is_err() {
        fs::copy(downloaded, &target)
            .map_err(|e| format!("install {} model: {e}", manifest.name))?;
        let _ = fs::remove_file(downloaded);
    }
    Ok(target)
}

/// Delete the downloaded models (Settings "remove" action).
pub fn remove_models(dir: &Path) -> Result<(), String> {
    for manifest in MODELS {
        let path = installed_path(dir, &manifest);
        if path.exists() {
            fs::remove_file(&path).map_err(|e| format!("remove {} model: {e}", manifest.name))?;
        }
    }
    Ok(())
}

/// Which engine a scan should use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EngineChoice {
    /// System tesseract (preferred when present: faster,
    /// multilingual).
    Tesseract,
    /// Built-in ocrs with downloaded models.
    BuiltIn,
    /// Neither: OCR is inert until models download or tesseract
    /// is installed. The UI must say so.
    None,
}

pub fn choose_engine(tesseract_found: bool, models_installed: bool) -> EngineChoice {
    if tesseract_found {
        EngineChoice::Tesseract
    } else if models_installed {
        EngineChoice::BuiltIn
    } else {
        EngineChoice::None
    }
}

/// Human size for the download confirm (`12.2 MiB`).
pub fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MiB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

/// The built-in engine, models loaded once and reused across a
/// scan batch. `Send` so the app can run it on a background thread.
pub struct BuiltInEngine {
    inner: ocrs::OcrEngine,
}

impl BuiltInEngine {
    pub fn load(dir: &Path) -> Result<Self, String> {
        if !is_installed(dir) {
            return Err("OCR models are not downloaded yet (Settings → OCR search)".to_string());
        }
        let detection = rten::Model::load_file(installed_path(dir, &DETECTION))
            .map_err(|e| format!("load detection model: {e}"))?;
        let recognition = rten::Model::load_file(installed_path(dir, &RECOGNITION))
            .map_err(|e| format!("load recognition model: {e}"))?;
        let inner = ocrs::OcrEngine::new(ocrs::OcrEngineParams {
            detection_model: Some(detection),
            recognition_model: Some(recognition),
            ..Default::default()
        })
        .map_err(|e| format!("initialise OCR engine: {e}"))?;
        Ok(Self { inner })
    }

    /// OCR one image file (PNG/JPEG/WebP/BMP/GIF/TIFF via the
    /// `image` crate). Returns plain text, lines joined by `\n`.
    pub fn ocr_image(&self, path: &Path) -> Result<String, String> {
        let image = image::open(path)
            .map_err(|e| format!("decode {}: {e}", path.display()))?
            .into_rgb8();
        self.ocr_rgb(image.as_raw(), image.dimensions())
    }

    /// OCR raw RGB8 pixels.
    pub fn ocr_rgb(&self, rgb: &[u8], dimensions: (u32, u32)) -> Result<String, String> {
        let source = ocrs::ImageSource::from_bytes(rgb, dimensions)
            .map_err(|e| format!("OCR input: {e}"))?;
        let input = self
            .inner
            .prepare_input(source)
            .map_err(|e| format!("OCR prepare: {e}"))?;
        let text = self
            .inner
            .get_text(&input)
            .map_err(|e| format!("OCR run: {e}"))?;
        Ok(crate::parse_tesseract_text(&text))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mv-ocr-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn engine_choice_prefers_tesseract_then_builtin() {
        assert_eq!(choose_engine(true, true), EngineChoice::Tesseract);
        assert_eq!(choose_engine(true, false), EngineChoice::Tesseract);
        assert_eq!(choose_engine(false, true), EngineChoice::BuiltIn);
        assert_eq!(choose_engine(false, false), EngineChoice::None);
    }

    #[test]
    fn manifest_sizes_and_install_verification() {
        // Pinned sizes are the real upstream files.
        assert_eq!(DETECTION.size_bytes, 2_499_479);
        assert_eq!(RECOGNITION.size_bytes, 9_713_177);
        assert_eq!(
            human_size(DETECTION.size_bytes + RECOGNITION.size_bytes),
            "11.6 MiB"
        );

        let dir = temp_dir("install");
        assert!(!is_installed(&dir));
        assert_eq!(
            download_size(&dir),
            DETECTION.size_bytes + RECOGNITION.size_bytes
        );
        // Wrong-size download is refused.
        let fake = dir.join("fake.onnx");
        fs::write(&fake, b"not a model").unwrap();
        let err = install_download(&dir, &DETECTION, &fake).unwrap_err();
        assert!(err.contains("expected"), "{err}");
        // Right size, wrong bytes: SHA mismatch refused.
        let wrong = dir.join("wrong.onnx");
        fs::write(&wrong, vec![7u8; DETECTION.size_bytes as usize]).unwrap();
        let err = install_download(&dir, &DETECTION, &wrong).unwrap_err();
        assert!(err.contains("SHA-256"), "{err}");
        assert!(!is_installed(&dir));
        // Engine load without models errors honestly, never panics.
        assert!(BuiltInEngine::load(&dir).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    /// Real-model proof, opt-in: point MV_OCR_MODELS at a directory
    /// holding the two .onnx files and MV_OCR_IMAGE at a text image.
    #[test]
    #[ignore = "needs downloaded models; set MV_OCR_MODELS/MV_OCR_IMAGE"]
    fn builtin_engine_reads_real_image() {
        let dir = PathBuf::from(std::env::var("MV_OCR_MODELS").unwrap());
        let image = PathBuf::from(std::env::var("MV_OCR_IMAGE").unwrap());
        let engine = BuiltInEngine::load(&dir).unwrap();
        let text = engine.ocr_image(&image).unwrap();
        println!("OCR: {text}");
        assert!(text.to_lowercase().contains("mindvault"), "{text}");
    }
}
