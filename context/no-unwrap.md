# No-unwrap rule + tooltip rule

Wave 6 hardening. Two rules, both enforced mechanically where possible.

## 1. Production code never panics on data

**Owned crates** — `app` (`markdown-editor`), `crates/diff_view`, and any
new crate we write — deny in their `Cargo.toml` lint table:

```toml
[lints.clippy]
unwrap_used = "deny"
expect_used = "deny"
panic = "deny"
unreachable = "deny"   # clippy::panic does NOT cover unreachable!()
todo = "deny"
unimplemented = "deny"
```

Cargo cannot combine `lints.workspace = true` with per-crate overrides,
so each owned crate spells out the full table (copy `crates/diff_view`'s;
keep it in sync with `app/Cargo.toml`). A new owned crate that inherits
workspace lints instead is **not** covered — the ratchet below also pins
owned crates at zero, but add new crates to its `OWNED` list.

Tests may unwrap/expect/panic: `clippy.toml` sets
`allow-{unwrap,expect,panic,dbg}-in-tests = true`, and test modules carry
`#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]`.
Examples (`app/examples/shot.rs`, `leak_check.rs`) allow `expect_used`
explicitly — they are dev harnesses that should fail loudly, never shipped.

### What to do instead

- Return `Result`/`Option` and propagate with `?`.
- At a UI boundary, turn the error into something the user sees (status
  line, dialog, banner) — never a silent swallow. `let _ =` on a fallible
  write is a bug unless a comment says why dropping it is safe.
- For "cannot happen" states, pick the safe value (`false`, empty,
  no-op) with a comment, not `unreachable!()`. (Wave 6: the one production
  `unreachable!()` in `dataview::compare` became `false`.)
- Indexing/slicing is a panic path too. Prefer `.get()`, iterators, and
  `char_indices`/`find` offsets (boundary-safe by construction). When an
  offset comes from elsewhere, clamp it to a char boundary before slicing
  (see `embeds`, `mcp::read_capped`, and the editor-offset clamp in
  `app.rs`). Loop-bounded indexing (`while i < rows.len() { rows[i] }`,
  DP tables in `diff_view::word_diff`) was audited and is safe; keep the
  bound visibly adjacent to the index.
- `assert!` in production is a panic with extra steps — same rule.
  (Audit 2026-12-21: all `assert!`/`assert_eq!` in `app` are in tests.)

### Vendored Bezel crates: the ratchet

The vendored crates under `crates/` (everything except `diff_view`) still
carry upstream panic paths; rewriting them wholesale would fight every
Bezel sync. Instead `script/unwrap-ratchet` counts production
`.unwrap()` / `.unwrap_err()` / `.expect("…")` / `panic!` / `unreachable!`
/ `todo!` / `unimplemented!` (excluding `#[cfg(test)]` items and
`tests/`/`examples/`/`benches/`; parser-combinator `.expect(Token)` calls
that return `Result` are not counted) and compares against
`script/unwrap-baseline.txt`. **Counts may only decrease.**
`script/unwrap-ratchet --update` lowers the baseline and refuses to raise
it. When you touch vendored code, leave its count the same or lower; when
a sync raises a count, that is a deliberate decision to record in the sync
notes, not a baseline bump to sneak through.

Baseline at Wave 6 (2026-12-21): owned `app` 0, `crates/diff_view` 0;
vendored total **125** — mermaid 64, ui 23, icons 14, canvas 9, editor 6,
markdown 4, agent 2, terminal 2, theme 1, bezel/motion/syntax 0.

### CI wiring (for the CI worker — workflows are yours)

Add one step; no toolchain or network needed (python3 only, ~5s):

```yaml
      - name: No-unwrap ratchet
        run: script/unwrap-ratchet
```

Place it beside the clippy step. Owned-crate enforcement is already the
clippy gate (`script/clippy`, `-D warnings`); the ratchet covers vendored
code and catches a weakened owned-crate lint table.

## 2. Every icon-only button has a tooltip

Name + hotkey where bound. Use Bezel's `ui::tooltip::Tooltip`:

- Plain: `.tooltip(|window, cx| Tooltip::text("Close graph", window, cx))`
- With chord: `Tooltip::with_keystroke(label, chord, window, cx)`, or
  `shell::command_tip(label, "command-id", &self.hotkey_overrides)` in
  `app`, which reads the *effective* chord from the command registry so
  rebinding in Settings → Hotkeys moves the hint with it. Prefer
  `command_tip` whenever the button runs a registered command; hard-coded
  chord text goes stale on rebind.
- Style/delay: one component everywhere (`Tooltip::card` on the theme's
  `popover_surface`, so glass themes tint it like other popovers) and
  GPUI's default 500ms show delay — no per-surface overrides. Do not set
  `.tooltip_show_delay(..)` locally; consistency beats local tuning.

Labelled buttons (text chips in graph/canvas/bases/kanban toolbars, menu
items, settings rows) need no tooltip. Symbol-only buttons (`−`, `+`,
`···`, `Aa`, `.*`) count as icon-only.

### Inventory (2026-12-21, Wave 6)

Before: 62 `.tooltip(` sites in `app/src`; missing on tab close (×2),
workspace-switcher close, help close, settings close + remove-recent-vault,
templates close, terminal tab close, quick-capture close + delete-choice,
find bar (4 icon buttons + 3 toggles), kanban lane-width −/+ and lane
`···` menu. Ribbon/titlebar/sidebar/editor-nav tooltips existed but
without chord hints (quick-capture hard-coded its chord).

After: 77 `.tooltip(` sites (**+15 sites covering 20 previously
unlabelled buttons** — shared closures cover several), all of the above covered; ribbon (18
buttons incl. pinned commands), titlebar toggles, sidebar header,
tab-strip new-note/close-tab, and editor-nav back/forward/local-graph/
source-toggle now show the effective chord via `command_tip`/registry
lookup. Surfaces audited with no icon-only buttons left unlabelled:
ribbon, explorer header, tabs, inspector, graph, canvas, kanban, bases,
terminal, settings, calendar, find/replace, quick capture, templates,
iconize, status bar, caption buttons.

Known remaining (vendored Bezel UI, not app code — fix upstream or in a
Bezel-sync wave, do not fork casually): `crates/ui` multi-select
ellipsis/chevron icon buttons, and any icon-only controls inside vendored
editor/canvas/terminal widgets. Re-audit in Wave 11 (below).

### Wave 11 re-audit checklist (UI/UX wave)

- [ ] Re-run the icon-only audit: every `shell::icon` / `caption_button`
      site and every `div().on_click` whose only child is a glyph has a
      `.tooltip(` within the same builder chain.
- [ ] New surfaces added since Wave 6 (check the roadmap diff) follow
      the rule; symbol-only labels (`+`, `···`) included.
- [ ] Chord hints still come from the registry (`command_tip`), not
      hard-coded strings; rebind a command and confirm its tooltip moves.
- [ ] Glass theme: tooltip card legible over bright/dark/varied
      backgrounds (translucency, blur, border, contrast) — MD flagged
      glass polish for Wave 11 specifically.
- [ ] Delay/placement consistent: no surface sets its own
      `tooltip_show_delay`; tooltips don't clip at window edges
      (ribbon at left edge, caption buttons at right).
- [ ] Vendored `crates/ui` icon-only controls (multi-select etc.) either
      fixed upstream, patched with a sync note, or explicitly waived.
- [ ] Screenshot one tooltip per major surface (ribbon, tab, find bar,
      terminal) in light, dark, and glass.
