# Contributing to MindVault

## The two hardening rules

Read [`context/no-unwrap.md`](context/no-unwrap.md) — it is the full
version. Short version:

1. **No unwrap in production.** Owned crates (`app`, `crates/diff_view`,
   anything new we write) deny `clippy::unwrap_used` / `expect_used` /
   `panic` / `unreachable`. Return `Result`/`Option`, surface errors to
   the user, never silently swallow them. Indexing/slicing counts as a
   panic path. Tests may unwrap. Vendored Bezel crates are pinned by
   `script/unwrap-ratchet` against `script/unwrap-baseline.txt` — counts
   may only decrease; run the script before committing vendored changes.
2. **Every icon-only button has a tooltip** (name + hotkey where bound),
   via Bezel's `ui::tooltip::Tooltip`; in `app`, prefer
   `shell::command_tip(label, "command-id", &overrides)` so the chord
   hint follows rebinding.

## Checks before committing

```sh
script/clippy            # workspace clippy, -D warnings
script/unwrap-ratchet    # vendored panic-path ratchet
cargo test -p markdown-editor
```
