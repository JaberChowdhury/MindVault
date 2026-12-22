# Wave 11 — A11Y + MOTION + DIFF/HISTORY UI audit (worker muse/wave-11-a11y)

Base `35b1f5e` (muse/wave-11). UI/UX only. Shots in `wave11-shots/`
(`a11y-before-*`, `diff-before-*`, then `-after-*`).

## Already done before this worker (verified in code, not re-done)

- History load-more: virtualised commit list + "Load older commits"
  (`app/src/app/bases_pane.rs::render_commit_list`, `file_history_page`).
- Restore version: header button → confirm (snapshot first) →
  `restore_history_version` (`app/src/git_panel.rs`).
- Staged/unstaged badge distinction: `M●` staged vs `M○` worktree-only
  (`git_status_label`). Remaining papercut: no legend/tooltip/a11y name
  explaining ●/○ — fixed here.
- Non-git history: explanatory text exists; no CTA button — fixed here.
- Disk-conflict / missing-file banner exists (`conflict_banner`);
  git merge-conflict markers had no banner — fixed here.
- Motion crate: hover fades, pulse loaders and `with_animation` all
  honour gpui `reduce_motion` *if it is ever set* — nothing set it.

## Ranked papercuts

1. **A11y tree is nearly empty for app chrome.** `app/src` has 408
   `on_click` sites and zero `.role(`/`.aria_label(`. Bezel
   `Buttons::button`/`icon_button` (47 app call sites) and
   `Controls::toggle/checkbox/segmented/swatch/picture/select` carry
   no role/name either; only `widgets::Button`, menus, tabs and text
   fields do. A screen reader / `ui::automation` walk sees fields and
   tabs, not the ribbon, settings switches, diff header or commit rows.
2. **Focus order: Tab goes nowhere between controls.** Text fields are
   `tab_stop(true)` and `ui::focus::init` binds Tab/Shift-Tab, but the
   app root never installs `ui::focus::traversal`, so `FocusNext` is
   unhandled. (Editor/canvas claim Tab via `CLAIMS_TAB`, so installing
   traversal is safe.) No focus-visible ring on app buttons either.
3. **Reduced motion unreachable.** No setting, no OS read; caret blink
   (`ui::input::Blink`) ignores it too.
4. **Contrast: faint text ~2:1.** Palettes + `Brand::default` use
   `Ink::APPKIT` (muted 0.50 light = 3.98:1 on white; faint 0.25/0.26
   = 2.09:1 dark, 1.88:1 light). `Ink::ACCESSIBLE` already exists in
   Bezel (muted ≥4.5:1, faint ≥3:1) but nothing ships it.
5. **Diff long lines unreachable** (scenario-audit Wave 11 #3): cells
   are nowrap+ellipsis, no wrap toggle in history or git-diff pane.
6. **Unified diff has no word highlights** (split does).
7. **Git merge conflict: no banner.** Markers render mangled in live
   preview; nothing warns or routes to the Git panel.
8. **Non-git history has no CTA** (text only, sends user hunting).
9. Minor: commit rows / mode chips / load-more are unnamed divs;
   staged badge ●/○ unexplained; caption buttons unnamed.

## Fixes in this branch

- Bezel-first a11y: `Buttons::button` role+name; `segmented`,
  `swatch_picker`, `picture_picker`, `select_trigger` role+name+selected;
  `shell::icon`/`caption_button` role + humanised name from their key/id;
  settings `toggle_switch` role Switch + name + toggled state;
  diff/history header chips, commit rows, load-more named with
  selected state; explorer git badge tooltip + name.
- `ui::focus::traversal` on the app root frame (Tab/Shift-Tab between
  tab stops; editor/canvas still claim Tab).
- Settings → Appearance → Accessibility: **Reduce motion** toggle,
  global write-through, applied live via `motion::AppExt::set_reduced_motion`
  and on startup/restore; caret holds lit under reduced motion.
- Contrast: ship `Ink::ACCESSIBLE` in palettes + Brand default.
- Diff: **Wrap** toggle in history + git-diff headers (persisted
  `diff_wrap`, write-through; wrap drops ellipsis, split blocks pair
  rows without the connector), unified word-diff highlights.
- Git conflict banner (markers or conflicted status) with
  "Open Git panel"; non-git history "Initialise repository" CTA that
  refreshes history after init.

## Deferred (explicit)

- Full keyboard operability of every div-button (408 sites) needs
  per-control FocusHandles — traversal + named tree is the step here;
  ribbon/settings/diff are named but not all tab stops yet.
- OS reduced-motion detection (platform API not in gpui surface used);
  the setting is the control.
- Diff expand-context / prev-next change / search-in-diff /
  whitespace toggle / copy-hash: functional, out of UI-only scope.

## Verification

- BEFORE/AFTER shots (dark, seeded vaults): `wave11-shots/a11y-shell-*`,
  `a11y-settings-*` (Accessibility group appears), `a11y-conflict-*`
  (banner appears), `diff-history-longline-*` (before: split+ellipsis;
  after: unified+wrap+word highlights, Wrap chip), `diff-nongit-history-*`
  (after retaken with a vault truly outside any repo — first seed sat
  inside the worktree, so git saw the parent repo; CTA verified).
- Tests: bezel-ui automation 6/6 (new catalog-controls tree walk),
  diff-view 6/6 (new unified word highlights), bezel-theme 49/49
  (accessible ink floors + shipped-ink assert).
