# macOS / Windows QA (Wave 12)

Static audit + targeted fixes. No macOS/Windows machine is
available in this environment, so nothing here claims a runtime
test on those OSes: the evidence is (a) the cfg/code audit below,
(b) `cargo check` for `x86_64-pc-windows-gnu` and
`aarch64-apple-darwin` where the toolchain allows (results at the
bottom), and (c) the existing CI matrix, verified present:
`.github/workflows/ci.yml` job `test` builds + tests the workspace
on `ubuntu-latest`, `macos-latest`, `windows-latest`
(fail-fast off, `--locked`, long-paths enabled on Windows).
Platform answers that used to be open-coded now live in
`app/src/platform.rs`, pure over an injected environment, with
per-OS unit tests that run on any host.

## Bugs found and fixed

| # | Platform | Bug | Fix |
|---|----------|-----|-----|
| 1 | Windows | Home read from `$HOME` only, which Windows GUI processes don't set → global state, crash recovery, CLI last-vault, dialog start dirs silently disabled | `platform::home_dir` (`HOME` → `USERPROFILE` → `HOMEDRIVE`+`HOMEPATH`); config in `%APPDATA%\MindVault` (`platform::config_dir`) |
| 2 | macOS | Titlebar passed `traffic_lights: false`, painting the sidebar toggle under AppKit's traffic lights | `titlebar(..., true, ...)` — 78px inset on macOS, 0 elsewhere, stood down in fullscreen |
| 3 | macOS | App-painted minimize/maximize/close cluster duplicated the native traffic lights top-right (`window_controls()` defaults all-true on macOS) | Caption cluster gated `!cfg!(target_os = "macos")` |
| 4 | macOS | No native menu bar at all (`set_menus` never called) — no Settings/Close discoverability | `commands::install_menus` (macOS only): MindVault/File/View/Window dispatching the same command actions as palette/chords |
| 5 | Windows | Media tool lookup joined the bare name (`ffmpeg` never matches `ffmpeg.exe`) → ffplay/ffprobe/recorder always "not installed" | `platform::exe_candidates` in `media::find_tool` and `export::find_program*` |
| 6 | Windows | Playback pause/resume and recorder stop shell out to `kill -STOP/-CONT/-INT` — no such program/signals on Windows, failed silently | Pause = kill + respawn at recorded offset; recorder stop sends ffmpeg `q` on stdin (stdin now piped); Unix keeps signals |
| 7 | macOS/Windows | Recorder offered only PulseAudio/ALSA ffmpeg inputs (Linux-only) → recording could never start | `platform::recorder_formats`: pulse/alsa (Linux), avfoundation (macOS), dshow (Windows) |
| 8 | Windows | Terminal panel spawned `/bin/sh` (no `$SHELL` on Windows) and cwd fell back to `/` | `platform::shell_from` → PowerShell on Windows (`$SHELL` still wins); cwd falls back to home, then `.` |
| 9 | Windows | Print fallback looked for `xdg-open`/`open` (neither exists; `lp` neither) → print always failed | `cmd /C start "" <pdf>` hands the PDF to its registered viewer |
| 10 | Windows | Pandoc `--resource-path` joined with `:` — corrupts drive-letter paths | `platform::path_list_separator` (`;` on Windows) |
| 11 | Windows | Pandoc-missing hint listed only apt/pacman/brew | Added `winget install pandoc` |

Deliberate non-change: macOS config stays `~/.config/mindvault`
(where existing installs keep state) instead of
`~/Library/Application Support` — moving would orphan state for a
cosmetic gain. Windows has no legacy, so it starts conventional.

## Audit table (verified in code, no change needed)

| Area | Linux | macOS | Windows |
|------|-------|-------|---------|
| Window chrome | Client decorations requested; app paints frame + captions; transparent surface for shadow/corners (`main.rs`, `ui::window::frame`) | Transparent titlebar, native traffic lights at (9,9), inset reserved (fix #2), no duplicate captions (fix #3) | Server decorations, app-painted captions gated by `window_controls()`, drag via `WindowControlArea::Drag` grip (`crates/ui/src/titlebar.rs`) |
| Menus | In-app context menus everywhere; no native bar | Native menu bar (fix #4) + in-app menus | In-app menus; no native bar (expected for this app shape) |
| Dialogs | GPUI `prompt_for_paths`/`prompt_for_new_path` (portal/native per backend) | Same GPUI calls → native panels | Same GPUI calls → native dialogs |
| Open/reveal | `cx.open_url`, `cx.open_with_system`, `cx.reveal_path` (GPUI platform impls) | same | same |
| Paths | Vault-relative keys `/`-joined via components (`explorer_ops::rel_key`), stored paths relativized, config `~/.config/mindvault` | same; config deliberately `~/.config` (see above) | rel keys still `/`-joined (components, not string split); config `%APPDATA%\MindVault` (fix #1); site export rewrites `\`→`/` |
| Keybindings | `primary` = Ctrl | `primary` = Cmd; Cmd+Enter capture submit, Cmd+Option+F replace alias (Cmd+H hides app), chords stored canonically so overrides port across OSes | `primary` = Ctrl; Ctrl+Enter capture |
| External programs | git/curl/pandoc/ffmpeg via PATH; `lp` print | Homebrew dirs probed (`/opt/homebrew/bin`, `/usr/local/bin`) for GUI-PATH gaps | `.exe` candidates (fix #5); curl ships with Windows 10+; templater shell is `cmd /C` |
| Trash/delete | `trash` crate → freedesktop trash | `trash` crate → Finder trash | `trash` crate → Recycle Bin |
| Secrets | keyring → Secret Service | keyring → Keychain | keyring → Credential Manager |
| Watcher/save | `notify` + atomic rename; unix permission bits preserved (`save.rs` cfg) | same | `notify` (ReadDirectoryChangesW); rename-over semantics via `save.rs` |
| Fonts | font-kit + bundled Geist | font-kit (CoreText) + bundled Geist | font-kit (DirectWrite) + bundled Geist |

## Known gaps (not faked)

- No runtime verification on real macOS/Windows hardware in this
  environment; CI matrix is the runtime evidence and must stay
  green. First real-hardware pass should check: traffic-light
  inset vs sidebar toggle, menu bar actions, PowerShell terminal,
  DirectShow device name for recording (`audio=Microphone` is a
  guess at the common default — the failure message lists what was
  tried), and print via `cmd /C start`.
- Windows recorder device enumeration is not implemented.
- No app bundle/installer/signing work here (Wave 14 release).

## Cross-check results (2026-12-22, this VM)

- Linux: `cargo check -p markdown-editor` passes; filtered tests
  (`platform::`, `web_app::`, `commands::`, `export::`) pass.
- Windows: `cargo check -p markdown-editor --target
  x86_64-pc-windows-gnu` did not complete locally. Attempts failed
  in dependency build scripts, never in app code: first missing
  `x86_64-w64-mingw32-windres`/`-gcc` (mingw then installed), then
  `No space left on device` writing compiler temporaries to the
  VM's 512MB `/tmp` (full of other workers' artifacts) while
  compiling tree-sitter-mermaid's parser. A re-run with
  `TMPDIR` on the workspace disk was queued behind other Wave 12
  workers and lost to a runtime restart. The Windows-specific app
  code is small and audited above; the CI `windows-latest` job is
  the gate, and the coordinator should confirm it on merge.
- macOS: `cargo check --target aarch64-apple-darwin` cannot
  complete on this Linux VM — dependency C build scripts
  (rquickjs-sys) need the macOS SDK headers, which are not
  available here (`bits/libc-header-start.h` / `-arch` failures
  with both gcc and a clang `--target=arm64-apple-darwin`
  wrapper). The macOS-specific code paths are therefore covered
  by the static audit + per-OS unit tests above and by the CI
  `macos-latest` job, not by a local cross-check. This includes
  The new `install_menus` is compiled on every platform (only
  called on macOS) so Linux checks type-check its body; its
  runtime behaviour on macOS still needs the CI/hardware pass.
