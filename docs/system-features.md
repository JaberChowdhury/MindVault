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
- **Global hotkey:** on Wayland, MindVault registers
  Ctrl+Shift+Space through the XDG **GlobalShortcuts portal**
  (the compositor owns the binding and may show a confirm/rebind
  dialog; GNOME 45+ and KDE Plasma 6 implement it). Pressing it
  opens the capture modal from any app. Where the portal is
  missing (wlroots compositors, X11, Windows, macOS) MindVault
  says so in the log and the fallback stands: bind
  `mindvault capture --inbox "…"` in your OS/window-manager
  shortcut settings — that works everywhere.

## Voice to text

Speak in English or বাংলা and your words land in the note.

- Optional: nothing is bundled. The first time you use a
  language, its model downloads once (English ~31 MiB,
  বাংলা ~34 MiB, plus a shared ~2 MiB voice-detection model),
  is verified against a pinned SHA-256, and is kept in the
  per-user cache for every vault. Delete it any time from the
  same screen.
- Recognition runs on your device (tinyasr, Apache-2.0,
  vendored in `crates/tinyasr`); audio never leaves the
  computer and it works offline after the one download.
- Record from the microphone or import an audio file
  (`.wav` directly; other formats convert through `ffmpeg`
  when present). The transcript inserts at the caret as a
  `## Voice note …` heading with the audio embedded.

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
