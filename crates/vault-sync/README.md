# vault-sync

MindVault LAN vault sync (desktop <-> mobile). Fastest-LAN design: one
persistent TCP connection, binary frames, no HTTP, no JSON on the wire, no
base64, no polling protocol.

## Transport

- TCP with `TCP_NODELAY` on both ends. One connection carries catch-up,
  live edits, deletes, bulk chunks, ping/pong.
- Frame: `u32 LE len || u64 LE counter || ciphertext || 32B tag`.
  Plaintext is `1-byte message type + binary fields` (LE integers,
  length-prefixed strings/bytes, hashes as raw 32 bytes).
- Encryption: ChaCha20 stream + HMAC-SHA256 encrypt-then-MAC per frame,
  counter nonce, exact-next-counter check rejects replay/reorder and any
  tampering (MAC covers header + ciphertext).
- Handshake (Noise-PSK style): exchange random nonces + salts, HMAC proof
  of PSK knowledge both ways over the transcript, directional keys via
  HKDF-SHA256. PSK is either a pairing code (`derive_psk`, HKDF after
  HMAC stretching so a captured proof can't be brute-forced offline) or a
  stored 32-byte token issued at pairing.
- Compression: zlib (flate2, fast level) only for payloads > 256 KiB and
  only when it actually shrinks them.

### Why not QUIC?

No `quinn` (or any QUIC stack) exists in the root `Cargo.lock`, and this
crate must not add network dependencies. On a LAN, QUIC's wins (0-RTT,
loss recovery, head-of-line avoidance across streams) don't apply: loss is
~zero, RTT is sub-millisecond, and we already get stream prioritization
from the writer scheduler below. TCP + `TCP_NODELAY` + binary frames is
the fastest thing buildable from the locked dependency set.

## Sync model

- `scan_vault` -> content-addressed `Manifest` (SHA-256 per file),
  excluding `.mindvault/`, `.git/`, `.trash/`, temp files, symlinks.
- `SyncState` in `<vault>/.mindvault/sync-state.json` (the only JSON in
  the crate): base hashes at last sync + deletion tombstones + device id,
  written atomically. Offline deletions become tombstones before scan.
- Pure three-way `plan(local, remote, base, tombstones)`: same hash =
  nothing; one side only = copy; tombstone vs unmodified = delete;
  tombstone vs modified-since-base = modified wins (never lose data);
  both changed = conflict, newer mtime wins the main path and the loser
  is preserved as `name (conflict <device> <date>).ext` on **both** sides.
- Catch-up: exchange manifests/bases/tombstones/partials, server computes
  the plan and drives transfers both ways, both sides persist
  `base = final manifest`. Every reconnect re-runs catch-up.
- Path traversal guard on every peer-supplied path; atomic apply
  (temp + fsync + rename), mtime restored.

## Big files (> 1 MiB)

- 512 KiB chunks (`FileBegin`/`FileAccept`/`FileChunk`/`FileEnd`/`FileAck`).
  `FileBegin` carries per-block truncated SHA-256 hashes; the receiver
  replies with a have-bitmap built from (a) a resumable partial in
  `.mindvault/sync-partial/` (temp file + bitmap sidecar, kept across
  disconnects/cancels) and (b) delta blocks copied from its existing
  version. Sender transmits only missing chunks.
- Receiver writes chunks at offsets into the partial, verifies the
  whole-file SHA-256, then atomically renames into place.
- Priority scheduler: one writer thread, priority queue (live/control/
  small files, cap 256) always preempts between bulk chunks (bulk queue
  cap 8 chunks). A small edit lands in < 1 s even mid-64 MiB transfer
  (tested). Bounded queues = bounded memory under backpressure.
- `SyncEvent::Progress` (throttled ~10/s), pause/cancel via
  `TransferControl` / `LiveSession::{pause,resume,cancel}_transfers`.
  Pause holds bulk only; cancel aborts bulk and keeps partials for resume.

## Live session

After catch-up on the same connection: watcher polls every 300 ms
(mtime+size precheck, hash only changed), debounces 500 ms, pushes
edits/deletes; receiver applies atomically and emits
`SyncEvent::{RemoteChanged, RemoteDeleted, Conflict, Connected,
Disconnected, Progress, ...}` for UI live-reload + presence.
Simultaneous edits resolve deterministically (newer mtime wins, loser
preserved as conflict copy on both sides, never silent overwrite).
Ping every 5 s, dead-peer detection at 15 s.

`serve_forever(listener, root, name, auth_provider, events, stop)` serves
one peer at a time and re-accepts after disconnect. Discovery is UDP
broadcast (`announce_loop` / `discover`, port 42424).

## Limits

- One peer per server at a time; state base is per-vault (last sync with
  any peer), so multi-peer topologies reconcile pairwise.
- Whole-file frames cap at 256 MiB frame size; chunked path has no such
  cap in practice (chunk count is u32).
- Empty directories are not synced. Non-UTF-8 filenames are skipped.
- Tombstones prune after 90 days; a peer offline longer may resurrect a
  deleted file (safe direction).
