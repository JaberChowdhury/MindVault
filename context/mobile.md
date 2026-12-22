# Mobile companion — decision and limits (Wave 12)

## Decision: PWA companion, not a native app

MindVault does **not** ship a native iOS/Android app in Wave 12, and
nothing in the UI or docs should claim it does. What ships is a
mobile companion PWA served by the desktop/CLI over the LAN:

```
mindvault mobile [--port 8787] [--bind 0.0.0.0] [--token <t>]
# open the printed http://<computer>:8787/?token=… on the phone,
# then "Add to Home Screen" to install it.
```

Read/search notes, read one note, capture a new note into `Inbox/`.
That is the honest MVP: the read/capture companion the roadmap asks
for ("at minimum a read/capture companion"), without pretending a
native app exists.

## Why not native GPUI mobile (verified 2026-12-22)

- **Upstream GPUI** (now standalone, `zed-industries/gpui`, 0.3.0):
  macOS/Windows/Linux/FreeBSD + WebAssembly are supported; **iOS is
  experimental** (new `gpui_ios` backend, "expect missing features
  and rough edges" — Zed's November 2026 GPUI post); **there is no
  Android backend** in the published platform list.
- **Third-party `gpui-mobile`** (itsbalamurali; also published as
  `gpui-pre-mobile` 0.1.0) does implement iOS (Metal/CoreText) and
  Android arm64 (Vulkan/GL via wgpu) platform layers — but it is
  explicitly experimental (incomplete IME composition, accessibility
  and lifecycle hooks), requires Rust 1.100+ and the crates.io GPUI
  0.3 / `gpui-pre` 0.3.4 line, plus macOS+Xcode for iOS and
  Android SDK/NDK + cargo-ndk for Android.
- **MindVault builds on the vendored Bezel GPUI fork**, not crates.io
  GPUI 0.3. Adopting either mobile path means first migrating the
  whole app off the Bezel fork (the P3 "GPUI Kit migration spike" in
  the extensions research) and then building/maintaining two mobile
  shells, touch/IME/accessibility work, app-store distribution, and
  a real sync story. That is a multi-wave program, not a Wave 12
  worker task, and none of it is verifiable on this VM (no Xcode, no
  Android SDK, no devices).
- GPUI's WebAssembly backend does not rescue this either: it renders
  the desktop UI in a browser tab, with no vault filesystem access —
  a phone browser still needs a server holding the vault, which is
  exactly what the PWA companion is, with a phone-shaped UI.

Revisit native when: (a) the app is on upstream GPUI ≥0.3, (b) the
iOS backend leaves experimental and an Android backend exists (or
`gpui-mobile` matures on the same GPUI line), and (c) sync exists so
a phone copy of the vault means something offline.

## How it works

- `app/src/mobile.rs` — std-only HTTP server (no new dependencies),
  thread per connection, header/body caps, read/write timeouts.
- `mindvault mobile` CLI command (`app/src/cli.rs`); the desktop app
  does not embed the server yet (run the CLI alongside it).
- Routes: `GET /` PWA shell, `/manifest.webmanifest`, `/sw.js`,
  `/icon.svg` (public, no vault data); `GET /api/notes?q=`,
  `GET /api/note?path=`, `POST /api/capture` (token required).
- Auth: pairing token (random 128-bit per run unless `--token`),
  `Authorization: Bearer` or `?token=`, constant-time compare. The
  PWA stores it in `localStorage` after first open and strips it
  from the URL.
- Capture writes `Inbox/<slug>-<timestamp>.md` (frontmatter
  `captured:`/`source: mobile`) via `save::atomic_write`, never
  overwriting. **Sync = the vault files**: the desktop app's
  existing watcher sees the new file like any external edit and
  indexes/shows it. There is no cloud, account, or offline queue.
- Note reads are confined to vault-relative `.md` paths;
  `..`/absolute/symlink escapes are refused. Search/list rebuild
  the `VaultIndex` per request, so captures and desktop edits show
  immediately (fine at LAN-companion scale; a shared long-lived
  index is future work if vaults get huge).

## Limits (stated, not hidden)

- **Plain HTTP.** Token + notes cross the LAN unencrypted. Own
  Wi-Fi or Tailscale only; never port-forward. TLS (self-signed or
  via a reverse proxy) is future work — note browsers also require
  a secure context for full PWA install on some platforms, so
  "Add to Home Screen" may create a shortcut rather than a fully
  installed app over plain HTTP. The UI works either way.
- Computer must be awake and `mindvault mobile` running; no
  offline access to notes (service worker caches only the shell,
  never API data, so it cannot show stale notes).
- Read + capture only: no editing existing notes, no delete/rename,
  no attachments, no graph/canvas/bases, markdown shown as plain
  text in the reader.
- Single token = single user; anyone with the token + LAN access
  can read the whole vault and capture. Rotate by restarting.
- List/search capped at 200 results; capture body capped at 256 KiB.

## Verification

- Unit/integration tests in `app/src/mobile.rs`: public shell leaks
  no vault data, API 401 without/with wrong token, list/search/read,
  path-escape refusal, capture → `Inbox/` file → fresh index finds
  it (the watcher/index pickup path), empty capture rejected.
- Screenshot: `wave12-shots/mobile.png` is a seeded render of the
  PWA list view at phone size (no browser/device on the VM; the
  HTML itself is served by the tests above).

## Re-scope recommendation (Wave 14, not ticked)

Native mobile + the GPUI Kit migration spike stay **open and
un-ticked**; Wave 14 re-scopes rather than attempts them:

- **Do not start native mobile on the Bezel fork.** The verified
  blockers above (no Android backend upstream, iOS experimental,
  `gpui-mobile` on a different GPUI line) have not changed. The PWA
  companion remains the shipped mobile story.
- **Sequence if/when revisited:** (1) GPUI Kit spike first — compile
  the app against official gpui 0.3 + gpui-component/base/shell in a
  throwaway branch and measure breakage (est. M, 1–2 weeks); only
  proceed if Bezel stalls or AccessKit blocks release, per the
  Wave 6 decision. (2) If the spike passes, a mobile shell is its
  own multi-wave program: touch/IME/accessibility, lifecycle,
  store distribution, and a sync story that makes a phone copy
  meaningful offline. (3) Until then, invest in the PWA companion
  (offline capture queue, search) — days, not waves.
- **Trigger to reopen:** upstream GPUI ships a non-experimental iOS
  backend *and* an Android backend on the same line MindVault
  builds on, or MD explicitly prioritises native mobile over
  desktop parity.
