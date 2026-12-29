//! Voice to text (optional): on-device speech recognition with
//! tinyasr (Apache-2.0, github.com/dkaraush/tinyasr). Nothing is
//! bundled: the first time a language is used, its model
//! (~32-36 MiB) plus the shared voice-activity model (~2 MiB)
//! download once into the per-user cache and stay there until the
//! user deletes them in Settings. Recognition runs locally; audio
//! never leaves the device.

use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    Bengali,
}

impl Language {
    pub fn code(self) -> &'static str {
        match self {
            Language::English => "en",
            Language::Bengali => "bn",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Language::English => "English",
            Language::Bengali => "বাংলা (Bengali)",
        }
    }
    pub fn manifest(self) -> &'static ModelManifest {
        match self {
            Language::English => &ENGLISH,
            Language::Bengali => &BENGALI,
        }
    }
}

/// A downloadable model file: exact size + SHA-256 pinned, so the
/// app shows the size before asking and verifies after download.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelManifest {
    pub name: &'static str,
    /// File as downloaded (gzip).
    pub download_name: &'static str,
    /// File as installed (gunzipped) in the cache.
    pub file_name: &'static str,
    pub url: &'static str,
    pub size_bytes: u64,
    pub sha256: &'static str,
}

pub const ENGLISH: ModelManifest = ModelManifest {
    name: "English",
    download_name: "en-es-it-pt.tzf.gz",
    file_name: "en.tzf",
    url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/72d3693c9cebc8e41cdcf687e4d3c7f7dab0c92e/models/en-es-it-pt.tzf.gz",
    size_bytes: 32_201_841,
    sha256: "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20",
};

pub const BENGALI: ModelManifest = ModelManifest {
    name: "বাংলা (Bengali)",
    download_name: "bn.tzf.gz",
    file_name: "bn.tzf",
    url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/72d3693c9cebc8e41cdcf687e4d3c7f7dab0c92e/models/bn.tzf.gz",
    size_bytes: 35_834_382,
    sha256: "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791",
};

/// Shared voice-activity model every language needs.
pub const VAD: ModelManifest = ModelManifest {
    name: "Voice detection",
    download_name: "silero_vad.onnx.gz",
    file_name: "silero_vad.onnx",
    url: "https://huggingface.co/TelegramMessenger/TinyASR/resolve/72d3693c9cebc8e41cdcf687e4d3c7f7dab0c92e/models/silero_vad.onnx.gz",
    size_bytes: 1_936_861,
    sha256: "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13",
};

/// Per-user model cache: `~/.cache/mindvault/models` on Linux,
/// `~/Library/Caches/MindVault/models` on macOS,
/// `%LOCALAPPDATA%\MindVault\models` on Windows. One download
/// serves every vault.
pub fn cache_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(dir).join("MindVault").join("models");
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home).join("Library/Caches/MindVault/models");
        }
    }
    if let Some(dir) = std::env::var_os("XDG_CACHE_HOME") {
        return PathBuf::from(dir).join("mindvault").join("models");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home).join(".cache/mindvault/models");
    }
    PathBuf::from(".mindvault-models")
}

pub fn installed_path(dir: &Path, manifest: &ModelManifest) -> PathBuf {
    dir.join(manifest.file_name)
}

pub fn is_installed(dir: &Path, language: Language) -> bool {
    installed_path(dir, language.manifest()).is_file() && installed_path(dir, &VAD).is_file()
}

/// Bytes still to download for `language` (0 when ready).
pub fn download_size(dir: &Path, language: Language) -> u64 {
    let mut total = 0;
    if !installed_path(dir, language.manifest()).is_file() {
        total += language.manifest().size_bytes;
    }
    if !installed_path(dir, &VAD).is_file() {
        total += VAD.size_bytes;
    }
    total
}

/// Verify a downloaded gzip against its manifest, then gunzip it
/// into place atomically (`.part` + rename).
pub fn install_download(
    dir: &Path,
    manifest: &ModelManifest,
    gz_path: &Path,
) -> Result<PathBuf, String> {
    verify_manifest_file(manifest, gz_path)
        .map_err(|error| format!("downloaded model failed verification: {error}"))?;
    fs::create_dir_all(dir).map_err(|error| format!("create {}: {error}", dir.display()))?;
    let dest = installed_path(dir, manifest);
    let tmp = dir.join(format!("{}.part", manifest.file_name));
    let gz = fs::File::open(gz_path).map_err(|error| format!("open download: {error}"))?;
    let mut decoder = flate2::read::GzDecoder::new(gz);
    let mut out = fs::File::create(&tmp).map_err(|error| format!("create model: {error}"))?;
    io::copy(&mut decoder, &mut out).map_err(|error| format!("unpack model: {error}"))?;
    drop(out);
    fs::rename(&tmp, &dest).map_err(|error| format!("install model: {error}"))?;
    let _ = fs::remove_file(gz_path);
    Ok(dest)
}

/// Delete a language model (Settings). The shared voice-detection
/// model goes too when no language remains.
pub fn delete_language(dir: &Path, language: Language) -> io::Result<()> {
    let path = installed_path(dir, language.manifest());
    if path.exists() {
        fs::remove_file(path)?;
    }
    let any = [Language::English, Language::Bengali]
        .iter()
        .any(|lang| installed_path(dir, lang.manifest()).is_file());
    if !any {
        let vad = installed_path(dir, &VAD);
        if vad.exists() {
            fs::remove_file(vad)?;
        }
    }
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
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

/// System recorders the app can drive for the microphone.
pub const RECORDERS: &[&str] = &["arecord", "parecord", "ffmpeg"];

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

pub fn path_dirs() -> Vec<PathBuf> {
    std::env::var_os("PATH")
        .map(|path| std::env::split_paths(&path).collect())
        .unwrap_or_default()
}

pub fn detect_recorder() -> Option<PathBuf> {
    for name in RECORDERS {
        for dir in path_dirs() {
            let candidate = dir.join(name);
            if is_executable(&candidate) {
                return Some(candidate);
            }
            #[cfg(windows)]
            {
                let exe = dir.join(format!("{name}.exe"));
                if is_executable(&exe) {
                    return Some(exe);
                }
            }
        }
    }
    None
}

/// Decode a WAV file (PCM 8/16/24/32 or float, any channel count)
/// to mono f32 in [-1, 1] plus its sample rate.
pub fn decode_wav(bytes: &[u8]) -> Result<(Vec<f32>, u32), String> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("not a WAV file".to_string());
    }
    let u16le = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
    let u32le =
        |at: usize| u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let (mut format, mut channels, mut rate, mut bits) = (0u16, 0u16, 0u32, 0u16);
    let mut data: Option<&[u8]> = None;
    let mut at = 12usize;
    while at + 8 <= bytes.len() {
        let size = u32le(at + 4) as usize;
        let body = &bytes[at + 8..(at + 8 + size).min(bytes.len())];
        match &bytes[at..at + 4] {
            b"fmt " if body.len() >= 16 => {
                format = u16::from_le_bytes([body[0], body[1]]);
                channels = u16::from_le_bytes([body[2], body[3]]);
                rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
                bits = u16::from_le_bytes([body[14], body[15]]);
                // WAVE_FORMAT_EXTENSIBLE: real format in SubFormat GUID.
                if format == 0xfffe && body.len() >= 26 {
                    format = u16::from_le_bytes([body[24], body[25]]);
                }
            }
            b"data" => data = Some(body),
            _ => {}
        }
        at += 8 + size + (size & 1);
    }
    let data = data.ok_or("WAV has no audio data")?;
    if channels == 0 || rate == 0 {
        return Err("WAV header is incomplete".to_string());
    }
    let bytes_per = (bits as usize).div_ceil(8);
    if bytes_per == 0 {
        return Err("WAV header is incomplete".to_string());
    }
    let frame = bytes_per * channels as usize;
    let frames = data.len() / frame;
    let mut mono = Vec::with_capacity(frames);
    for index in 0..frames {
        let mut sum = 0.0f32;
        for channel in 0..channels as usize {
            let at = index * frame + channel * bytes_per;
            let sample = &data[at..at + bytes_per];
            sum += match (format, bits) {
                (1, 8) => (sample[0] as f32 - 128.0) / 128.0,
                (1, 16) => i16::from_le_bytes([sample[0], sample[1]]) as f32 / 32768.0,
                (1, 24) => {
                    let value = i32::from_le_bytes([0, sample[0], sample[1], sample[2]]) >> 8;
                    value as f32 / 8_388_608.0
                }
                (1, 32) => {
                    i32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]) as f32
                        / 2_147_483_648.0
                }
                (3, 32) => f32::from_le_bytes([sample[0], sample[1], sample[2], sample[3]]),
                (3, 64) => f64::from_le_bytes([
                    sample[0], sample[1], sample[2], sample[3], sample[4], sample[5], sample[6],
                    sample[7],
                ]) as f32,
                _ => {
                    return Err(format!(
                        "unsupported WAV encoding (format {format}, {bits}-bit)"
                    ));
                }
            };
        }
        mono.push((sum / channels as f32).clamp(-1.0, 1.0));
    }
    let _ = u16le;
    Ok((mono, rate))
}

/// Linear resample to 16 kHz (what the recognizer hears).
pub fn resample_16k(samples: &[f32], rate: u32) -> Vec<f32> {
    if rate == 16_000 || samples.is_empty() {
        return samples.to_vec();
    }
    let out_len = samples.len() * 16_000 / rate as usize;
    (0..out_len)
        .map(|index| {
            let pos = index as f64 * rate as f64 / 16_000.0;
            let base = pos.floor() as usize;
            let frac = (pos - base as f64) as f32;
            let a = samples[base.min(samples.len() - 1)];
            let b = samples[(base + 1).min(samples.len() - 1)];
            a + (b - a) * frac
        })
        .collect()
}

/// Transcribe 16 kHz mono samples with an installed language model.
pub fn transcribe_samples(
    dir: &Path,
    language: Language,
    samples_16k: &[f32],
) -> Result<String, String> {
    let model = installed_path(dir, language.manifest());
    let vad = installed_path(dir, &VAD);
    if !model.is_file() || !vad.is_file() {
        return Err(format!("{} is not downloaded yet", language.label()));
    }
    let mut models = tinyasr::Models::load_file(&model, &vad)
        .map_err(|error| format!("could not load the {} model: {error}", language.label()))?;
    let threads = std::thread::available_parallelism()
        .map(|count| count.get().min(4))
        .unwrap_or(1);
    models.set_threads(threads);
    let mut transcription =
        tinyasr::Transcription::new(&models, language.code(), tinyasr::DEFAULT_BEAM)
            .map_err(|error| format!("could not start recognition: {error}"))?;
    transcription.push(samples_16k);
    transcription.finish();
    let mut text = String::new();
    for words in transcription {
        for word in words {
            if !word.join && !text.is_empty() && !text.ends_with([' ', '\n']) {
                text.push(' ');
            }
            text.push_str(&word.text);
        }
    }
    Ok(text.trim().to_string())
}

/// Transcribe a WAV file on disk.
pub fn transcribe_wav_file(dir: &Path, language: Language, wav: &Path) -> Result<String, String> {
    let bytes = fs::read(wav).map_err(|error| format!("read {}: {error}", wav.display()))?;
    let (samples, rate) = decode_wav(&bytes)?;
    if samples.is_empty() {
        return Err("the recording is empty".to_string());
    }
    transcribe_samples(dir, language, &resample_16k(&samples, rate))
}

/// Markdown inserted for a transcript: heading, audio embed, text.
pub fn format_transcript(timestamp: &str, audio_rel: &str, transcript: &str) -> String {
    format!(
        "## Voice note {timestamp}\n\n![[{audio_rel}]]\n\n{}\n",
        transcript.trim()
    )
}

/// Human size for the download confirm (`32.2 MiB`).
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

    fn wav_pcm16(samples: &[i16], rate: u32, channels: u16) -> Vec<u8> {
        let data_len = (samples.len() * 2) as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data_len).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * channels as u32 * 2).to_le_bytes());
        out.extend_from_slice(&(channels * 2).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&data_len.to_le_bytes());
        for sample in samples {
            out.extend_from_slice(&sample.to_le_bytes());
        }
        out
    }

    #[test]
    fn wav_decode_stereo_and_resample() {
        let bytes = wav_pcm16(&[16384, -16384, 32767, 32767], 44_100, 2);
        let (mono, rate) = decode_wav(&bytes).unwrap();
        assert_eq!(rate, 44_100);
        assert_eq!(mono.len(), 2);
        assert!(mono[0].abs() < 0.001);
        assert!(mono[1] > 0.99);
        let resampled = resample_16k(&vec![0.5; 44_100], 44_100);
        assert_eq!(resampled.len(), 16_000);
        assert!(decode_wav(b"nope").is_err());
    }

    #[test]
    fn manifests_and_sizes() {
        assert!(ENGLISH.url.ends_with("en-es-it-pt.tzf.gz"));
        assert!(BENGALI.url.ends_with("bn.tzf.gz"));
        assert_eq!(human_size(ENGLISH.size_bytes), "30.7 MiB");
        let dir = std::env::temp_dir().join(format!("feat-voice-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        assert_eq!(
            download_size(&dir, Language::English),
            ENGLISH.size_bytes + VAD.size_bytes
        );
        assert!(!is_installed(&dir, Language::Bengali));
    }

    #[test]
    fn transcript_format() {
        assert_eq!(
            format_transcript("2026-12-29 19:00", "attachments/rec.wav", " hello "),
            "## Voice note 2026-12-29 19:00\n\n![[attachments/rec.wav]]\n\nhello\n"
        );
    }
}
