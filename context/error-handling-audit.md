# Error-handling audit (Wave 13)

Roadmap items: **Error handling pass** and **Crash reporting
(opt-in, local-first)**. Base `e834039`, branch `muse/wave-13-errors`.

## Counts

`let _ =` in `app/src`: **233 → 175**. Non-test sites: ~110 → 83,
of which 47 are CLI/MCP stdout/stderr writes (a broken pipe has
nowhere to report to), 6 are the words `let _ =` inside
`diagnostics.rs` doc comments, and the rest are non-IO discards
(unused bindings, `paint` results, entity-update `Option`s, channel
sends to possibly-closed tabs, the attachments registry `Option`).
Test-teardown `remove_dir_all` discards stay: a failed cleanup in a
test must not mask the assertion that mattered.

## What changed

- `app/src/diagnostics.rs` (new): a hand-rolled `tracing`
  subscriber writing to `<config>/mindvault/logs/mindvault.log`
  (rotated at 2 MB to `.log.1`; `MINDVAULT_LOG=debug` opens DEBUG,
  `MINDVAULT_LOG_DIR` overrides the folder). No new dependency —
  `tracing` was already in the workspace lockfile, and
  `tracing-subscriber` was not needed for one file sink.
  `diagnostics::{error,warn,warn_on_err,error_on_err}` are the one
  path for failures; `NotesApp::show_error` is the UI half
  (status bar + log), and every error `set_status` shows is logged.
- Settings: General → Advanced gains **Crash reporting (local
  only)** (off by default, persisted in the global state,
  write-through, takes effect immediately). About → **Diagnostics**
  shows the log-file and crash-log locations with **Open log
  folder…** and **Copy diagnostics** (version, platform, note
  count, opt-in state, log locations, last error, log tail — no
  note names, contents or vault path). Both are in settings search.
- Crash reporting: the panic hook is always installed but writes
  `<config>/mindvault/logs/crash.log` (payload, location, thread,
  backtrace) **only while the opt-in is on**. Nothing is uploaded;
  there is no telemetry code in the module.

## Silent-IO sites fixed (surfaced and/or logged)

- Settings persistence: `save_global`/`save_vault_state` swallowed
  write errors — now logged with the path.
- Rename/move cross-device fallback: a failed `remove_file` of the
  old copy now raises a status-bar error (duplicate note left
  behind must not be silent).
- Plugin install rollback and update-binary rollback: restore
  failures are error-level log entries (user could be left with no
  plugin/binary).
- Obsidian import / hotkey-profile switch: failing to save the
  outgoing profile is surfaced (import is no longer reversible).
- Export: a failed asset copy is error-logged (broken image in the
  published site); pandoc stdin failure logged.
- Best-effort cleanup now logged at warn instead of discarded:
  atomic-save temp file + directory sync, snapshot move/prune/
  gitignore, search-index cache persist, link-preview cache,
  attachment temp copy, PDF temp files, update staging/backup/
  archive cleanup, plugin staging/backup cleanup, media
  probe/kill/wait/recorder paths, terminal PTY write/resize/kill,
  mobile-companion accept/connection/timeouts, publish-preview
  response writes, bundled-font registration.
- `open_with_system` for a note: the attempt is logged (the API
  reports nothing back).

## Tests

`#[test]` in `app/src`: **726 → 745** (+19): diagnostics (append,
rotation, crash format/write, log tail caps, report privacy,
last-error, warn-on-err), save (save-over-directory, empty/large,
recreate after external delete), trash (siblings untouched, error
messages), search (limit, no-match, deleted note leaves results
after resync), backlinks (rename→rewrite→delete lifecycle,
self-link), link rewrite (move into subfolder keeps alias, counts),
vault config (crash opt-in defaults off and round-trips).
