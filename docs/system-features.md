# System features: global capture, voice-to-text, backup health

Three optional built-in plugins (on by default; turn off in
Settings → Core plugins — off refuses their commands and stops
scheduled backups). Logic lives in pure crates
(`crates/feat-capture`, `crates/feat-voice`, `crates/feat-backup`);
no new external dependencies were added.

## Global quick capture

- In-app: **Global capture to inbox** command (Ctrl+Shift+I) opens
  a mini modal; **Triage inbox** lists untriaged entries and moves
  them to today's daily note or `Notes.md`. Same UI is embedded
  in Settings → Core plugins → Quick capture.
- CLI: `mindvault capture --inbox "text" [--source name]` appends
  a timestamped entry to `Inbox.md`;
  `mindvault capture --list` prints untriaged entries.
  (Plain `mindvault capture "text"` still appends to today's
  daily note, as before.)
- Entry format: `- [ ] <!-- mv-capture ts=… source=cli --> text`
  with indented continuation lines. Ticking/deleting a line by
  hand also triages it.
- **Global hotkey limit (honest):** MindVault does not grab a
  global key itself. The `global-hotkey` crate cannot work on
  Wayland (global key grabbing is disallowed by design) and
  would add a platform dependency tree for X11/Windows/macOS
  only. Bind `mindvault capture --inbox "…"` (or a small script
  prompting for text) in your OS/window-manager shortcut
  settings instead — that works everywhere, including Wayland.

## Voice to text

- Detects a system engine: `whisper-cli`/`whisper.cpp`
  (whisper.cpp) or `whisper` (OpenAI), plus `ggml-*.bin` models
  in `<vault>/.mindvault/models` or `~/.cache/whisper.cpp`.
- No model is bundled. The modal offers whisper tiny.en
  (77,704,715 bytes) from the official whisper.cpp Hugging Face
  repo at a pinned revision; the exact size, URL and SHA-256 are
  shown and a second confirming click is required before
  downloading (via system `curl`), and the file is verified
  against the pinned SHA-256 before installing. You can also
  drop your own `ggml-*.bin` into the models folder.
- Recording uses system tools (`arecord`/`parecord`/`ffmpeg`,
  the existing audio recorder) or an imported audio file.
  `cpal` was evaluated and rejected: native ALSA/CoreAudio/WASAPI
  dependency tree for what the system tools already do.
- Transcripts insert at the caret as a `## Voice note …` heading
  with the audio embedded (`![[attachments/…]]`; imported audio
  is copied into the vault).

## Backup health

- Zip of the whole vault excluding `.mindvault/cache` and any
  `target/`, with `.mindvault-backup-manifest.txt` inside
  (per-file SHA-256 + size). Plain `.zip` any tool can open.
- Settings (Settings → Core plugins → Backup health, or the
  **Backup health** command): destination folder, retention
  (keep newest N), schedule interval in hours (checked on vault
  open), encryption toggle, **Back up now**, and **Verify
  latest (restore-test)** — integrity + manifest hashes, read
  only. Status shows last backup and next due. Success/failure
  arrive as toasts.
- Retention only deletes `mindvault-backup-*` archives inside
  the destination folder — never vault data.
- **Encryption:** optional password container (`.mvbackup`):
  PBKDF2-HMAC-SHA256 (200k) → HKDF → ChaCha20 +
  encrypt-then-MAC HMAC-SHA256, using primitives already in the
  workspace (vault-sync). `age` and zip-AES were evaluated and
  rejected for adding fresh dependency trees. Trade-offs,
  stated plainly: an encrypted backup needs MindVault to
  decrypt (it is not an age/zip file), and because the password
  is never stored, scheduled backups cannot run unattended
  while encryption is on — MindVault reminds you instead.
