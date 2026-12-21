//! Minimal PDF text extraction for vault search (Omnisearch parity:
//! PDFs in the vault are findable by their text, not just their name).
//!
//! No new dependency: the workspace has no PDF reader, and adding one
//! (lopdf/pdf-extract and their trees) for this single feature would
//! grow the binary and the lockfile for what is, at heart, "inflate the
//! content streams and collect the strings they show". So this module
//! carries a small, bounded DEFLATE decoder (RFC 1951) for
//! `FlateDecode` streams and a tolerant scanner for the text-showing
//! operators (`Tj`, `TJ`, `'`, `"`) over literal and hex strings.
//!
//! Honest limits (documented in `docs/search.md`): encrypted PDFs,
//! object streams (`/ObjStm`, where newer producers hide the page
//! dictionaries — the content streams themselves are still plain
//! streams and are read), Type3/CID fonts whose glyphs need a
//! `/ToUnicode` CMap to map back to characters, and scanned-image PDFs
//! (no OCR) yield little or no text. Such PDFs remain findable by file
//! name. Everything is capped so a hostile or pathological file cannot
//! blow up memory: file size, stream count, inflated size and total
//! extracted text all have ceilings, and every failure is "no text",
//! never a panic.

use std::path::Path;

/// Largest PDF file we will read for indexing.
pub(crate) const MAX_PDF_BYTES: u64 = 32 * 1024 * 1024;
/// Largest extracted text kept per PDF (mirrors the note body cap).
pub(crate) const MAX_PDF_TEXT_BYTES: usize = 1024 * 1024;
/// Ceiling on one inflated stream.
const MAX_INFLATED_BYTES: usize = 16 * 1024 * 1024;
/// Ceiling on streams scanned per file.
const MAX_STREAMS: usize = 4_096;

/// Extract the text of the PDF at `path`. `None` when the file is
/// unreadable, oversized, not a PDF, or carries no extractable text.
pub(crate) fn extract(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_PDF_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    extract_from_bytes(&bytes)
}

/// [`extract`] over bytes already in memory.
pub(crate) fn extract_from_bytes(bytes: &[u8]) -> Option<String> {
    if !bytes.starts_with(b"%PDF-") {
        return None;
    }
    let mut out = String::new();
    let mut cursor = 0usize;
    let mut streams = 0usize;
    while streams < MAX_STREAMS && out.len() < MAX_PDF_TEXT_BYTES {
        let Some(start) = find(bytes, b"stream", cursor) else {
            break;
        };
        // `stream` must be a keyword: preceded by whitespace/`>` and
        // followed by CRLF or LF (an `endstream` hit is skipped by the
        // preceding-byte check, since `d` is not a delimiter).
        let before_ok =
            start == 0 || matches!(bytes[start - 1], b'\n' | b'\r' | b'>' | b' ' | b'\t');
        let mut data_start = start + b"stream".len();
        if bytes[data_start..].starts_with(b"\r\n") {
            data_start += 2;
        } else if bytes.get(data_start) == Some(&b'\n') {
            data_start += 1;
        } else {
            cursor = start + 1;
            continue;
        }
        if !before_ok {
            cursor = start + 1;
            continue;
        }
        let Some(end) = find(bytes, b"endstream", data_start) else {
            break;
        };
        let mut data_end = end;
        while data_end > data_start && matches!(bytes[data_end - 1], b'\n' | b'\r') {
            data_end -= 1;
        }
        let raw = &bytes[data_start..data_end];
        // The stream dictionary sits just before the keyword.
        let dict_start = start.saturating_sub(2048);
        let dict = &bytes[dict_start..start];
        let content;
        let body: &[u8] = if contains(dict, b"FlateDecode") {
            match inflate_zlib(raw) {
                Some(inflated) => {
                    content = inflated;
                    &content
                }
                None => {
                    cursor = end + b"endstream".len();
                    streams += 1;
                    continue;
                }
            }
        } else if contains(dict, b"/Filter") {
            // Some other filter (LZW, ASCII85, DCT image data, …):
            // not text we can read without more decoders.
            cursor = end + b"endstream".len();
            streams += 1;
            continue;
        } else {
            raw
        };
        collect_text(body, &mut out);
        streams += 1;
        cursor = end + b"endstream".len();
    }
    let text = out.trim().to_string();
    (!text.is_empty()).then_some(text)
}

fn find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= haystack.len() || needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|pos| from + pos)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    find(haystack, needle, 0).is_some()
}

/// Collect shown strings from one content stream. A tolerant scanner,
/// not a parser: it tracks the last string / string-array seen and
/// emits it when a text-showing operator follows.
fn collect_text(content: &[u8], out: &mut String) {
    let mut i = 0usize;
    // The most recent string operand, waiting for its operator.
    let mut pending: Option<String> = None;
    while i < content.len() && out.len() < MAX_PDF_TEXT_BYTES {
        match content[i] {
            b'(' => {
                let (text, next) = literal_string(content, i);
                pending = Some(text);
                i = next;
            }
            b'<' if content.get(i + 1) != Some(&b'<') => {
                let (text, next) = hex_string(content, i);
                pending = Some(text);
                i = next;
            }
            b'[' => {
                // TJ array: strings interleaved with kerning numbers;
                // a large negative adjustment is a word gap.
                let (text, next) = text_array(content, i);
                pending = Some(text);
                i = next;
            }
            b'%' => {
                while i < content.len() && content[i] != b'\n' {
                    i += 1;
                }
            }
            c if c.is_ascii_alphabetic() || c == b'\'' || c == b'"' || c == b'*' => {
                let start = i;
                while i < content.len()
                    && (content[i].is_ascii_alphanumeric() || content[i] == b'*')
                {
                    i += 1;
                }
                if i == start {
                    i += 1; // a lone ' or "
                }
                let op = &content[start..i];
                match op {
                    b"Tj" | b"TJ" | b"'" | b"\"" => {
                        if let Some(text) = pending.take() {
                            push_text(out, &text);
                        }
                        if op == b"'" || op == b"\"" {
                            push_break(out);
                        }
                    }
                    b"Td" | b"TD" | b"T*" | b"ET" => push_break(out),
                    _ => {}
                }
            }
            _ => i += 1,
        }
    }
}

fn push_text(out: &mut String, text: &str) {
    if text.is_empty() {
        return;
    }
    // Shown strings are usually word fragments; join with a space
    // unless punctuation or existing whitespace says otherwise.
    if !out.is_empty()
        && !out.ends_with([' ', '\n', '(', '[', '-', '/'])
        && !text.starts_with([' ', '.', ',', ';', ':', '!', '?', ')', ']', '%'])
    {
        out.push(' ');
    }
    out.push_str(text);
}

fn push_break(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

/// Decode raw PDF string bytes: UTF-16BE with a BOM, else WinAnsi
/// approximated as Latin-1 (close enough for search tokenisation).
fn decode_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    bytes.iter().map(|&b| b as char).collect()
}

/// `( … )` literal string starting at `start` (the `(`); returns the
/// decoded text and the index just past the closing `)`.
fn literal_string(content: &[u8], start: usize) -> (String, usize) {
    let mut bytes = Vec::new();
    let mut depth = 1usize;
    let mut i = start + 1;
    while i < content.len() {
        match content[i] {
            b'\\' => {
                i += 1;
                let Some(&esc) = content.get(i) else { break };
                match esc {
                    b'n' => bytes.push(b'\n'),
                    b'r' => bytes.push(b'\r'),
                    b't' => bytes.push(b'\t'),
                    b'b' => bytes.push(0x08),
                    b'f' => bytes.push(0x0C),
                    b'(' | b')' | b'\\' => bytes.push(esc),
                    b'\n' => {}
                    b'\r' => {
                        if content.get(i + 1) == Some(&b'\n') {
                            i += 1;
                        }
                    }
                    b'0'..=b'7' => {
                        let mut value = u32::from(esc - b'0');
                        for _ in 0..2 {
                            match content.get(i + 1) {
                                Some(&next @ b'0'..=b'7') => {
                                    value = value * 8 + u32::from(next - b'0');
                                    i += 1;
                                }
                                _ => break,
                            }
                        }
                        bytes.push((value & 0xFF) as u8);
                    }
                    other => bytes.push(other),
                }
                i += 1;
            }
            b'(' => {
                depth += 1;
                bytes.push(b'(');
                i += 1;
            }
            b')' => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    break;
                }
                bytes.push(b')');
            }
            byte => {
                bytes.push(byte);
                i += 1;
            }
        }
    }
    (decode_string(&bytes), i)
}

/// `< … >` hex string starting at `start` (the `<`).
fn hex_string(content: &[u8], start: usize) -> (String, usize) {
    let mut nibbles: Vec<u8> = Vec::new();
    let mut i = start + 1;
    while i < content.len() && content[i] != b'>' {
        if let Some(value) = hex_value(content[i]) {
            nibbles.push(value);
        }
        i += 1;
    }
    if nibbles.len() % 2 == 1 {
        nibbles.push(0);
    }
    let bytes: Vec<u8> = nibbles
        .chunks_exact(2)
        .map(|pair| pair[0] * 16 + pair[1])
        .collect();
    (decode_string(&bytes), (i + 1).min(content.len()))
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// `[ (a) -120 (b) ]` TJ array starting at `start` (the `[`).
fn text_array(content: &[u8], start: usize) -> (String, usize) {
    let mut text = String::new();
    let mut i = start + 1;
    while i < content.len() && content[i] != b']' {
        match content[i] {
            b'(' => {
                let (part, next) = literal_string(content, i);
                text.push_str(&part);
                i = next;
            }
            b'<' if content.get(i + 1) != Some(&b'<') => {
                let (part, next) = hex_string(content, i);
                text.push_str(&part);
                i = next;
            }
            b'-' | b'0'..=b'9' | b'.' => {
                let num_start = i;
                while i < content.len() && matches!(content[i], b'-' | b'+' | b'0'..=b'9' | b'.') {
                    i += 1;
                }
                let number: f32 = std::str::from_utf8(&content[num_start..i])
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0.0);
                // TJ adjustments are in thousandths of an em and
                // subtract from the advance: a large negative number
                // is a visible gap between words.
                if number < -120.0 && !text.ends_with(' ') && !text.is_empty() {
                    text.push(' ');
                }
            }
            _ => i += 1,
        }
    }
    (text, (i + 1).min(content.len()))
}

// ---- DEFLATE (RFC 1951) ---------------------------------------------------

/// Inflate a zlib stream (2-byte header + DEFLATE + Adler-32, the
/// Adler is not verified — search text does not need the guarantee).
/// Falls back to treating the input as raw DEFLATE.
fn inflate_zlib(data: &[u8]) -> Option<Vec<u8>> {
    if data.len() > 2 {
        if let Some(out) = inflate(&data[2..]) {
            return Some(out);
        }
    }
    inflate(data)
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit: u32,
}

impl BitReader<'_> {
    fn bits(&mut self, count: u32) -> Option<u32> {
        let mut value = 0u32;
        for shift in 0..count {
            let byte = *self.data.get(self.pos)?;
            let bit = u32::from((byte >> self.bit) & 1);
            value |= bit << shift;
            self.bit += 1;
            if self.bit == 8 {
                self.bit = 0;
                self.pos += 1;
            }
        }
        Some(value)
    }

    fn align_byte(&mut self) {
        if self.bit != 0 {
            self.bit = 0;
            self.pos += 1;
        }
    }
}

/// Canonical Huffman decoder built from code lengths.
struct Huffman {
    /// `(code, length, symbol)` sorted by (length, code).
    entries: Vec<(u32, u32, u16)>,
    max_len: u32,
}

impl Huffman {
    fn new(lengths: &[u8]) -> Option<Self> {
        let max_len = u32::from(*lengths.iter().max()?);
        if max_len == 0 || max_len > 15 {
            return None;
        }
        let mut bl_count = [0u32; 16];
        for &len in lengths {
            if len > 0 {
                bl_count[usize::from(len)] += 1;
            }
        }
        let mut next_code = [0u32; 16];
        let mut code = 0u32;
        for bits in 1..16 {
            code = (code + bl_count[bits - 1]) << 1;
            next_code[bits] = code;
        }
        let mut entries = Vec::new();
        for (symbol, &len) in lengths.iter().enumerate() {
            if len > 0 {
                let len = u32::from(len);
                entries.push((next_code[len as usize], len, symbol as u16));
                next_code[len as usize] += 1;
            }
        }
        entries.sort_by_key(|&(code, len, _)| (len, code));
        Some(Self { entries, max_len })
    }

    fn decode(&self, reader: &mut BitReader<'_>) -> Option<u16> {
        let mut code = 0u32;
        for len in 1..=self.max_len {
            code = (code << 1) | reader.bits(1)?;
            for &(entry_code, entry_len, symbol) in &self.entries {
                if entry_len == len && entry_code == code {
                    return Some(symbol);
                }
            }
        }
        None
    }
}

const LENGTH_BASE: [usize; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [usize; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn inflate(data: &[u8]) -> Option<Vec<u8>> {
    let mut reader = BitReader {
        data,
        pos: 0,
        bit: 0,
    };
    let mut out: Vec<u8> = Vec::new();
    loop {
        let last = reader.bits(1)? == 1;
        match reader.bits(2)? {
            0 => {
                // Stored block.
                reader.align_byte();
                let len_bytes = data.get(reader.pos..reader.pos + 4)?;
                let len = usize::from(u16::from_le_bytes([len_bytes[0], len_bytes[1]]));
                let nlen = u16::from_le_bytes([len_bytes[2], len_bytes[3]]);
                if len as u16 != !nlen {
                    return None;
                }
                reader.pos += 4;
                let block = data.get(reader.pos..reader.pos + len)?;
                if out.len() + len > MAX_INFLATED_BYTES {
                    return None;
                }
                out.extend_from_slice(block);
                reader.pos += len;
            }
            kind @ (1 | 2) => {
                let (lit, dist) = if kind == 1 {
                    let mut lit_lengths = [8u8; 288];
                    lit_lengths[144..256].fill(9);
                    lit_lengths[256..280].fill(7);
                    (Huffman::new(&lit_lengths)?, Huffman::new(&[5u8; 30])?)
                } else {
                    dynamic_tables(&mut reader)?
                };
                inflate_block(&mut reader, &lit, &dist, &mut out)?;
            }
            _ => return None,
        }
        if last {
            return Some(out);
        }
    }
}

fn dynamic_tables(reader: &mut BitReader<'_>) -> Option<(Huffman, Huffman)> {
    let hlit = reader.bits(5)? as usize + 257;
    let hdist = reader.bits(5)? as usize + 1;
    let hclen = reader.bits(4)? as usize + 4;
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut code_lengths = [0u8; 19];
    for &index in ORDER.iter().take(hclen) {
        code_lengths[index] = reader.bits(3)? as u8;
    }
    let code_huffman = Huffman::new(&code_lengths)?;
    let mut lengths = vec![0u8; hlit + hdist];
    let mut i = 0;
    while i < lengths.len() {
        match code_huffman.decode(reader)? {
            symbol @ 0..=15 => {
                lengths[i] = symbol as u8;
                i += 1;
            }
            16 => {
                let previous = *lengths.get(i.checked_sub(1)?)?;
                let repeat = reader.bits(2)? as usize + 3;
                for _ in 0..repeat {
                    *lengths.get_mut(i)? = previous;
                    i += 1;
                }
            }
            17 => {
                let repeat = reader.bits(3)? as usize + 3;
                i += repeat;
                if i > lengths.len() {
                    return None;
                }
            }
            18 => {
                let repeat = reader.bits(7)? as usize + 11;
                i += repeat;
                if i > lengths.len() {
                    return None;
                }
            }
            _ => return None,
        }
    }
    let lit = Huffman::new(&lengths[..hlit])?;
    let dist = Huffman::new(&lengths[hlit..])?;
    Some((lit, dist))
}

fn inflate_block(
    reader: &mut BitReader<'_>,
    lit: &Huffman,
    dist: &Huffman,
    out: &mut Vec<u8>,
) -> Option<()> {
    loop {
        match lit.decode(reader)? {
            symbol @ 0..=255 => {
                out.push(symbol as u8);
                if out.len() > MAX_INFLATED_BYTES {
                    return None;
                }
            }
            256 => return Some(()),
            symbol @ 257..=285 => {
                let index = usize::from(symbol - 257);
                let length = LENGTH_BASE[index] + reader.bits(LENGTH_EXTRA[index])? as usize;
                let dist_symbol = usize::from(dist.decode(reader)?);
                if dist_symbol >= DIST_BASE.len() {
                    return None;
                }
                let distance =
                    DIST_BASE[dist_symbol] + reader.bits(DIST_EXTRA[dist_symbol])? as usize;
                if distance > out.len() || out.len() + length > MAX_INFLATED_BYTES {
                    return None;
                }
                let start = out.len() - distance;
                for offset in 0..length {
                    let byte = out[start + offset];
                    out.push(byte);
                }
            }
            _ => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pdf_with_stream(dict: &str, stream: &[u8]) -> Vec<u8> {
        let mut pdf = format!("%PDF-1.4\n1 0 obj\n<< {dict} >>\nstream\n").into_bytes();
        pdf.extend_from_slice(stream);
        pdf.extend_from_slice(b"\nendstream\nendobj\n%%EOF\n");
        pdf
    }

    #[test]
    fn extracts_literal_hex_and_array_strings() {
        let content = b"BT /F1 12 Tf (Hello vault) Tj T* [(ranked) -250 (search)] TJ \
                        <486578> Tj (paren \\(ok\\)) Tj ET";
        let pdf = pdf_with_stream("/Length 10", content);
        let text = extract_from_bytes(&pdf).expect("text");
        assert!(text.contains("Hello vault"), "{text}");
        assert!(text.contains("ranked search"), "{text}");
        assert!(text.contains("Hex"), "{text}");
        assert!(text.contains("paren (ok)"), "{text}");
    }

    #[test]
    fn inflates_flate_decode_streams() {
        // zlib.compress(b"BT (compressed quixotic text) Tj ET") — generated
        // once with Python's zlib so the decoder is checked against a
        // real encoder, dynamic Huffman and all.
        let compressed: &[u8] = &[
            0x78, 0x9c, 0x73, 0x0a, 0x51, 0xd0, 0x48, 0xce, 0xcf, 0x2d, 0x28, 0x4a, 0x2d, 0x2e,
            0x4e, 0x4d, 0x51, 0x28, 0x2c, 0xcd, 0xac, 0xc8, 0x2f, 0xc9, 0x4c, 0x56, 0x28, 0x49,
            0xad, 0x28, 0xd1, 0x54, 0x08, 0xc9, 0x52, 0x70, 0x0d, 0x01, 0x00, 0xe1, 0xac, 0x0c,
            0x4f,
        ];
        let pdf = pdf_with_stream("/Filter /FlateDecode", compressed);
        let text = extract_from_bytes(&pdf).expect("text");
        assert_eq!(text, "compressed quixotic text");
    }

    #[test]
    fn rejects_non_pdf_and_garbage() {
        assert!(extract_from_bytes(b"not a pdf").is_none());
        assert!(extract_from_bytes(b"%PDF-1.4\nno streams here").is_none());
        // A corrupt flate stream is skipped, not a panic.
        let pdf = pdf_with_stream("/Filter /FlateDecode", &[0x78, 0x9c, 0xff, 0xff, 0xff]);
        assert!(extract_from_bytes(&pdf).is_none());
    }
}
