# Sync design — git + WebDAV/S3 (built, Wave 12) and E2E service (design only)

Status: git sync and WebDAV/S3 remote sync are implemented in
`app/src/sync.rs` + `app/src/sync_panel.rs`. The hosted
end-to-end-encrypted (E2E) service in §3 is **design only** — no
server, no client code, no account system exists. This doc records
the decisions so a later wave can build it without re-litigating
them, and so the built parts' limits are stated honestly.

## 1. What shipped

### Git sync

- Opt-in per vault, off by default (`.mindvault/state.json` →
  `sync.git`). Interval timer while the vault is open, plus
  "Sync with git now" / `git-sync-now` command.
- One pass: auto-commit the vault subtree (Wave 6 `git::auto_commit`
  — vault-scoped, excludes `.mindvault/`, refuses during
  conflicts/operations) → `git pull --no-edit` → `git push`. Never
  forced, never rebased, no hard reset anywhere.
- A conflicting pull (or a pre-existing conflict/operation) pauses
  the pass and lists conflicted files in the Sync dialog with
  per-file **Keep mine / Keep theirs / Keep both**. Keep both writes
  the incoming version beside the note as
  `<stem>.conflict-<timestamp><ext>` and keeps mine in place.
  Modify/delete conflicts honour the deleting side instead of
  inventing content. "Complete merge commit" appears once no
  conflicts remain.
- Status in the status bar (idle / syncing / synced HH:MM / error /
  N conflicts), click opens the dialog.

### Remote sync (WebDAV + S3-compatible)

- Opt-in per vault (`sync.remote`): kind (Off/WebDAV/S3), endpoint,
  bucket, region, prefix, username/access-key-id, auto-sync toggle
  + interval. **The secret (WebDAV password / S3 secret key) is
  never in settings** — it is entered in a secure-masked field and
  stored only in the OS keychain (`secrets.rs`,
  `sync:<vault-fingerprint>:<kind>`), read back on a background
  thread at sync time. No keychain → honest error, no plaintext
  fallback.
- Engine: SHA-256 manifest of the vault (excluding `.mindvault/`,
  `.git/`, `.trash/`; >100 MB files and symlinks skipped and
  reported; 50k-file cap refuses rather than truncates). The remote
  holds the files plus `.mindvault-sync-manifest.json`; locally the
  last-synced base manifest lives in
  `.mindvault/sync-base-<target-fingerprint>.json`, making the diff
  **three-way**: one-sided change uploads/downloads, both-sided
  change is a conflict (left untouched on both sides), deletes
  propagate (local deletes move to `.trash/`, never unlink).
  First sync (no base): differing files on both sides conflict —
  neither side can prove it is newer.
- **Dry-run preview** is the same plan object with zero writes:
  upload/download/delete/conflict rows + counts before committing.
- Downloads are atomic (temp + hash-verify against the remote
  manifest + rename); a hash mismatch leaves the local file
  untouched. Remote manifest paths are sanitised (`..`/absolute/
  backslash entries ignored and reported) so a hostile/corrupt
  remote cannot write outside the vault.
- Transport shells out to system `curl` (same decision as
  `web.rs`/`git.rs`: no HTTP client in the lockfile; adding one +
  TLS stack is a dependency decision). Credentials/Authorization go
  in a `0600` curl config file deleted after the request — never in
  argv (`ps`-visible). S3 signing is hand-rolled SigV4 over
  hand-rolled SHA-256/HMAC, verified against FIPS/RFC 4231 vectors
  and an independently computed SigV4 vector; virtual-hosted style
  for `*.amazonaws.com`, path style for S3-compatible stores
  (MinIO/R2/…). WebDAV uses PUT/GET/DELETE/MKCOL with basic auth.

### Known limits of the built parts

- No client-side encryption for WebDAV/S3: the server sees file
  contents and names. That is the Remotely Save parity point; E2E
  is §3.
- No real-time/watch-triggered sync; interval + manual only.
- Remote conflicts are reported, not resolved in-dialog (git
  conflicts are). Resolution today: edit/rename one side, re-sync.
  A keep-mine/theirs/both row for remote conflicts is the obvious
  follow-up, reusing the plan entries.
- Whole-file transfer only (no delta/chunking); the 100 MB cap is
  the guardrail.
- `curl` must be installed (it is on macOS/Windows 10+/most Linux);
  the error says so plainly when it is not.
- S3 multipart upload is not implemented; single PUT per file.

## 2. Why three sync mechanisms

Git, WebDAV/S3 and a hosted E2E service serve different users:
git users already have history/remotes; Remotely Save users have
their own storage; Obsidian Sync users want zero-config. They share
the manifest/three-way-diff/conflict vocabulary, so the E2E client
should reuse the plan/conflict UI rather than invent a second one.

## 3. E2E-encrypted hosted sync — design only

Goal: Obsidian Sync parity — account, vaults sync across devices,
server stores only ciphertext, conflict handling at least as honest
as §1. Non-goals for v1: real-time co-editing (CRDT), sharing/
collaboration, web access to notes.

### 3.1 Threat model

- Server (and anyone who breaches/compels it) learns: account id,
  vault id, object sizes, timestamps, device count. It must not
  learn note contents, file names, folder structure, or the vault
  key.
- A stolen device with an unlocked app is out of scope (same as
  Obsidian). A stolen *locked* device must not yield the vault key:
  key material in the OS keychain, gated by OS login.
- Losing the password + recovery key = losing the vault. This must
  be stated at setup in those words; no server-side reset can exist
  without breaking E2E.

### 3.2 Keys

- Account password → Argon2id (memory-hard; parameters recorded
  server-side per account for future raising) → KEK.
- Per-vault random 256-bit vault key, wrapped (XChaCha20-Poly1305
  or AES-256-GCM — pick one AEAD and use it everywhere; prefer
  XChaCha20-Poly1305 for nonce-misuse headroom) with the KEK;
  wrapped blob stored server-side.
- Recovery key: random 256-bit, shown once as grouped base32,
  wraps the vault key as a second slot. Password change re-wraps
  only; vault-key rotation (device revocation) re-encrypts objects
  lazily with a new key version (objects carry `key_version`).
- Device keys: each device generates an Ed25519 identity for
  signing sync operations (server can reject unsigned/forged
  writes from a stolen session token) and is listed/revocable in
  settings. Session auth itself: short-lived tokens over TLS,
  refresh rotation, revocation list.
- Crypto implementation must be a vetted crate (e.g. RustCrypto
  `chacha20poly1305`/`argon2`), **not** hand-rolled — unlike
  SHA-256/HMAC for SigV4, AEAD/KDF mistakes are silent and fatal.
  This is a deliberate dependency decision for that wave.

### 3.3 Object model

- Every file is an object: `object_id` = HMAC(vault_key, path)
  truncated, so the server cannot enumerate names but identical
  paths map stably. Renames are delete+create at the object layer
  (content-addressed blobs below make that cheap).
- Content is chunked (e.g. 256 KiB–1 MiB, content-defined chunking
  if delta efficiency matters; fixed-size for v1 simplicity),
  each chunk encrypted with a per-chunk nonce derived from
  chunk hash + vault key, stored content-addressed by
  HMAC(vault_key, plaintext chunk). Dedup falls out; the server
  sees only that two objects share a chunk, not what it is.
- The manifest (path → chunk list, hash, size, mtime, tombstones)
  is itself an encrypted object, versioned with a monotonic
  counter + parent hash (a hash chain), so a malicious/rolled-back
  server cannot silently rewind a vault: clients reject a manifest
  whose parent is not the last seen hash, and surface "server
  history diverged" instead of syncing.
- Tombstones for deletes, retained ≥ 90 days, so an offline device
  rejoining later propagates deletes instead of resurrecting files.
  Version history: keep prior manifest versions + chunks for a
  retention window (Obsidian Sync's version history is a headline
  feature); storage quota accounts for it.

### 3.4 Sync protocol

- Client computes local manifest, fetches remote manifest head,
  three-way diffs against last-synced base — exactly the §1 plan
  semantics, including both-sides-changed = conflict, keep
  mine/theirs/both UI, and dry-run preview. One vocabulary, three
  transports.
- Upload missing chunks, then CAS the manifest head
  (compare-and-swap on parent hash); on CAS failure, refetch and
  re-plan (another device synced first) — never force.
- Download: fetch chunks, verify AEAD + plaintext hash before
  writing, atomic rename, `.trash/` for propagated deletes — same
  rules as §1.
- Push notification / long-poll for "manifest head changed" so
  devices sync promptly without polling; interval fallback.
- Bandwidth: chunk-level dedup both directions; resumable uploads
  (chunk PUTs are idempotent by content address).

### 3.5 Server

- Stateless API + object storage (S3-compatible) + a small DB for
  accounts, wrapped keys, device list, manifest heads, quotas.
  The server is deliberately dumb: it cannot decrypt, merge, or
  even list file names.
- Quotas/billing, abuse limits (object size/count, request rate),
  and account deletion that actually deletes objects + wrapped
  keys, with a stated retention window for backups.
- Self-hosting: the same server binary should be runnable by users
  (single binary + S3 bucket), which also keeps the hosted service
  honest. Client accepts a custom server URL like the WebDAV/S3
  endpoint fields.

### 3.6 Client UX

- Setup: create account → set vault password (distinct from account
  password, as Obsidian does) → show recovery key once with a
  confirm-you-saved-it step → first sync shows the dry-run plan.
- Status bar + dialog reuse §1 surfaces; add device list,
  version-history browser, storage usage.
- Mobile companion (Wave 12 worker) is a client of this protocol
  for capture/read; it must implement the same key handling, which
  is why key derivation/wrapping parameters are recorded in the
  wrapped-key blob, not hard-coded per platform.

### 3.7 Open questions for that wave

- AEAD + KDF crate choice and audit posture; Argon2id parameters
  vs unlock latency on mobile.
- Chunking: fixed vs content-defined (delta efficiency vs
  complexity + chunk-boundary leakage).
- Manifest size for 50k-file vaults; sharded manifests by folder
  hash if needed.
- Pricing/quota model, and whether self-hosted is a supported
  product surface or best-effort.
- Migration path: a WebDAV/S3 vault (§1) switching to E2E reuses
  the local manifest as base; remote plaintext objects must be
  explicitly deleted by the user, with a warning that the old
  server saw plaintext.
