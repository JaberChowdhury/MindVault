//! Key derivation and encrypted framing.
//!
//! Handshake (Noise-PSK style): both sides exchange random nonces + salts
//! and prove knowledge of the PSK with HMAC-SHA256 over the transcript,
//! then derive directional ChaCha20 + HMAC keys via HKDF-SHA256. Frames are
//! encrypt-then-MAC with a counter nonce; the counter travels in the frame
//! header (covered by the MAC) and must be exactly the next expected value,
//! which rejects replay and reordering.
//!
//! Wire frame: `u32 LE len || u64 LE counter || ciphertext || 32B tag`,
//! where `len` counts everything after itself and the tag is
//! HMAC-SHA256(mac_key, len_bytes || counter_bytes || ciphertext).

use crate::{Error, Result};
use chacha20::ChaCha20;
use chacha20::cipher::{KeyIvInit, StreamCipher};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit, Mac};
use rand::RngCore;
use sha2::Sha256;
use std::io::{self, Read, Write};

type HmacSha256 = Hmac<Sha256>;

/// Hard cap on one encrypted frame (a whole file travels in one frame).
/// 256 MiB leaves room for a ~192 MiB file plus compression overhead.
pub const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;
/// Cap for the plaintext handshake frames.
pub const MAX_HANDSHAKE_BYTES: usize = 64 * 1024;

/// Iterations of HMAC stretching applied to a pairing code before HKDF.
/// A pairing code is short; without stretching, a captured handshake proof
/// would let an attacker brute-force it offline instantly.
const PAIRING_STRETCH_ITERS: u32 = 30_000;

pub(crate) fn random_bytes<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    rand::rng().fill_bytes(&mut buf);
    buf
}

/// A fresh 32-byte pairing token (stored by both sides after pairing).
pub fn generate_token() -> [u8; 32] {
    random_bytes::<32>()
}

/// A human-typable pairing code: `XXXX-XXXX` from a 32-symbol alphabet
/// (40 bits). Display it on one device, type it on the other.
pub fn generate_pairing_code() -> String {
    const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let raw = random_bytes::<8>();
    let mut code = String::with_capacity(9);
    for (i, b) in raw.iter().enumerate() {
        if i == 4 {
            code.push('-');
        }
        code.push(ALPHABET[(b & 31) as usize] as char);
    }
    code
}

/// Normalize a typed pairing code: case-insensitive, separators ignored.
fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(|c| c.to_uppercase())
        .collect()
}

/// Derive the pairing PSK from a pairing code and salt via HKDF-SHA256,
/// after HMAC stretching (see [`PAIRING_STRETCH_ITERS`]). In a session the
/// salt is `client_salt || server_salt`, so neither side alone chooses it.
pub fn derive_psk(pairing_code: &str, salt: &[u8]) -> [u8; 32] {
    let code = normalize_code(pairing_code);
    // PBKDF2-style single-block stretch: U1 = HMAC(code, salt || 1),
    // then iterate and XOR.
    let mut u = hmac_sha256(code.as_bytes(), &[salt, &1u32.to_be_bytes()]);
    let mut stretched = u;
    for _ in 1..PAIRING_STRETCH_ITERS {
        u = hmac_sha256(code.as_bytes(), &[&u]);
        for (a, b) in stretched.iter_mut().zip(u.iter()) {
            *a ^= *b;
        }
    }
    hkdf32(salt, &stretched, b"mindvault-sync-psk-v1")
}

/// HKDF-SHA256 expand to 32 bytes.
pub(crate) fn hkdf32(salt: &[u8], ikm: &[u8], info: &[u8]) -> [u8; 32] {
    let hk = Hkdf::<Sha256>::new(Some(salt), ikm);
    let mut out = [0u8; 32];
    // 32 bytes is always a valid HKDF output length.
    let _ = hk.expand(info, &mut out);
    out
}

pub(crate) fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut mac = match HmacSha256::new_from_slice(key) {
        Ok(m) => m,
        // HMAC accepts any key length; this is unreachable in practice.
        Err(_) => return [0u8; 32],
    };
    for part in parts {
        mac.update(part);
    }
    mac.finalize().into_bytes().into()
}

pub(crate) fn hmac_verify(key: &[u8], parts: &[&[u8]], tag: &[u8]) -> bool {
    let mut mac = match HmacSha256::new_from_slice(key) {
        Ok(m) => m,
        Err(_) => return false,
    };
    for part in parts {
        mac.update(part);
    }
    // Constant-time comparison inside verify_slice.
    mac.verify_slice(tag).is_ok()
}

/// Directional session keys derived after the handshake proof.
pub(crate) struct SessionKeys {
    pub send_enc: [u8; 32],
    pub send_mac: [u8; 32],
    pub recv_enc: [u8; 32],
    pub recv_mac: [u8; 32],
}

pub(crate) fn derive_session_keys(
    psk: &[u8; 32],
    client_nonce: &[u8; 32],
    server_nonce: &[u8; 32],
    is_client: bool,
) -> SessionKeys {
    let mut salt = Vec::with_capacity(64);
    salt.extend_from_slice(client_nonce);
    salt.extend_from_slice(server_nonce);
    let c2s_enc = hkdf32(&salt, psk, b"mindvault-sync-v1 c2s enc");
    let c2s_mac = hkdf32(&salt, psk, b"mindvault-sync-v1 c2s mac");
    let s2c_enc = hkdf32(&salt, psk, b"mindvault-sync-v1 s2c enc");
    let s2c_mac = hkdf32(&salt, psk, b"mindvault-sync-v1 s2c mac");
    if is_client {
        SessionKeys {
            send_enc: c2s_enc,
            send_mac: c2s_mac,
            recv_enc: s2c_enc,
            recv_mac: s2c_mac,
        }
    } else {
        SessionKeys {
            send_enc: s2c_enc,
            send_mac: s2c_mac,
            recv_enc: c2s_enc,
            recv_mac: c2s_mac,
        }
    }
}

pub(crate) fn proof_key(
    psk: &[u8; 32],
    client_nonce: &[u8; 32],
    server_nonce: &[u8; 32],
) -> [u8; 32] {
    let mut salt = Vec::with_capacity(64);
    salt.extend_from_slice(client_nonce);
    salt.extend_from_slice(server_nonce);
    hkdf32(&salt, psk, b"mindvault-sync-v1 proof")
}

fn chacha20_xor(key: &[u8; 32], counter: u64, data: &mut [u8]) {
    let mut nonce = [0u8; 12];
    nonce[4..].copy_from_slice(&counter.to_le_bytes());
    let mut cipher = ChaCha20::new(&(*key).into(), &nonce.into());
    cipher.apply_keystream(data);
}

/// Encrypting frame writer over any `Write` (a TcpStream in practice).
pub struct FrameWriter<W: Write> {
    inner: W,
    enc_key: [u8; 32],
    mac_key: [u8; 32],
    counter: u64,
}

impl<W: Write> FrameWriter<W> {
    pub fn new(inner: W, enc_key: [u8; 32], mac_key: [u8; 32]) -> Self {
        FrameWriter {
            inner,
            enc_key,
            mac_key,
            counter: 0,
        }
    }

    pub fn into_inner(self) -> W {
        self.inner
    }

    pub fn get_ref(&self) -> &W {
        &self.inner
    }

    pub fn send(&mut self, plaintext: &[u8]) -> Result<()> {
        let len = 8 + plaintext.len() + 32;
        if len > MAX_FRAME_BYTES {
            return Err(Error::FrameTooLarge(len));
        }
        let counter = self.counter;
        let mut ciphertext = plaintext.to_vec();
        chacha20_xor(&self.enc_key, counter, &mut ciphertext);
        let len_bytes = (len as u32).to_le_bytes();
        let counter_bytes = counter.to_le_bytes();
        let tag = hmac_sha256(&self.mac_key, &[&len_bytes, &counter_bytes, &ciphertext]);
        // One writev-style burst: header + ciphertext + tag in a single
        // buffer so Nagle/TCP_NODELAY sees one segment for small frames.
        let mut frame = Vec::with_capacity(4 + len);
        frame.extend_from_slice(&len_bytes);
        frame.extend_from_slice(&counter_bytes);
        frame.extend_from_slice(&ciphertext);
        frame.extend_from_slice(&tag);
        self.inner.write_all(&frame)?;
        self.inner.flush()?;
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| Error::Protocol("frame counter exhausted".to_string()))?;
        Ok(())
    }
}

/// Decrypting frame reader over any `Read`. Rejects bad MACs and any
/// counter other than the exact next expected one.
///
/// Buffered state machine: a read timeout (`WouldBlock`) mid-frame leaves
/// the partial bytes buffered, so the live reader thread can poll with a
/// socket read timeout without corrupting the stream.
pub struct FrameReader<R: Read> {
    inner: R,
    enc_key: [u8; 32],
    mac_key: [u8; 32],
    expected_counter: u64,
    buf: Vec<u8>,
}

impl<R: Read> FrameReader<R> {
    pub fn new(inner: R, enc_key: [u8; 32], mac_key: [u8; 32]) -> Self {
        FrameReader {
            inner,
            enc_key,
            mac_key,
            expected_counter: 0,
            buf: Vec::new(),
        }
    }

    pub fn get_ref(&self) -> &R {
        &self.inner
    }

    pub fn recv(&mut self) -> Result<Vec<u8>> {
        loop {
            if self.buf.len() >= 4 {
                let len = u32::from_le_bytes([self.buf[0], self.buf[1], self.buf[2], self.buf[3]])
                    as usize;
                if len > MAX_FRAME_BYTES {
                    return Err(Error::FrameTooLarge(len));
                }
                if len < 8 + 32 {
                    return Err(Error::Protocol(format!("frame too short: {len}")));
                }
                if self.buf.len() >= 4 + len {
                    let frame: Vec<u8> = self.buf.drain(..4 + len).collect();
                    return self.decrypt_frame(&frame);
                }
            }
            let mut chunk = [0u8; 64 * 1024];
            match self.inner.read(&mut chunk) {
                Ok(0) => return Err(Error::Disconnected),
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) => return Err(Error::from(e)),
            }
        }
    }

    fn decrypt_frame(&mut self, frame: &[u8]) -> Result<Vec<u8>> {
        let (len_bytes, body) = frame.split_at(4);
        let (counter_bytes, rest) = body.split_at(8);
        let mut counter_arr = [0u8; 8];
        counter_arr.copy_from_slice(counter_bytes);
        let counter = u64::from_le_bytes(counter_arr);
        if counter != self.expected_counter {
            return Err(Error::Replay {
                expected: self.expected_counter,
                got: counter,
            });
        }
        let (ciphertext, tag) = rest.split_at(rest.len() - 32);
        if !hmac_verify(&self.mac_key, &[len_bytes, counter_bytes, ciphertext], tag) {
            return Err(Error::MacMismatch);
        }
        let mut plaintext = ciphertext.to_vec();
        chacha20_xor(&self.enc_key, counter, &mut plaintext);
        self.expected_counter = self
            .expected_counter
            .checked_add(1)
            .ok_or_else(|| Error::Protocol("frame counter exhausted".to_string()))?;
        Ok(plaintext)
    }
}

/// Plaintext length-prefixed frame, handshake only.
pub(crate) fn write_plain_frame<W: Write>(w: &mut W, payload: &[u8]) -> Result<()> {
    if payload.len() > MAX_HANDSHAKE_BYTES {
        return Err(Error::FrameTooLarge(payload.len()));
    }
    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    frame.extend_from_slice(payload);
    w.write_all(&frame)?;
    w.flush()?;
    Ok(())
}

pub(crate) fn read_plain_frame<R: Read>(r: &mut R) -> Result<Vec<u8>> {
    let mut len_bytes = [0u8; 4];
    r.read_exact(&mut len_bytes)?;
    let len = u32::from_le_bytes(len_bytes) as usize;
    if len > MAX_HANDSHAKE_BYTES {
        return Err(Error::FrameTooLarge(len));
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    Ok(payload)
}

/// Map a socket read timeout to `Ok(None)`-style control flow for the live
/// reader thread; other errors pass through.
pub(crate) fn is_timeout(e: &Error) -> bool {
    matches!(
        e,
        Error::Io(io_err)
            if io_err.kind() == io::ErrorKind::WouldBlock
                || io_err.kind() == io::ErrorKind::TimedOut
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frame_roundtrip_tamper_and_replay() {
        let enc = [7u8; 32];
        let mac = [9u8; 32];
        let mut writer = FrameWriter::new(Vec::new(), enc, mac);
        writer.send(b"hello vault").unwrap();
        writer.send(b"second frame").unwrap();
        let bytes = writer.into_inner();

        let mut reader = FrameReader::new(Cursor::new(bytes.clone()), enc, mac);
        assert_eq!(reader.recv().unwrap(), b"hello vault");
        assert_eq!(reader.recv().unwrap(), b"second frame");

        // Tamper one ciphertext byte: MAC must reject.
        let mut tampered = bytes.clone();
        tampered[20] ^= 0xff;
        let mut reader = FrameReader::new(Cursor::new(tampered), enc, mac);
        assert!(matches!(reader.recv(), Err(Error::MacMismatch)));

        // Replay the first frame twice: counter check must reject the copy.
        let first_len = 4 + u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
        let mut replayed = bytes[..first_len].to_vec();
        replayed.extend_from_slice(&bytes[..first_len]);
        let mut reader = FrameReader::new(Cursor::new(replayed), enc, mac);
        assert_eq!(reader.recv().unwrap(), b"hello vault");
        assert!(matches!(
            reader.recv(),
            Err(Error::Replay {
                expected: 1,
                got: 0
            })
        ));

        // Wrong keys: MAC rejects.
        let mut reader = FrameReader::new(Cursor::new(bytes), enc, [1u8; 32]);
        assert!(matches!(reader.recv(), Err(Error::MacMismatch)));
    }

    #[test]
    fn pairing_code_and_psk() {
        let code = generate_pairing_code();
        assert_eq!(code.len(), 9);
        assert_eq!(code.as_bytes()[4], b'-');
        let salt = [3u8; 32];
        let a = derive_psk(&code, &salt);
        // Normalization: case and separators do not matter.
        let b = derive_psk(&code.to_lowercase().replace('-', " "), &salt);
        assert_eq!(a, b);
        let c = derive_psk("XXXX-XXXX", &salt);
        assert_ne!(a, c);
        let d = derive_psk(&code, &[4u8; 32]);
        assert_ne!(a, d);
    }
}

impl FrameWriter<std::net::TcpStream> {
    /// Clone the underlying socket (for shutdown / timeout control).
    pub fn inner_clone(&self) -> std::io::Result<std::net::TcpStream> {
        self.inner.try_clone()
    }
}
