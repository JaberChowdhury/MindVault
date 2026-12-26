//! Image + media viewing (Wave 10): the pure half.
//!
//! No audio/image codec crates are vendored (rodio/symphonia/kamadak-exif
//! are not in the offline registry), so this module hand-parses what it
//! honestly can — image dimensions from PNG/JPEG/GIF/WebP/BMP headers,
//! EXIF from the JPEG APP1/TIFF block, WAV/FLAC/MP3 metadata and WAV
//! waveform peaks — and delegates decoding/playback to the system tools
//! when they exist: `ffprobe` for container metadata, `ffmpeg` for
//! waveforms, `ffplay` for actual playback (audio in-process-hidden,
//! video in ffplay's own window, said out loud in the UI), and
//! `arecord`/`ffmpeg` (PulseAudio/ALSA) for the audio recorder. When a
//! tool is missing the callers show a notice instead of pretending.
//!
//! Everything here is bounds-checked; hostile/truncated files yield
//! `None`/empty fields, never a panic.

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use crate::attachments::{self, Kind};

// ---------------------------------------------------------------- zoom --

/// How the image viewer scales the picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZoomMode {
    /// Whole picture inside the pane (never upscaled past 100% unless
    /// the pane is bigger — Obsidian fits, so do we).
    Fit,
    /// One image pixel per screen pixel.
    Actual,
    /// An explicit scale from the wheel/buttons.
    Custom,
}

pub const MIN_SCALE: f32 = 0.02;
pub const MAX_SCALE: f32 = 32.0;

/// Viewer state for one image: mode, explicit scale, and pan offset in
/// screen pixels from the centred position.
#[derive(Clone, Debug)]
pub struct ImageView {
    pub mode: ZoomMode,
    pub scale: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    /// Last pointer position while drag-panning.
    pub drag_last: Option<(f32, f32)>,
}

impl Default for ImageView {
    fn default() -> Self {
        Self {
            mode: ZoomMode::Fit,
            scale: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            drag_last: None,
        }
    }
}

/// Scale that fits `image` inside `viewport` (both w×h in px), with a
/// small breathing margin. Degenerate sizes fit at 1.0.
pub fn fit_scale(viewport: (f32, f32), image: (f32, f32)) -> f32 {
    if viewport.0 <= 0.0 || viewport.1 <= 0.0 || image.0 <= 0.0 || image.1 <= 0.0 {
        return 1.0;
    }
    ((viewport.0 - 32.0).max(1.0) / image.0)
        .min((viewport.1 - 32.0).max(1.0) / image.1)
        .clamp(MIN_SCALE, MAX_SCALE)
}

impl ImageView {
    /// The scale actually painted for this viewport/image pair.
    pub fn effective_scale(&self, viewport: (f32, f32), image: (f32, f32)) -> f32 {
        match self.mode {
            ZoomMode::Fit => fit_scale(viewport, image),
            ZoomMode::Actual => 1.0,
            ZoomMode::Custom => self.scale.clamp(MIN_SCALE, MAX_SCALE),
        }
    }

    pub fn set_fit(&mut self) {
        self.mode = ZoomMode::Fit;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    pub fn set_actual(&mut self) {
        self.mode = ZoomMode::Actual;
        self.scale = 1.0;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    /// Zoom by `factor` from whatever is currently painted, so the
    /// first wheel notch out of Fit/Actual starts from the real scale.
    pub fn zoom_by(&mut self, factor: f32, viewport: (f32, f32), image: (f32, f32)) {
        let current = self.effective_scale(viewport, image);
        self.mode = ZoomMode::Custom;
        self.scale = (current * factor).clamp(MIN_SCALE, MAX_SCALE);
        self.clamp_pan(viewport, image);
    }

    /// Wheel zoom: `delta_y` is the pixel delta (negative = wheel up =
    /// zoom in, the gpui convention the editor scroll uses).
    pub fn zoom_wheel(&mut self, delta_y: f32, viewport: (f32, f32), image: (f32, f32)) {
        if delta_y == 0.0 {
            return;
        }
        let factor = (-delta_y * 0.0015).exp().clamp(0.5, 2.0);
        self.zoom_by(factor, viewport, image);
    }

    pub fn pan_by(&mut self, dx: f32, dy: f32, viewport: (f32, f32), image: (f32, f32)) {
        self.pan_x += dx;
        self.pan_y += dy;
        self.clamp_pan(viewport, image);
    }

    /// Keep at least a sliver of the picture reachable: pan may not
    /// push the image entirely out of the viewport. When the scaled
    /// image fits, pan is pinned to centre (0).
    pub fn clamp_pan(&mut self, viewport: (f32, f32), image: (f32, f32)) {
        let scale = self.effective_scale(viewport, image);
        let (w, h) = (image.0 * scale, image.1 * scale);
        let max_x = ((w - viewport.0) / 2.0).max(0.0) + 48.0;
        let max_y = ((h - viewport.1) / 2.0).max(0.0) + 48.0;
        // A fitted image has nowhere to pan to.
        if w <= viewport.0 {
            self.pan_x = 0.0;
        } else {
            self.pan_x = self.pan_x.clamp(-max_x, max_x);
        }
        if h <= viewport.1 {
            self.pan_y = 0.0;
        } else {
            self.pan_y = self.pan_y.clamp(-max_y, max_y);
        }
    }
}

// ------------------------------------------------------------- siblings --

/// Same-kind files beside `path`, sorted by name (the prev/next set).
pub fn siblings(path: &Path, kind: Kind) -> Vec<PathBuf> {
    let Some(dir) = path.parent() else {
        return vec![path.to_path_buf()];
    };
    let mut found: Vec<PathBuf> = match std::fs::read_dir(dir) {
        Ok(entries) => entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|candidate| candidate.is_file() && attachments::classify(candidate) == kind)
            .collect(),
        Err(_) => Vec::new(),
    };
    found.sort_by(|a, b| {
        a.file_name()
            .map(|n| n.to_string_lossy().to_lowercase())
            .cmp(&b.file_name().map(|n| n.to_string_lossy().to_lowercase()))
    });
    if found.is_empty() {
        found.push(path.to_path_buf());
    }
    found
}

/// `(index, total)` of `path` in its sibling set.
pub fn sibling_position(path: &Path, kind: Kind) -> (usize, usize, Vec<PathBuf>) {
    let all = siblings(path, kind);
    let index = all.iter().position(|p| p == path).unwrap_or(0);
    (index, all.len(), all)
}

/// The neighbour `step` away (wrapping), or `None` when alone.
pub fn neighbour(path: &Path, kind: Kind, step: isize) -> Option<PathBuf> {
    let (index, total, all) = sibling_position(path, kind);
    if total <= 1 {
        return None;
    }
    let next = (index as isize + step).rem_euclid(total as isize) as usize;
    all.get(next).cloned()
}

// ------------------------------------------------------------ formatting --

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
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

pub fn format_duration(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".to_string();
    }
    let total = secs.round() as u64;
    let (h, m, s) = (total / 3600, (total % 3600) / 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

// ---------------------------------------------------------- image probe --

#[derive(Clone, Debug, Default)]
pub struct ImageInfo {
    pub format: String,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub size_bytes: u64,
    /// EXIF rows (label, value), in display order.
    pub exif: Vec<(String, String)>,
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}
fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}
fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes([*b.get(at)?, *b.get(at + 1)?]))
}
fn le24(b: &[u8], at: usize) -> Option<u32> {
    Some(*b.get(at)? as u32 | (*b.get(at + 1)? as u32) << 8 | (*b.get(at + 2)? as u32) << 16)
}
fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}

/// Parse format/dimensions/EXIF from the head of an image file.
pub fn parse_image_head(head: &[u8], size_bytes: u64) -> ImageInfo {
    let mut info = ImageInfo {
        format: "Unknown".to_string(),
        size_bytes,
        ..ImageInfo::default()
    };
    if head.starts_with(b"\x89PNG\r\n\x1a\n") {
        info.format = "PNG".into();
        // IHDR is the first chunk: length(4) type(4) width(4) height(4).
        if head.get(12..16) == Some(b"IHDR".as_slice()) {
            info.width = be32(head, 16);
            info.height = be32(head, 20);
        }
    } else if head.starts_with(&[0xFF, 0xD8]) {
        info.format = "JPEG".into();
        parse_jpeg(head, &mut info);
    } else if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
        info.format = "GIF".into();
        info.width = le16(head, 6).map(u32::from);
        info.height = le16(head, 8).map(u32::from);
    } else if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"WEBP".as_slice()) {
        info.format = "WebP".into();
        match head.get(12..16) {
            Some(b"VP8X") => {
                info.width = le24(head, 24).map(|v| v + 1);
                info.height = le24(head, 27).map(|v| v + 1);
            }
            Some(b"VP8L") => {
                // 14-bit width-1 / height-1 packed after the 0x2f byte.
                if let (Some(b0), Some(b1), Some(b2), Some(b3)) =
                    (head.get(21), head.get(22), head.get(23), head.get(24))
                {
                    let bits = u32::from_le_bytes([*b0, *b1, *b2, *b3]);
                    info.width = Some((bits & 0x3FFF) + 1);
                    info.height = Some(((bits >> 14) & 0x3FFF) + 1);
                }
            }
            Some(b"VP8 ") => {
                info.width = le16(head, 26).map(|v| u32::from(v & 0x3FFF));
                info.height = le16(head, 28).map(|v| u32::from(v & 0x3FFF));
            }
            _ => {}
        }
    } else if head.starts_with(b"BM") {
        info.format = "BMP".into();
        info.width = le32(head, 18)
            .map(|v| v as i32)
            .filter(|v| *v > 0)
            .map(|v| v as u32);
        info.height = le32(head, 22)
            .map(|v| (v as i32).unsigned_abs())
            .filter(|v| *v > 0);
    } else if head.starts_with(b"II*\0") || head.starts_with(b"MM\0*") {
        info.format = "TIFF".into();
        info.exif = parse_tiff(head);
    } else {
        // SVG is text; sniff the root element in the first chunk.
        let text = String::from_utf8_lossy(&head[..head.len().min(1024)]);
        if text.contains("<svg") {
            info.format = "SVG".into();
            info.width = svg_attr(&text, "width");
            info.height = svg_attr(&text, "height");
        }
    }
    info
}

fn svg_attr(text: &str, name: &str) -> Option<u32> {
    let at = text.find(&format!("{name}=\""))? + name.len() + 2;
    let digits: String = text[at..]
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn parse_jpeg(head: &[u8], info: &mut ImageInfo) {
    let mut at = 2usize;
    while at + 4 <= head.len() {
        if head[at] != 0xFF {
            break;
        }
        let marker = head[at + 1];
        // Standalone markers carry no length.
        if marker == 0xD8 || marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            at += 2;
            continue;
        }
        let Some(len) = be16(head, at + 2).map(usize::from) else {
            break;
        };
        if len < 2 {
            break;
        }
        let segment = head.get(at + 4..(at + 2 + len).min(head.len()));
        match marker {
            // APP1: EXIF.
            0xE1 => {
                if let Some(segment) = segment
                    && segment.starts_with(b"Exif\0\0")
                {
                    info.exif = parse_tiff(&segment[6..]);
                }
            }
            // SOF0/1/2: precision(1) height(2) width(2).
            0xC0..=0xC2 => {
                if let Some(segment) = segment {
                    info.height = be16(segment, 1).map(u32::from);
                    info.width = be16(segment, 3).map(u32::from);
                }
            }
            0xDA => break, // start of scan: no more metadata
            _ => {}
        }
        at += 2 + len;
    }
}

/// Minimal TIFF/EXIF reader: IFD0 plus the Exif sub-IFD, the tags a
/// photo info panel actually shows. Unknown tags are skipped.
pub fn parse_tiff(tiff: &[u8]) -> Vec<(String, String)> {
    let little = match tiff.get(0..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return Vec::new(),
    };
    let read16 = |at: usize| -> Option<u16> {
        let bytes = [*tiff.get(at)?, *tiff.get(at + 1)?];
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let read32 = |at: usize| -> Option<u32> {
        let bytes = [
            *tiff.get(at)?,
            *tiff.get(at + 1)?,
            *tiff.get(at + 2)?,
            *tiff.get(at + 3)?,
        ];
        Some(if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        })
    };
    if read16(2) != Some(42) {
        return Vec::new();
    }
    let Some(ifd0) = read32(4).map(|v| v as usize) else {
        return Vec::new();
    };

    // One IFD: tag -> raw value bytes (resolved through the offset
    // when it does not fit inline), plus its type/count.
    let read_ifd = |start: usize| -> Vec<(u16, u16, u32, Vec<u8>)> {
        let mut entries = Vec::new();
        let Some(count) = read16(start).map(usize::from) else {
            return entries;
        };
        for i in 0..count.min(512) {
            let at = start + 2 + i * 12;
            let (Some(tag), Some(kind), Some(n)) = (read16(at), read16(at + 2), read32(at + 4))
            else {
                break;
            };
            let unit = match kind {
                1 | 2 | 6 | 7 => 1usize,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => continue,
            };
            let total = unit.saturating_mul(n as usize);
            if total > 1_000_000 {
                continue;
            }
            let raw = if total <= 4 {
                tiff.get(at + 8..at + 8 + total).map(<[u8]>::to_vec)
            } else {
                read32(at + 8).and_then(|off| {
                    tiff.get(off as usize..off as usize + total)
                        .map(<[u8]>::to_vec)
                })
            };
            if let Some(raw) = raw {
                entries.push((tag, kind, n, raw));
            }
        }
        entries
    };

    let ascii = |raw: &[u8]| -> String {
        String::from_utf8_lossy(raw)
            .trim_end_matches('\0')
            .trim()
            .to_string()
    };
    let shorts = |raw: &[u8]| -> Vec<u16> {
        raw.chunks_exact(2)
            .filter_map(|c| {
                let bytes = [*c.first()?, *c.get(1)?];
                Some(if little {
                    u16::from_le_bytes(bytes)
                } else {
                    u16::from_be_bytes(bytes)
                })
            })
            .collect()
    };
    let longs = |raw: &[u8]| -> Vec<u32> {
        raw.chunks_exact(4)
            .filter_map(|c| {
                let bytes = [*c.first()?, *c.get(1)?, *c.get(2)?, *c.get(3)?];
                Some(if little {
                    u32::from_le_bytes(bytes)
                } else {
                    u32::from_be_bytes(bytes)
                })
            })
            .collect()
    };
    let rationals = |raw: &[u8]| -> Vec<f64> {
        raw.chunks_exact(8)
            .filter_map(|c| {
                let num = longs(&c[0..4]).first().copied()?;
                let den = longs(&c[4..8]).first().copied()?;
                (den != 0).then(|| f64::from(num) / f64::from(den))
            })
            .collect()
    };

    let mut rows: Vec<(String, String)> = Vec::new();
    let mut push = |label: &str, value: String| {
        if !value.is_empty() && !rows.iter().any(|(l, _)| l == label) {
            rows.push((label.to_string(), value));
        }
    };
    let mut exif_ifd: Option<usize> = None;
    for (tag, _kind, _n, raw) in read_ifd(ifd0) {
        match tag {
            0x010F => push("Camera make", ascii(&raw)),
            0x0110 => push("Camera model", ascii(&raw)),
            0x0131 => push("Software", ascii(&raw)),
            0x0132 => push("Date/time", ascii(&raw)),
            0x0112 => {
                if let Some(v) = shorts(&raw).first() {
                    push("Orientation", v.to_string());
                }
            }
            0x8769 => exif_ifd = longs(&raw).first().map(|v| *v as usize),
            _ => {}
        }
    }
    if let Some(start) = exif_ifd {
        for (tag, _kind, _n, raw) in read_ifd(start) {
            match tag {
                0x9003 => push("Taken", ascii(&raw)),
                0x829A => {
                    if let Some(v) = rationals(&raw).first() {
                        let text = if *v > 0.0 && *v < 1.0 {
                            format!("1/{:.0} s", 1.0 / v)
                        } else {
                            format!("{v:.1} s")
                        };
                        push("Exposure", text);
                    }
                }
                0x829D => {
                    if let Some(v) = rationals(&raw).first() {
                        push("Aperture", format!("f/{v:.1}"));
                    }
                }
                0x8827 => {
                    if let Some(v) = shorts(&raw).first() {
                        push("ISO", v.to_string());
                    }
                }
                0x920A => {
                    if let Some(v) = rationals(&raw).first() {
                        push("Focal length", format!("{v:.0} mm"));
                    }
                }
                0xA002 => {
                    let v = longs(&raw)
                        .first()
                        .copied()
                        .or_else(|| shorts(&raw).first().map(|s| u32::from(*s)));
                    if let Some(v) = v {
                        push("Pixel width", v.to_string());
                    }
                }
                0xA003 => {
                    if let Some(v) = longs(&raw).first() {
                        push("Pixel height", v.to_string());
                    }
                }
                0xA405 => {
                    if let Some(v) = shorts(&raw).first() {
                        push("Focal length (35mm)", format!("{v} mm"));
                    }
                }
                _ => {}
            }
        }
    }
    rows
}

/// Read the head of `path` (EXIF lives near the front) and probe it.
pub fn probe_image(path: &Path) -> ImageInfo {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut head = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        crate::diagnostics::warn_on_err(
            &format!("reading image header {}", path.display()),
            file.take(1024 * 1024).read_to_end(&mut head).map(|_| ()),
        );
    }
    parse_image_head(&head, size)
}

// ---------------------------------------------------------- media probe --

#[derive(Clone, Debug, Default)]
pub struct MediaInfo {
    pub duration_secs: Option<f64>,
    pub codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub bitrate_kbps: Option<u32>,
    pub title: Option<String>,
    pub artist: Option<String>,
    /// Where the numbers came from ("WAV header", "ffprobe", …).
    pub source: String,
}

/// WAV (RIFF) header: duration/sample-rate/channels, no decoding.
pub fn parse_wav(head: &[u8], size_bytes: u64) -> Option<MediaInfo> {
    if !head.starts_with(b"RIFF") || head.get(8..12) != Some(b"WAVE".as_slice()) {
        return None;
    }
    let mut info = MediaInfo {
        codec: Some("PCM (WAV)".into()),
        source: "WAV header".into(),
        ..MediaInfo::default()
    };
    let mut byte_rate = 0u32;
    let mut data_bytes: Option<u64> = None;
    let mut at = 12usize;
    while at + 8 <= head.len() {
        let id = head.get(at..at + 4)?;
        let len = le32(head, at + 4)? as usize;
        let body = at + 8;
        match id {
            b"fmt " => {
                info.channels = le16(head, body + 2).map(u32::from);
                info.sample_rate = le32(head, body + 4);
                byte_rate = le32(head, body + 8).unwrap_or(0);
                if let Some(bits) = le16(head, body + 14) {
                    info.codec = Some(format!("PCM {bits}-bit (WAV)"));
                }
            }
            b"data" => {
                // The chunk may run past the head we read; its length
                // field is the truth (0xFFFFFFFF = streamed, use file).
                data_bytes = Some(if len as u64 == 0xFFFF_FFFF {
                    size_bytes.saturating_sub(body as u64)
                } else {
                    len as u64
                });
                break;
            }
            _ => {}
        }
        at = body + len + (len % 2);
    }
    if byte_rate > 0 {
        info.bitrate_kbps = Some(byte_rate * 8 / 1000);
        if let Some(bytes) = data_bytes {
            info.duration_secs = Some(bytes as f64 / f64::from(byte_rate));
        }
    }
    Some(info)
}

/// FLAC STREAMINFO: sample rate, channels, total samples → duration.
pub fn parse_flac(head: &[u8]) -> Option<MediaInfo> {
    if !head.starts_with(b"fLaC") {
        return None;
    }
    // First metadata block: type(1) length(3), then STREAMINFO(34).
    let info_at = 8usize;
    let packed = head.get(info_at + 10..info_at + 18)?;
    let sample_rate =
        (u32::from(packed[0]) << 12) | (u32::from(packed[1]) << 4) | (u32::from(packed[2]) >> 4);
    let channels = ((packed[2] >> 1) & 0x7) + 1;
    let total_samples = (u64::from(packed[3] & 0x0F) << 32)
        | (u64::from(packed[4]) << 24)
        | (u64::from(packed[5]) << 16)
        | (u64::from(packed[6]) << 8)
        | u64::from(packed[7]);
    let mut info = MediaInfo {
        codec: Some("FLAC".into()),
        source: "FLAC header".into(),
        sample_rate: (sample_rate > 0).then_some(sample_rate),
        channels: Some(u32::from(channels)),
        ..MediaInfo::default()
    };
    if sample_rate > 0 && total_samples > 0 {
        info.duration_secs = Some(total_samples as f64 / f64::from(sample_rate));
    }
    Some(info)
}

/// MP3: ID3v2 title/artist when present; duration estimated from the
/// first frame's bitrate and the file size (labelled an estimate).
pub fn parse_mp3(head: &[u8], size_bytes: u64) -> Option<MediaInfo> {
    let mut info = MediaInfo {
        codec: Some("MP3".into()),
        source: "MP3 header (duration estimated)".into(),
        ..MediaInfo::default()
    };
    let mut at = 0usize;
    if head.starts_with(b"ID3") && head.len() >= 10 {
        let size = ((head[6] & 0x7F) as usize) << 21
            | ((head[7] & 0x7F) as usize) << 14
            | ((head[8] & 0x7F) as usize) << 7
            | (head[9] & 0x7F) as usize;
        let tag_end = (10 + size).min(head.len());
        let mut frame = 10usize;
        while frame + 10 <= tag_end {
            let id = &head[frame..frame + 4];
            if id[0] == 0 {
                break;
            }
            let len = if head[3] >= 4 {
                ((head[frame + 4] & 0x7F) as usize) << 21
                    | ((head[frame + 5] & 0x7F) as usize) << 14
                    | ((head[frame + 6] & 0x7F) as usize) << 7
                    | (head[frame + 7] & 0x7F) as usize
            } else {
                be32(head, frame + 4).unwrap_or(0) as usize
            };
            let body = head.get(frame + 10..(frame + 10 + len).min(tag_end));
            if let Some(body) = body
                && (id == b"TIT2" || id == b"TPE1")
                && !body.is_empty()
            {
                let text = decode_id3_text(body);
                if id == b"TIT2" {
                    info.title = text;
                } else {
                    info.artist = text;
                }
            }
            if len == 0 {
                break;
            }
            frame += 10 + len;
        }
        at = 10 + size;
    }
    // First MPEG audio frame header.
    const BITRATES_V1_L3: [u32; 16] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
    ];
    const RATES: [u32; 4] = [44100, 48000, 32000, 0];
    let scan_end = head.len().min(at + 4096);
    while at + 4 <= scan_end {
        if head[at] == 0xFF && head[at + 1] & 0xE0 == 0xE0 {
            let version = (head[at + 1] >> 3) & 0x3;
            let layer = (head[at + 1] >> 1) & 0x3;
            if version == 3 && layer == 1 {
                let bitrate = BITRATES_V1_L3[((head[at + 2] >> 4) & 0xF) as usize];
                let rate = RATES[((head[at + 2] >> 2) & 0x3) as usize];
                if bitrate > 0 {
                    info.bitrate_kbps = Some(bitrate);
                    info.sample_rate = (rate > 0).then_some(rate);
                    info.channels = Some(if head[at + 3] >> 6 == 3 { 1 } else { 2 });
                    info.duration_secs =
                        Some(size_bytes as f64 * 8.0 / (f64::from(bitrate) * 1000.0));
                    return Some(info);
                }
            }
        }
        at += 1;
    }
    // ID3-only still counts as a probe result.
    (info.title.is_some() || info.artist.is_some()).then_some(info)
}

fn decode_id3_text(body: &[u8]) -> Option<String> {
    let (encoding, text) = body.split_first()?;
    let decoded = match encoding {
        0 | 3 => String::from_utf8_lossy(text).into_owned(),
        1 | 2 => {
            let units: Vec<u16> = text
                .chunks_exact(2)
                .filter_map(|c| {
                    let bytes = [*c.first()?, *c.get(1)?];
                    Some(if *encoding == 1 && text.starts_with(&[0xFF, 0xFE]) {
                        u16::from_le_bytes(bytes)
                    } else {
                        u16::from_be_bytes(bytes)
                    })
                })
                .collect();
            String::from_utf16_lossy(&units)
        }
        _ => return None,
    };
    let cleaned = decoded.trim_matches(['\0', '\u{feff}']).trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Parse `ffprobe -of default=noprint_wrappers=1` key=value output
/// (stream + format sections concatenated). Pure, so it is testable
/// without ffprobe installed.
pub fn parse_ffprobe(text: &str) -> MediaInfo {
    let mut info = MediaInfo {
        source: "ffprobe".into(),
        ..MediaInfo::default()
    };
    // ffprobe prints codec_name before codec_type, and each stream's
    // fields follow until the next codec_name starts a new stream.
    #[derive(Default)]
    struct Stream {
        name: Option<String>,
        kind: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        sample_rate: Option<u32>,
        channels: Option<u32>,
    }
    let mut streams: Vec<Stream> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "codec_name" => streams.push(Stream {
                name: Some(value.to_string()),
                ..Stream::default()
            }),
            "codec_type" => {
                if let Some(stream) = streams.last_mut() {
                    stream.kind = Some(value.to_string());
                }
            }
            "width" => {
                if let Some(stream) = streams.last_mut() {
                    stream.width = value.parse().ok();
                }
            }
            "height" => {
                if let Some(stream) = streams.last_mut() {
                    stream.height = value.parse().ok();
                }
            }
            "sample_rate" => {
                if let Some(stream) = streams.last_mut() {
                    stream.sample_rate = value.parse().ok();
                }
            }
            "channels" => {
                if let Some(stream) = streams.last_mut() {
                    stream.channels = value.parse().ok();
                }
            }
            "duration" => {
                if let Ok(secs) = value.parse::<f64>()
                    && secs > 0.0
                {
                    info.duration_secs = Some(secs);
                }
            }
            "bit_rate" => {
                if let Ok(bps) = value.parse::<u64>()
                    && bps > 0
                {
                    info.bitrate_kbps = Some((bps / 1000) as u32);
                }
            }
            "TAG:title" => info.title = Some(value.to_string()),
            "TAG:artist" => info.artist = Some(value.to_string()),
            _ => {}
        }
    }
    let mut audio_codec: Option<String> = None;
    let mut video_codec: Option<String> = None;
    for stream in streams {
        match stream.kind.as_deref() {
            Some("video") => {
                video_codec = stream.name;
                info.width = stream.width;
                info.height = stream.height;
            }
            Some("audio") => {
                audio_codec = stream.name;
                info.sample_rate = stream.sample_rate;
                info.channels = stream.channels;
            }
            _ => {}
        }
    }
    info.codec = match (video_codec, audio_codec) {
        (Some(v), Some(a)) => Some(format!("{v} + {a}")),
        (Some(v), None) => Some(v),
        (None, a) => a,
    };
    info
}

/// Is `name` an executable on PATH?
pub fn find_tool(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    // Windows: `ffmpeg` must also match `ffmpeg.exe` (see platform).
    let names = crate::platform::exe_candidates(crate::platform::current_os(), name);
    std::env::split_paths(&path).find_map(|dir| {
        names
            .iter()
            .map(|candidate_name| dir.join(candidate_name))
            .find(|candidate| candidate.is_file())
    })
}

fn ffprobe_info(path: &Path) -> Option<MediaInfo> {
    let tool = find_tool("ffprobe")?;
    let output = crate::platform::hidden_command(tool)
        .args([
            "-v",
            "error",
            "-show_entries",
            "stream=codec_type,codec_name,width,height,sample_rate,channels",
            "-show_entries",
            "format=duration,bit_rate",
            "-show_entries",
            "format_tags=title,artist",
            "-of",
            "default=noprint_wrappers=1",
        ])
        .arg(path)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let info = parse_ffprobe(&String::from_utf8_lossy(&output.stdout));
    (info.duration_secs.is_some() || info.codec.is_some()).then_some(info)
}

/// Best available metadata: native header parse first (instant, no
/// process), ffprobe to fill/confirm when it exists.
pub fn probe_media(path: &Path) -> MediaInfo {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut head = Vec::new();
    if let Ok(file) = std::fs::File::open(path) {
        crate::diagnostics::warn_on_err(
            &format!("reading media header {}", path.display()),
            file.take(512 * 1024).read_to_end(&mut head).map(|_| ()),
        );
    }
    let native = parse_wav(&head, size)
        .or_else(|| parse_flac(&head))
        .or_else(|| parse_mp3(&head, size));
    match (native, ffprobe_info(path)) {
        (Some(mut native), Some(probed)) => {
            // ffprobe's duration/codec are authoritative; native tags
            // (ID3) survive when ffprobe reports none.
            if probed.duration_secs.is_some() {
                native.duration_secs = probed.duration_secs;
            }
            if probed.codec.is_some() {
                native.codec = probed.codec;
            }
            native.width = native.width.or(probed.width);
            native.height = native.height.or(probed.height);
            native.sample_rate = native.sample_rate.or(probed.sample_rate);
            native.channels = native.channels.or(probed.channels);
            native.bitrate_kbps = probed.bitrate_kbps.or(native.bitrate_kbps);
            native.title = native.title.or(probed.title);
            native.artist = native.artist.or(probed.artist);
            native.source = format!("{} + ffprobe", native.source);
            native
        }
        (Some(native), None) => native,
        (None, Some(probed)) => probed,
        (None, None) => MediaInfo {
            source: "no metadata reader available".into(),
            ..MediaInfo::default()
        },
    }
}

// -------------------------------------------------------------- waveform --

/// Peak amplitude per bucket (0.0..=1.0) from mono s16le samples.
pub fn peaks_from_s16(samples: &[i16], buckets: usize) -> Vec<f32> {
    if samples.is_empty() || buckets == 0 {
        return Vec::new();
    }
    let per = samples.len().div_ceil(buckets).max(1);
    samples
        .chunks(per)
        .map(|chunk| {
            chunk
                .iter()
                .map(|s| (f32::from(*s) / 32768.0).abs())
                .fold(0.0f32, f32::max)
                .min(1.0)
        })
        .collect()
}

/// WAV waveform straight from the PCM data chunk (8/16/24/32-bit int
/// and float), mixed down by taking every channel's peak.
pub fn wav_waveform(head_and_data: &[u8], buckets: usize) -> Option<Vec<f32>> {
    if !head_and_data.starts_with(b"RIFF") {
        return None;
    }
    let (mut channels, mut bits, mut format) = (1usize, 16usize, 1u16);
    let mut at = 12usize;
    while at + 8 <= head_and_data.len() {
        let id = head_and_data.get(at..at + 4)?;
        let len = le32(head_and_data, at + 4)? as usize;
        let body = at + 8;
        match id {
            b"fmt " => {
                format = le16(head_and_data, body)?;
                channels = usize::from(le16(head_and_data, body + 2)?).max(1);
                bits = usize::from(le16(head_and_data, body + 14)?);
            }
            b"data" => {
                let data = head_and_data.get(body..(body + len).min(head_and_data.len()))?;
                let bytes_per = (bits / 8).max(1);
                let frame = bytes_per * channels;
                if frame == 0 {
                    return None;
                }
                let frames = data.len() / frame;
                if frames == 0 {
                    return None;
                }
                let per = frames.div_ceil(buckets.max(1)).max(1);
                let mut peaks = Vec::new();
                let mut start = 0usize;
                while start < frames {
                    let mut peak = 0.0f32;
                    for f in start..(start + per).min(frames) {
                        for c in 0..channels {
                            let off = f * frame + c * bytes_per;
                            let sample = match (format, bits) {
                                (1, 8) => data.get(off).map(|b| (f32::from(*b) - 128.0) / 128.0),
                                (1, 16) => le16(data, off).map(|v| f32::from(v as i16) / 32768.0),
                                (1, 24) => data.get(off..off + 3).map(|b| {
                                    let v = i32::from(b[0])
                                        | i32::from(b[1]) << 8
                                        | i32::from(b[2] as i8) << 16;
                                    v as f32 / 8_388_608.0
                                }),
                                (1, 32) => {
                                    le32(data, off).map(|v| (v as i32) as f32 / 2_147_483_648.0)
                                }
                                (3, 32) => {
                                    le32(data, off).map(|v| f32::from_bits(v).clamp(-1.0, 1.0))
                                }
                                _ => None,
                            };
                            if let Some(sample) = sample {
                                peak = peak.max(sample.abs());
                            }
                        }
                    }
                    peaks.push(peak.min(1.0));
                    start += per;
                }
                return Some(peaks);
            }
            _ => {}
        }
        at = body + len + (len % 2);
    }
    None
}

/// Waveform peaks for any audio file: WAV natively, everything else
/// via `ffmpeg` decoding to 8 kHz mono (capped read). `None` when
/// neither path works — the UI then says so.
pub fn waveform(path: &Path, buckets: usize) -> Option<Vec<f32>> {
    if let Ok(bytes) = std::fs::read(path)
        && bytes.len() <= 256 * 1024 * 1024
        && let Some(peaks) = wav_waveform(&bytes, buckets)
    {
        return Some(peaks);
    }
    let ffmpeg = find_tool("ffmpeg")?;
    let mut child = crate::platform::hidden_command(ffmpeg)
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-ac", "1", "-ar", "8000", "-f", "s16le", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut raw = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        // 16 MiB ≈ 17 minutes at 8 kHz s16; longer files show the
        // waveform of their head rather than eating memory.
        crate::diagnostics::warn_on_err(
            "reading waveform samples from ffmpeg",
            stdout
                .take(16 * 1024 * 1024)
                .read_to_end(&mut raw)
                .map(|_| ()),
        );
    }
    crate::diagnostics::warn_on_err("stopping waveform ffmpeg", child.kill());
    crate::diagnostics::warn_on_err("waiting for waveform ffmpeg", child.wait().map(|_| ()));
    let samples: Vec<i16> = raw
        .chunks_exact(2)
        .filter_map(|c| Some(i16::from_le_bytes([*c.first()?, *c.get(1)?])))
        .collect();
    let peaks = peaks_from_s16(&samples, buckets);
    (!peaks.is_empty()).then_some(peaks)
}

// ---------------------------------------------------------------- player --

/// Playback through the system `ffplay` (no codec crates are vendored;
/// see the module doc). Position is tracked from the spawn instant +
/// seek offset — ffplay reports nothing back, and the UI labels the
/// position as tracked, not measured.
#[derive(Default)]
pub struct Player {
    child: Option<Child>,
    pub path: Option<PathBuf>,
    pub is_video: bool,
    offset_secs: f64,
    started: Option<Instant>,
    paused_at: Option<f64>,
    pub volume: u8, // 0..=100
    pub speed: f32, // 0.5..=2.0
    pub last_error: Option<String>,
}

impl Player {
    pub fn new() -> Self {
        Self {
            child: None,
            path: None,
            is_video: false,
            offset_secs: 0.0,
            started: None,
            paused_at: None,
            volume: 80,
            speed: 1.0,
            last_error: None,
        }
    }

    pub fn backend_available() -> bool {
        find_tool("ffplay").is_some()
    }

    pub fn is_playing(&mut self) -> bool {
        if self.paused_at.is_some() {
            return false;
        }
        match self.child.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(Some(_)) => {
                    self.child = None;
                    self.started = None;
                    false
                }
                Ok(None) => true,
                Err(_) => false,
            },
            None => false,
        }
    }

    /// Non-mutating peek for render: a session exists and is not
    /// paused (a just-finished child is reaped by `is_playing`).
    pub fn child_is_running(&self) -> bool {
        self.child.is_some() && self.paused_at.is_none()
    }

    pub fn is_paused(&self) -> bool {
        // No child requirement: on Windows pause kills ffplay and
        // resume respawns it at the recorded offset (no SIGSTOP).
        self.paused_at.is_some()
    }

    pub fn has_session(&self) -> bool {
        self.child.is_some() || self.paused_at.is_some()
    }

    /// Tracked position in seconds.
    pub fn position(&self) -> f64 {
        if let Some(paused) = self.paused_at {
            return paused;
        }
        match self.started {
            Some(started) => {
                self.offset_secs + started.elapsed().as_secs_f64() * f64::from(self.speed)
            }
            None => self.offset_secs,
        }
    }

    fn spawn(&mut self, from_secs: f64) -> Result<(), String> {
        let Some(path) = self.path.clone() else {
            return Err("Nothing to play".into());
        };
        let Some(ffplay) = find_tool("ffplay") else {
            return Err(
                "ffplay not found — install ffmpeg for in-app playback, or open the file in the default app"
                    .into(),
            );
        };
        self.kill_child();
        let mut command = crate::platform::hidden_command(ffplay);
        command
            .args(["-autoexit", "-loglevel", "error", "-ss"])
            .arg(format!("{from_secs:.2}"))
            .arg("-volume")
            .arg(self.volume.to_string());
        if self.is_video {
            command.arg("-window_title").arg(format!(
                "MindVault — {}",
                path.file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default()
            ));
            if (self.speed - 1.0).abs() > f32::EPSILON {
                command
                    .arg("-vf")
                    .arg(format!("setpts=PTS/{:.2}", self.speed))
                    .arg("-af")
                    .arg(format!("atempo={:.2}", self.speed));
            }
        } else {
            command.arg("-nodisp");
            if (self.speed - 1.0).abs() > f32::EPSILON {
                command.arg("-af").arg(format!("atempo={:.2}", self.speed));
            }
        }
        let child = command
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("Could not start ffplay: {e}"))?;
        self.child = Some(child);
        self.offset_secs = from_secs;
        self.started = Some(Instant::now());
        self.paused_at = None;
        self.last_error = None;
        Ok(())
    }

    pub fn play(&mut self, path: PathBuf, is_video: bool) -> Result<(), String> {
        if self.path.as_ref() != Some(&path) {
            self.offset_secs = 0.0;
        }
        self.path = Some(path);
        self.is_video = is_video;
        let from = if self.paused_at.is_some() {
            self.position()
        } else if self.child.is_some() {
            self.position()
        } else {
            self.offset_secs
        };
        self.spawn(from)
    }

    /// Pause via SIGSTOP (ffplay has no control channel); resume via
    /// SIGCONT. Position freezes because we record it first. Windows
    /// has neither signal nor a `kill` program: pause kills ffplay
    /// and resume respawns it at the recorded offset instead.
    pub fn pause(&mut self) {
        if self.child.is_some() && self.paused_at.is_none() {
            self.paused_at = Some(self.position());
            if crate::platform::has_posix_signals(crate::platform::current_os()) {
                self.signal("-STOP");
            } else {
                self.kill_child();
            }
        }
    }

    pub fn resume(&mut self) {
        if self.paused_at.is_some() {
            let at = self.position();
            if self.child.is_some() {
                self.offset_secs = at;
                self.started = Some(Instant::now());
                self.paused_at = None;
                self.signal("-CONT");
            } else if let Err(error) = self.spawn(at) {
                self.last_error = Some(error);
            }
        }
    }

    pub fn toggle(&mut self, path: PathBuf, is_video: bool) -> Result<(), String> {
        if self.path.as_ref() == Some(&path) && self.is_paused() {
            self.resume();
            Ok(())
        } else if self.path.as_ref() == Some(&path) && self.is_playing() {
            self.pause();
            Ok(())
        } else {
            self.play(path, is_video)
        }
    }

    /// Seek = restart ffplay at the new offset (it has no seek IPC).
    pub fn seek(&mut self, to_secs: f64, duration: Option<f64>) -> Result<(), String> {
        let to = to_secs.max(0.0);
        let to = match duration {
            Some(d) if d > 0.0 => to.min((d - 0.25).max(0.0)),
            _ => to,
        };
        let was_paused = self.is_paused();
        self.spawn(to)?;
        if was_paused {
            self.pause();
        }
        Ok(())
    }

    pub fn set_volume(&mut self, volume: u8) -> Result<(), String> {
        self.volume = volume.min(100);
        if self.has_session() {
            let at = self.position();
            let was_paused = self.is_paused();
            self.spawn(at)?;
            if was_paused {
                self.pause();
            }
        }
        Ok(())
    }

    pub fn set_speed(&mut self, speed: f32) -> Result<(), String> {
        self.speed = speed.clamp(0.5, 2.0);
        if self.has_session() {
            let at = self.position();
            let was_paused = self.is_paused();
            self.spawn(at)?;
            if was_paused {
                self.pause();
            }
        }
        Ok(())
    }

    pub fn stop(&mut self) {
        self.kill_child();
        self.offset_secs = 0.0;
        self.started = None;
        self.paused_at = None;
    }

    fn signal(&mut self, sig: &str) {
        if let Some(child) = self.child.as_ref() {
            crate::diagnostics::warn_on_err(
                &format!("signalling media player ({sig})"),
                crate::platform::hidden_command("kill")
                    .arg(sig)
                    .arg(child.id().to_string())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|_| ()),
            );
        }
    }

    fn kill_child(&mut self) {
        if let Some(mut child) = self.child.take() {
            // A SIGSTOPped process still dies on SIGKILL.
            crate::diagnostics::warn_on_err("stopping media player", child.kill());
            crate::diagnostics::warn_on_err("waiting for media player", child.wait().map(|_| ()));
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.kill_child();
    }
}

// -------------------------------------------------------------- recorder --

/// Audio recorder (Obsidian core-plugin parity): records through
/// `arecord` when present, else `ffmpeg` against PulseAudio then
/// ALSA. The file lands in the vault's attachments folder as WAV;
/// stopping sends SIGINT so the WAV header is finalised.
pub struct Recorder {
    child: Child,
    pub path: PathBuf,
    pub tool: String,
    pub started: Instant,
}

impl Recorder {
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// Candidate capture commands, best first.
    fn candidates(path: &Path) -> Vec<(String, Vec<String>)> {
        let out = path.to_string_lossy().into_owned();
        let mut list = Vec::new();
        if find_tool("arecord").is_some() {
            list.push((
                "arecord".to_string(),
                vec![
                    "-f".into(),
                    "cd".into(),
                    "-t".into(),
                    "wav".into(),
                    out.clone(),
                ],
            ));
        }
        if find_tool("parecord").is_some() {
            list.push((
                "parecord".to_string(),
                vec!["--file-format=wav".into(), out.clone()],
            ));
        }
        if find_tool("ffmpeg").is_some() {
            // Pulse/ALSA are Linux-only; macOS/Windows capture via
            // AVFoundation/DirectShow (see platform::recorder_formats).
            for (label, format, input) in
                crate::platform::recorder_formats(crate::platform::current_os())
            {
                list.push((
                    label.to_string(),
                    vec![
                        "-v".into(),
                        "error".into(),
                        "-f".into(),
                        format.into(),
                        "-i".into(),
                        input.into(),
                        "-y".into(),
                        out.clone(),
                    ],
                ));
            }
        }
        list
    }

    pub fn available() -> bool {
        find_tool("arecord").is_some()
            || find_tool("parecord").is_some()
            || find_tool("ffmpeg").is_some()
    }

    /// Start recording into `dir` (created if needed). Each candidate
    /// gets a short grace period; one that exits immediately (no mic,
    /// no server) falls through to the next, and total failure is an
    /// honest error naming what was tried.
    pub fn start(dir: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
        let stem = format!(
            "Recording {}.wav",
            chrono::Local::now().format("%Y%m%d%H%M%S")
        );
        let path = attachments::unique_path(dir, &stem);
        let candidates = Self::candidates(&path);
        if candidates.is_empty() {
            return Err(
                "No recorder found — install ffmpeg (or alsa-utils/arecord on Linux) to record audio"
                    .into(),
            );
        }
        let mut failures: Vec<String> = Vec::new();
        for (label, args) in candidates {
            let program = label.split_whitespace().next().unwrap_or("ffmpeg");
            let spawned = crate::platform::hidden_command(program)
                .args(&args)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn();
            let mut child = match spawned {
                Ok(child) => child,
                Err(e) => {
                    failures.push(format!("{label}: {e}"));
                    continue;
                }
            };
            std::thread::sleep(Duration::from_millis(350));
            match child.try_wait() {
                Ok(Some(status)) => {
                    let mut err = String::new();
                    if let Some(mut stderr) = child.stderr.take() {
                        crate::diagnostics::warn_on_err(
                            "reading recorder stderr",
                            stderr.read_to_string(&mut err).map(|_| ()),
                        );
                    }
                    let tail = err.lines().last().unwrap_or("").trim().to_string();
                    failures.push(if tail.is_empty() {
                        format!("{label}: exited ({status})")
                    } else {
                        format!("{label}: {tail}")
                    });
                    crate::diagnostics::warn_on_err(
                        "removing failed recording file",
                        std::fs::remove_file(&path),
                    );
                }
                Ok(None) => {
                    return Ok(Self {
                        child,
                        path,
                        tool: label,
                        started: Instant::now(),
                    });
                }
                Err(e) => failures.push(format!("{label}: {e}")),
            }
        }
        Err(format!(
            "Recording could not start (is a microphone connected?) — {}",
            failures.join("; ")
        ))
    }

    /// Stop and finalise. Returns the recording path; an empty/absent
    /// file is an error, not a silent embed of nothing.
    pub fn stop(mut self) -> Result<PathBuf, String> {
        if crate::platform::has_posix_signals(crate::platform::current_os()) {
            crate::diagnostics::warn_on_err(
                "interrupting audio recorder",
                crate::platform::hidden_command("kill")
                    .arg("-INT")
                    .arg(self.child.id().to_string())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|_| ()),
            );
        } else if let Some(stdin) = self.child.stdin.as_mut() {
            // No SIGINT on Windows: ffmpeg's `q` finalises the WAV
            // header the same way; the deadline below falls back to
            // kill if the recorder ignores it.
            use std::io::Write as _;
            crate::diagnostics::warn_on_err("asking recorder to finalise", stdin.write_all(b"q\n"));
            crate::diagnostics::warn_on_err("flushing recorder stdin", stdin.flush());
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                _ => {
                    crate::diagnostics::warn_on_err(
                        "stopping unresponsive recorder",
                        self.child.kill(),
                    );
                    crate::diagnostics::warn_on_err(
                        "waiting for recorder",
                        self.child.wait().map(|_| ()),
                    );
                    break;
                }
            }
        }
        let size = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if size <= 44 {
            crate::diagnostics::warn_on_err(
                "removing empty recording",
                std::fs::remove_file(&self.path),
            );
            return Err("Recording produced no audio — check the microphone and try again".into());
        }
        Ok(self.path.clone())
    }

    /// Abandon: kill and remove the partial file.
    pub fn cancel(mut self) {
        crate::diagnostics::warn_on_err("cancelling recorder", self.child.kill());
        crate::diagnostics::warn_on_err(
            "waiting for cancelled recorder",
            self.child.wait().map(|_| ()),
        );
        crate::diagnostics::warn_on_err(
            "removing cancelled recording",
            std::fs::remove_file(&self.path),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.001
    }

    #[test]
    fn zoom_math() {
        // 4000x3000 into 1000x800: width-bound.
        assert!(approx(
            fit_scale((1000.0, 800.0), (4000.0, 3000.0)),
            968.0 / 4000.0
        ));
        // Small image fits upscaled to the pane.
        assert!(approx(fit_scale((1032.0, 1032.0), (100.0, 100.0)), 10.0));
        assert_eq!(fit_scale((0.0, 0.0), (100.0, 100.0)), 1.0);
        let mut view = ImageView::default();
        assert_eq!(view.mode, ZoomMode::Fit);
        view.zoom_by(2.0, (1000.0, 800.0), (4000.0, 3000.0));
        assert_eq!(view.mode, ZoomMode::Custom);
        assert!(approx(view.scale, 968.0 / 4000.0 * 2.0));
        view.set_actual();
        assert_eq!(view.effective_scale((100.0, 100.0), (4000.0, 3000.0)), 1.0);
        // Wheel up zooms in, wheel down out; clamps hold.
        view.zoom_wheel(-120.0, (1000.0, 800.0), (4000.0, 3000.0));
        assert!(view.scale > 1.0);
        for _ in 0..200 {
            view.zoom_by(2.0, (1000.0, 800.0), (4000.0, 3000.0));
        }
        assert_eq!(view.scale, MAX_SCALE);
        for _ in 0..400 {
            view.zoom_by(0.5, (1000.0, 800.0), (4000.0, 3000.0));
        }
        assert_eq!(view.scale, MIN_SCALE);
    }

    #[test]
    fn pan_clamps() {
        let mut view = ImageView::default();
        view.set_actual();
        // 4000 wide in 1000 viewport: max pan (4000-1000)/2+48.
        view.pan_by(100_000.0, -100_000.0, (1000.0, 800.0), (4000.0, 3000.0));
        assert!(approx(view.pan_x, 1548.0));
        assert!(approx(view.pan_y, -1148.0));
        // Fitted/small image: pan pinned to centre.
        view.set_fit();
        view.pan_by(500.0, 500.0, (1000.0, 800.0), (400.0, 300.0));
        assert_eq!((view.pan_x, view.pan_y), (0.0, 0.0));
    }

    #[test]
    fn image_headers() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&1920u32.to_be_bytes());
        png.extend_from_slice(&1080u32.to_be_bytes());
        let info = parse_image_head(&png, 12345);
        assert_eq!(info.format, "PNG");
        assert_eq!((info.width, info.height), (Some(1920), Some(1080)));

        let mut gif = b"GIF89a".to_vec();
        gif.extend_from_slice(&640u16.to_le_bytes());
        gif.extend_from_slice(&480u16.to_le_bytes());
        let info = parse_image_head(&gif, 1);
        assert_eq!((info.width, info.height), (Some(640), Some(480)));

        // WebP VP8X: canvas 800x600 stored minus one.
        let mut webp = b"RIFF\0\0\0\0WEBPVP8X".to_vec();
        webp.extend_from_slice(&[0; 8]); // flags+reserved up to offset 24
        webp.extend_from_slice(&799u32.to_le_bytes()[..3]);
        webp.extend_from_slice(&599u32.to_le_bytes()[..3]);
        let info = parse_image_head(&webp, 1);
        assert_eq!((info.width, info.height), (Some(800), Some(600)));

        let svg = br#"<svg xmlns="x" width="300" height="200"></svg>"#;
        let info = parse_image_head(svg, 1);
        assert_eq!((info.format.as_str(), info.width), ("SVG", Some(300)));

        // Truncated garbage never panics.
        assert_eq!(parse_image_head(&[0xFF, 0xD8, 0xFF], 0).format, "JPEG");
        assert_eq!(parse_image_head(&[], 0).format, "Unknown");
    }

    /// Build a little-endian TIFF with Make/Model + ExifIFD exposure.
    fn synthetic_tiff() -> Vec<u8> {
        let mut t = Vec::new();
        t.extend_from_slice(b"II*\0");
        t.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at 8
        // IFD0: 3 entries (Make, Model, ExifIFD ptr) = 2+36+4 = 42 → data at 50.
        t.extend_from_slice(&3u16.to_le_bytes());
        let make_at = 50u32;
        let model_at = make_at + 6; // "Canon\0"
        let exif_at = model_at + 13; // "Canon EOS R5\0"
        let entry = |t: &mut Vec<u8>, tag: u16, kind: u16, n: u32, value: [u8; 4]| {
            t.extend_from_slice(&tag.to_le_bytes());
            t.extend_from_slice(&kind.to_le_bytes());
            t.extend_from_slice(&n.to_le_bytes());
            t.extend_from_slice(&value);
        };
        entry(&mut t, 0x010F, 2, 6, make_at.to_le_bytes());
        entry(&mut t, 0x0110, 2, 13, model_at.to_le_bytes());
        entry(&mut t, 0x8769, 4, 1, exif_at.to_le_bytes());
        t.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        assert_eq!(t.len(), make_at as usize);
        t.extend_from_slice(b"Canon\0");
        assert_eq!(t.len(), model_at as usize);
        t.extend_from_slice(b"Canon EOS R5\0");
        assert_eq!(t.len(), exif_at as usize);
        // ExifIFD: ExposureTime 1/250, FNumber 28/10, ISO 400.
        let data_at = exif_at + 2 + 3 * 12 + 4;
        t.extend_from_slice(&3u16.to_le_bytes());
        entry(&mut t, 0x829A, 5, 1, data_at.to_le_bytes());
        entry(&mut t, 0x829D, 5, 1, (data_at + 8).to_le_bytes());
        let mut iso = [0u8; 4];
        iso[..2].copy_from_slice(&400u16.to_le_bytes());
        entry(&mut t, 0x8827, 3, 1, iso);
        t.extend_from_slice(&0u32.to_le_bytes());
        t.extend_from_slice(&1u32.to_le_bytes());
        t.extend_from_slice(&250u32.to_le_bytes());
        t.extend_from_slice(&28u32.to_le_bytes());
        t.extend_from_slice(&10u32.to_le_bytes());
        t
    }

    #[test]
    fn exif_parsing() {
        let rows = parse_tiff(&synthetic_tiff());
        assert!(rows.contains(&("Camera make".into(), "Canon".into())));
        assert!(rows.contains(&("Camera model".into(), "Canon EOS R5".into())));
        assert!(rows.contains(&("Exposure".into(), "1/250 s".into())));
        assert!(rows.contains(&("Aperture".into(), "f/2.8".into())));
        assert!(rows.contains(&("ISO".into(), "400".into())));
        // Inside a JPEG APP1 segment, with SOF dimensions.
        let tiff = synthetic_tiff();
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend_from_slice(&((tiff.len() + 8) as u16).to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xFF, 0xC0, 0, 17, 8]);
        jpeg.extend_from_slice(&3000u16.to_be_bytes());
        jpeg.extend_from_slice(&4000u16.to_be_bytes());
        let info = parse_image_head(&jpeg, 999);
        assert_eq!((info.width, info.height), (Some(4000), Some(3000)));
        assert!(info.exif.iter().any(|(l, _)| l == "ISO"));
        // Hostile offsets: no panic, no rows.
        assert!(parse_tiff(b"II*\0\xff\xff\xff\xff").is_empty());
        assert!(parse_tiff(b"MM\0*\0\0\0\x08\0\x01\xff\xff").is_empty());
    }

    fn synthetic_wav(seconds: f64, rate: u32) -> Vec<u8> {
        let frames = (seconds * f64::from(rate)) as usize;
        let data_len = frames * 2;
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend_from_slice(&16u32.to_le_bytes());
        w.extend_from_slice(&1u16.to_le_bytes()); // PCM
        w.extend_from_slice(&1u16.to_le_bytes()); // mono
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 2).to_le_bytes());
        w.extend_from_slice(&2u16.to_le_bytes());
        w.extend_from_slice(&16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend_from_slice(&(data_len as u32).to_le_bytes());
        for i in 0..frames {
            let v = if i % 2 == 0 { 16384i16 } else { -16384 };
            w.extend_from_slice(&v.to_le_bytes());
        }
        w
    }

    #[test]
    fn wav_and_waveform() {
        let wav = synthetic_wav(2.0, 8000);
        let info = parse_wav(&wav, wav.len() as u64);
        let Some(info) = info else {
            panic!("wav parses")
        };
        assert_eq!(info.sample_rate, Some(8000));
        assert_eq!(info.channels, Some(1));
        assert!((info.duration_secs.unwrap_or(0.0) - 2.0).abs() < 0.01);
        let peaks = wav_waveform(&wav, 16);
        let Some(peaks) = peaks else { panic!("peaks") };
        assert_eq!(peaks.len(), 16);
        assert!(peaks.iter().all(|p| (*p - 0.5).abs() < 0.01));
        assert_eq!(peaks_from_s16(&[0, 32767, -32768, 100], 2).len(), 2);
        assert!(peaks_from_s16(&[], 8).is_empty());
    }

    #[test]
    fn flac_mp3_ffprobe() {
        // FLAC: 44100 Hz, stereo, 44100*3 samples.
        let mut flac = b"fLaC".to_vec();
        flac.extend_from_slice(&[0, 0, 0, 34]); // block header
        flac.extend_from_slice(&[0; 10]); // min/max block+frame
        let rate = 44100u32;
        let total = 44100u64 * 3;
        let mut packed = [0u8; 8];
        packed[0] = (rate >> 12) as u8;
        packed[1] = (rate >> 4) as u8;
        packed[2] = ((rate & 0xF) << 4) as u8 | (1 << 1); // stereo (2-1), 16bps hi bits 0
        packed[3] = ((total >> 32) & 0xF) as u8;
        packed[4] = (total >> 24) as u8;
        packed[5] = (total >> 16) as u8;
        packed[6] = (total >> 8) as u8;
        packed[7] = total as u8;
        flac.extend_from_slice(&packed);
        let Some(info) = parse_flac(&flac) else {
            panic!("flac parses")
        };
        assert_eq!(info.sample_rate, Some(44100));
        assert_eq!(info.channels, Some(2));
        assert!((info.duration_secs.unwrap_or(0.0) - 3.0).abs() < 0.01);

        // MP3 frame: MPEG1 L3 128kbps 44.1kHz, 1_600_000 bytes ≈ 100s.
        let mp3 = [0xFF, 0xFB, 0x90, 0x00];
        let Some(info) = parse_mp3(&mp3, 1_600_000) else {
            panic!("mp3 parses")
        };
        assert_eq!(info.bitrate_kbps, Some(128));
        assert!((info.duration_secs.unwrap_or(0.0) - 100.0).abs() < 0.1);

        let probed = parse_ffprobe(
            "codec_name=h264\ncodec_type=video\nwidth=1920\nheight=1080\n\
             codec_name=aac\ncodec_type=audio\nsample_rate=48000\nchannels=2\n\
             duration=95.5\nbit_rate=2500000\nTAG:title=Clip\n",
        );
        assert_eq!(probed.codec.as_deref(), Some("h264 + aac"));
        assert_eq!((probed.width, probed.height), (Some(1920), Some(1080)));
        assert_eq!(probed.sample_rate, Some(48000));
        assert_eq!(probed.duration_secs, Some(95.5));
        assert_eq!(probed.title.as_deref(), Some("Clip"));
    }

    #[test]
    fn formatting_and_siblings() {
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(1536), "1.5 KiB");
        assert_eq!(format_duration(65.0), "1:05");
        assert_eq!(format_duration(3661.0), "1:01:01");
        assert_eq!(format_duration(-3.0), "0:00");

        let dir = std::env::temp_dir().join(format!("mv-media-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert!(std::fs::create_dir_all(&dir).is_ok());
        for name in ["b.png", "a.png", "c.txt", "d.jpg"] {
            assert!(std::fs::write(dir.join(name), b"x").is_ok());
        }
        let (index, total, _) = sibling_position(&dir.join("b.png"), Kind::Image);
        assert_eq!((index, total), (1, 3));
        assert_eq!(
            neighbour(&dir.join("b.png"), Kind::Image, 1),
            Some(dir.join("d.jpg"))
        );
        assert_eq!(
            neighbour(&dir.join("a.png"), Kind::Image, -1),
            Some(dir.join("d.jpg")),
            "wraps"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
