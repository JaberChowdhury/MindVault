//! Binary wire codec. No JSON, no base64: 1-byte message type, then
//! little-endian integers and length-prefixed strings/bytes. Hashes travel
//! as raw 32 bytes (block hashes truncated to 16). This plaintext is what
//! the encrypted frame layer (see [`crate::crypto`]) carries.

use crate::session::{Mode, SummaryCounts};
use crate::{Error, FileEntry, Manifest, PartialInfo, Result, Tombstone, hash_to_raw, hex_encode};
use std::collections::BTreeMap;

/// One protocol message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    /// Client -> server, plaintext handshake frame.
    Hello {
        device_id: String,
        device_name: String,
        mode: Mode,
        nonce: [u8; 32],
        salt: [u8; 16],
    },
    /// Server -> client, plaintext handshake frame.
    HelloAck {
        device_id: String,
        device_name: String,
        mode: Mode,
        nonce: [u8; 32],
        salt: [u8; 16],
    },
    /// HMAC proof of PSK knowledge over the handshake transcript.
    Proof {
        mac: [u8; 32],
    },
    /// Catch-up exchange: snapshot + base + tombstones + resumable partials.
    ManifestMsg {
        manifest: Manifest,
        base: BTreeMap<String, String>,
        tombstones: BTreeMap<String, Tombstone>,
        partials: Vec<PartialInfo>,
    },
    /// Whole small file (<= 1 MiB), optionally zlib-compressed.
    FileData {
        path: String,
        mtime_ms: i64,
        hash: String,
        compressed: bool,
        orig_len: u64,
        data: Vec<u8>,
    },
    /// Server asks the client to send this file.
    RequestFile {
        path: String,
    },
    /// Delete this path on the receiving side.
    Delete {
        path: String,
    },
    /// Whole small conflict copy; `path` is the original, `copy_name` the
    /// destination the loser content must be preserved at.
    ConflictCopy {
        path: String,
        copy_name: String,
        mtime_ms: i64,
        hash: String,
        compressed: bool,
        orig_len: u64,
        data: Vec<u8>,
    },
    /// Start of a chunked big-file transfer (> 1 MiB). `copy_name` set means
    /// the destination is a conflict copy of `path`, not the main path.
    /// `block_hashes` are truncated SHA-256 (16 B) per 512 KiB block, for
    /// receiver-side delta matching against its existing version.
    FileBegin {
        transfer_id: u32,
        path: String,
        copy_name: Option<String>,
        size: u64,
        mtime_ms: i64,
        hash: String,
        block_hashes: Vec<[u8; 16]>,
    },
    /// Receiver's have-bitmap (resume + delta blocks already present).
    /// Bit i set = chunk i already in the partial temp file.
    FileAccept {
        transfer_id: u32,
        bitmap: Vec<u8>,
    },
    /// One 512 KiB chunk (last may be short), optionally zlib-compressed.
    FileChunk {
        transfer_id: u32,
        index: u32,
        compressed: bool,
        data: Vec<u8>,
    },
    /// Sender has sent every chunk the bitmap said was missing.
    FileEnd {
        transfer_id: u32,
    },
    /// Receiver verified the whole-file hash and renamed into place.
    /// `applied_main` false means the content was preserved as a conflict
    /// copy instead (receiver's local version won).
    FileAck {
        transfer_id: u32,
        applied_main: bool,
    },
    /// Receiver applied a small file; `applied_main` as in FileAck. Lets
    /// the sender advance its base only once the peer agrees, which is
    /// what makes simultaneous-edit detection work.
    Applied {
        path: String,
        hash: String,
        applied_main: bool,
    },
    /// Live-mode flow control: receiver wrote this chunk. The bulk sender
    /// keeps only a small window of unacked chunks in flight, so a
    /// priority frame never sits behind megabytes already in socket buffers.
    ChunkAck {
        transfer_id: u32,
        index: u32,
    },
    /// Sender aborted (cancel/disconnect); receiver keeps the partial.
    FileAbort {
        transfer_id: u32,
    },
    /// Fresh pairing token, server -> client, encrypted, after catch-up.
    PairedToken {
        token: [u8; 32],
    },
    /// Catch-up finished (one-shot session); carries the merged tombstone
    /// set so both sides persist identical state.
    Done {
        counts: SummaryCounts,
        tombstones: BTreeMap<String, Tombstone>,
    },
    /// Catch-up finished, stay connected for live sync.
    LiveBegin {
        counts: SummaryCounts,
        tombstones: BTreeMap<String, Tombstone>,
    },
    Ping {
        seq: u64,
    },
    Pong {
        seq: u64,
    },
    Error {
        msg: String,
    },
}

const T_HELLO: u8 = 0x01;
const T_HELLO_ACK: u8 = 0x02;
const T_PROOF: u8 = 0x03;
const T_MANIFEST: u8 = 0x04;
const T_FILE_DATA: u8 = 0x05;
const T_REQUEST: u8 = 0x06;
const T_DELETE: u8 = 0x07;
const T_CONFLICT_COPY: u8 = 0x08;
const T_FILE_BEGIN: u8 = 0x09;
const T_FILE_ACCEPT: u8 = 0x0a;
const T_FILE_CHUNK: u8 = 0x0b;
const T_FILE_END: u8 = 0x0c;
const T_FILE_ACK: u8 = 0x0d;
const T_FILE_ABORT: u8 = 0x0e;
const T_PAIRED_TOKEN: u8 = 0x0f;
const T_DONE: u8 = 0x10;
const T_LIVE_BEGIN: u8 = 0x11;
const T_PING: u8 = 0x12;
const T_PONG: u8 = 0x13;
const T_ERROR: u8 = 0x14;
const T_APPLIED: u8 = 0x15;
const T_CHUNK_ACK: u8 = 0x16;

struct Writer(Vec<u8>);

impl Writer {
    fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    fn raw(&mut self, v: &[u8]) {
        self.0.extend_from_slice(v);
    }
    fn bytes(&mut self, v: &[u8]) {
        self.u32(v.len() as u32);
        self.raw(v);
    }
    fn string(&mut self, v: &str) {
        self.bytes(v.as_bytes());
    }
    fn hash(&mut self, hex: &str) -> Result<()> {
        self.raw(&hash_to_raw(hex)?);
        Ok(())
    }
    fn tombstones(&mut self, map: &BTreeMap<String, Tombstone>) -> Result<()> {
        self.u32(map.len() as u32);
        for (path, tomb) in map {
            self.string(path);
            self.i64(tomb.deleted_at_ms);
            self.hash(&tomb.hash)?;
        }
        Ok(())
    }
    fn counts(&mut self, c: &SummaryCounts) {
        self.u32(c.sent);
        self.u32(c.received);
        self.u32(c.deleted);
        self.u32(c.conflicts);
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| Error::Protocol("length overflow".into()))?;
        if end > self.buf.len() {
            return Err(Error::Protocol("truncated message".into()));
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn u64(&mut self) -> Result<u64> {
        let b = self.take(8)?;
        let mut arr = [0u8; 8];
        arr.copy_from_slice(b);
        Ok(u64::from_le_bytes(arr))
    }
    fn i64(&mut self) -> Result<i64> {
        Ok(self.u64()? as i64)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N]> {
        let b = self.take(N)?;
        let mut arr = [0u8; N];
        arr.copy_from_slice(b);
        Ok(arr)
    }
    fn bytes(&mut self) -> Result<Vec<u8>> {
        let len = self.u32()? as usize;
        Ok(self.take(len)?.to_vec())
    }
    fn string(&mut self) -> Result<String> {
        let bytes = self.bytes()?;
        String::from_utf8(bytes).map_err(|_| Error::Protocol("invalid utf-8 string".into()))
    }
    fn hash(&mut self) -> Result<String> {
        Ok(hex_encode(&self.array::<32>()?))
    }
    fn tombstones(&mut self) -> Result<BTreeMap<String, Tombstone>> {
        let count = self.u32()?;
        let mut map = BTreeMap::new();
        for _ in 0..count {
            let path = self.string()?;
            let deleted_at_ms = self.i64()?;
            let hash = self.hash()?;
            map.insert(
                path,
                Tombstone {
                    deleted_at_ms,
                    hash,
                },
            );
        }
        Ok(map)
    }
    fn counts(&mut self) -> Result<SummaryCounts> {
        Ok(SummaryCounts {
            sent: self.u32()?,
            received: self.u32()?,
            deleted: self.u32()?,
            conflicts: self.u32()?,
        })
    }
    fn finish(&self) -> Result<()> {
        if self.pos != self.buf.len() {
            return Err(Error::Protocol("trailing bytes in message".into()));
        }
        Ok(())
    }
}

fn mode_to_u8(mode: Mode) -> u8 {
    match mode {
        Mode::Pair => 0,
        Mode::Token => 1,
    }
}

fn mode_from_u8(v: u8) -> Result<Mode> {
    match v {
        0 => Ok(Mode::Pair),
        1 => Ok(Mode::Token),
        _ => Err(Error::Protocol(format!("bad mode byte {v}"))),
    }
}

/// Encode a message to its plaintext frame payload.
pub fn encode(msg: &Message) -> Result<Vec<u8>> {
    let mut w = Writer(Vec::new());
    match msg {
        Message::Hello {
            device_id,
            device_name,
            mode,
            nonce,
            salt,
        } => {
            w.u8(T_HELLO);
            w.string(device_id);
            w.string(device_name);
            w.u8(mode_to_u8(*mode));
            w.raw(nonce);
            w.raw(salt);
        }
        Message::HelloAck {
            device_id,
            device_name,
            mode,
            nonce,
            salt,
        } => {
            w.u8(T_HELLO_ACK);
            w.string(device_id);
            w.string(device_name);
            w.u8(mode_to_u8(*mode));
            w.raw(nonce);
            w.raw(salt);
        }
        Message::Proof { mac } => {
            w.u8(T_PROOF);
            w.raw(mac);
        }
        Message::ManifestMsg {
            manifest,
            base,
            tombstones,
            partials,
        } => {
            w.u8(T_MANIFEST);
            w.u32(manifest.files.len() as u32);
            for entry in manifest.files.values() {
                w.string(&entry.path);
                w.hash(&entry.sha256)?;
                w.u64(entry.size);
                w.i64(entry.mtime_ms);
            }
            w.u32(base.len() as u32);
            for (path, hash) in base {
                w.string(path);
                w.hash(hash)?;
            }
            w.tombstones(tombstones)?;
            w.u32(partials.len() as u32);
            for p in partials {
                w.string(&p.path);
                w.hash(&p.hash)?;
                w.u64(p.size);
                w.i64(p.mtime_ms);
                w.u32(p.chunk_count);
                w.bytes(&p.bitmap);
            }
        }
        Message::FileData {
            path,
            mtime_ms,
            hash,
            compressed,
            orig_len,
            data,
        } => {
            w.u8(T_FILE_DATA);
            w.string(path);
            w.i64(*mtime_ms);
            w.hash(hash)?;
            w.u8(u8::from(*compressed));
            w.u64(*orig_len);
            w.bytes(data);
        }
        Message::RequestFile { path } => {
            w.u8(T_REQUEST);
            w.string(path);
        }
        Message::Delete { path } => {
            w.u8(T_DELETE);
            w.string(path);
        }
        Message::ConflictCopy {
            path,
            copy_name,
            mtime_ms,
            hash,
            compressed,
            orig_len,
            data,
        } => {
            w.u8(T_CONFLICT_COPY);
            w.string(path);
            w.string(copy_name);
            w.i64(*mtime_ms);
            w.hash(hash)?;
            w.u8(u8::from(*compressed));
            w.u64(*orig_len);
            w.bytes(data);
        }
        Message::FileBegin {
            transfer_id,
            path,
            copy_name,
            size,
            mtime_ms,
            hash,
            block_hashes,
        } => {
            w.u8(T_FILE_BEGIN);
            w.u32(*transfer_id);
            w.string(path);
            match copy_name {
                Some(name) => {
                    w.u8(1);
                    w.string(name);
                }
                None => w.u8(0),
            }
            w.u64(*size);
            w.i64(*mtime_ms);
            w.hash(hash)?;
            w.u32(block_hashes.len() as u32);
            for h in block_hashes {
                w.raw(h);
            }
        }
        Message::FileAccept {
            transfer_id,
            bitmap,
        } => {
            w.u8(T_FILE_ACCEPT);
            w.u32(*transfer_id);
            w.bytes(bitmap);
        }
        Message::FileChunk {
            transfer_id,
            index,
            compressed,
            data,
        } => {
            w.u8(T_FILE_CHUNK);
            w.u32(*transfer_id);
            w.u32(*index);
            w.u8(u8::from(*compressed));
            w.bytes(data);
        }
        Message::FileEnd { transfer_id } => {
            w.u8(T_FILE_END);
            w.u32(*transfer_id);
        }
        Message::FileAck {
            transfer_id,
            applied_main,
        } => {
            w.u8(T_FILE_ACK);
            w.u32(*transfer_id);
            w.u8(u8::from(*applied_main));
        }
        Message::Applied {
            path,
            hash,
            applied_main,
        } => {
            w.u8(T_APPLIED);
            w.string(path);
            w.hash(hash)?;
            w.u8(u8::from(*applied_main));
        }
        Message::FileAbort { transfer_id } => {
            w.u8(T_FILE_ABORT);
            w.u32(*transfer_id);
        }
        Message::PairedToken { token } => {
            w.u8(T_PAIRED_TOKEN);
            w.raw(token);
        }
        Message::Done { counts, tombstones } => {
            w.u8(T_DONE);
            w.counts(counts);
            w.tombstones(tombstones)?;
        }
        Message::LiveBegin { counts, tombstones } => {
            w.u8(T_LIVE_BEGIN);
            w.counts(counts);
            w.tombstones(tombstones)?;
        }
        Message::ChunkAck { transfer_id, index } => {
            w.u8(T_CHUNK_ACK);
            w.u32(*transfer_id);
            w.u32(*index);
        }
        Message::Ping { seq } => {
            w.u8(T_PING);
            w.u64(*seq);
        }
        Message::Pong { seq } => {
            w.u8(T_PONG);
            w.u64(*seq);
        }
        Message::Error { msg } => {
            w.u8(T_ERROR);
            w.string(msg);
        }
    }
    Ok(w.0)
}

/// Decode a plaintext frame payload.
pub fn decode(buf: &[u8]) -> Result<Message> {
    let mut r = Reader { buf, pos: 0 };
    let tag = r.u8()?;
    let msg = match tag {
        T_HELLO => Message::Hello {
            device_id: r.string()?,
            device_name: r.string()?,
            mode: mode_from_u8(r.u8()?)?,
            nonce: r.array::<32>()?,
            salt: r.array::<16>()?,
        },
        T_HELLO_ACK => Message::HelloAck {
            device_id: r.string()?,
            device_name: r.string()?,
            mode: mode_from_u8(r.u8()?)?,
            nonce: r.array::<32>()?,
            salt: r.array::<16>()?,
        },
        T_PROOF => Message::Proof {
            mac: r.array::<32>()?,
        },
        T_MANIFEST => {
            let count = r.u32()?;
            let mut files = BTreeMap::new();
            for _ in 0..count {
                let path = r.string()?;
                let sha256 = r.hash()?;
                let size = r.u64()?;
                let mtime_ms = r.i64()?;
                files.insert(
                    path.clone(),
                    FileEntry {
                        path,
                        sha256,
                        size,
                        mtime_ms,
                    },
                );
            }
            let base_count = r.u32()?;
            let mut base = BTreeMap::new();
            for _ in 0..base_count {
                let path = r.string()?;
                let hash = r.hash()?;
                base.insert(path, hash);
            }
            let tombstones = r.tombstones()?;
            let partial_count = r.u32()?;
            let mut partials = Vec::new();
            for _ in 0..partial_count {
                partials.push(PartialInfo {
                    path: r.string()?,
                    hash: r.hash()?,
                    size: r.u64()?,
                    mtime_ms: r.i64()?,
                    chunk_count: r.u32()?,
                    bitmap: r.bytes()?,
                });
            }
            Message::ManifestMsg {
                manifest: Manifest { files },
                base,
                tombstones,
                partials,
            }
        }
        T_FILE_DATA => Message::FileData {
            path: r.string()?,
            mtime_ms: r.i64()?,
            hash: r.hash()?,
            compressed: r.u8()? != 0,
            orig_len: r.u64()?,
            data: r.bytes()?,
        },
        T_REQUEST => Message::RequestFile { path: r.string()? },
        T_DELETE => Message::Delete { path: r.string()? },
        T_CONFLICT_COPY => Message::ConflictCopy {
            path: r.string()?,
            copy_name: r.string()?,
            mtime_ms: r.i64()?,
            hash: r.hash()?,
            compressed: r.u8()? != 0,
            orig_len: r.u64()?,
            data: r.bytes()?,
        },
        T_FILE_BEGIN => {
            let transfer_id = r.u32()?;
            let path = r.string()?;
            let copy_name = if r.u8()? != 0 {
                Some(r.string()?)
            } else {
                None
            };
            let size = r.u64()?;
            let mtime_ms = r.i64()?;
            let hash = r.hash()?;
            let block_count = r.u32()?;
            if block_count > 1_000_000 {
                return Err(Error::Protocol("implausible block count".into()));
            }
            let mut block_hashes = Vec::with_capacity(block_count as usize);
            for _ in 0..block_count {
                block_hashes.push(r.array::<16>()?);
            }
            Message::FileBegin {
                transfer_id,
                path,
                copy_name,
                size,
                mtime_ms,
                hash,
                block_hashes,
            }
        }
        T_FILE_ACCEPT => Message::FileAccept {
            transfer_id: r.u32()?,
            bitmap: r.bytes()?,
        },
        T_FILE_CHUNK => Message::FileChunk {
            transfer_id: r.u32()?,
            index: r.u32()?,
            compressed: r.u8()? != 0,
            data: r.bytes()?,
        },
        T_FILE_END => Message::FileEnd {
            transfer_id: r.u32()?,
        },
        T_FILE_ACK => Message::FileAck {
            transfer_id: r.u32()?,
            applied_main: r.u8()? != 0,
        },
        T_APPLIED => Message::Applied {
            path: r.string()?,
            hash: r.hash()?,
            applied_main: r.u8()? != 0,
        },
        T_FILE_ABORT => Message::FileAbort {
            transfer_id: r.u32()?,
        },
        T_PAIRED_TOKEN => Message::PairedToken {
            token: r.array::<32>()?,
        },
        T_DONE => Message::Done {
            counts: r.counts()?,
            tombstones: r.tombstones()?,
        },
        T_LIVE_BEGIN => Message::LiveBegin {
            counts: r.counts()?,
            tombstones: r.tombstones()?,
        },
        T_CHUNK_ACK => Message::ChunkAck {
            transfer_id: r.u32()?,
            index: r.u32()?,
        },
        T_PING => Message::Ping { seq: r.u64()? },
        T_PONG => Message::Pong { seq: r.u64()? },
        T_ERROR => Message::Error { msg: r.string()? },
        _ => return Err(Error::Protocol(format!("unknown message type {tag:#04x}"))),
    };
    r.finish()?;
    Ok(msg)
}
