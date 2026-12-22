# Git-native vault (Wave 13)

MindVault treats the vault's git repository as a first-class surface,
not an export target. Backend is the **git CLI** (`app/src/git.rs`) —
see that module's docs for why not libgit2 (user config, credential
helpers, hooks and signing keep working; porcelain `-z` is stable).
Every call is non-interactive and runs on a background thread; nothing
ever force-pushes, hard-resets, or cleans.

## Surfaces

- **Git panel** (left sidebar, ribbon / `show-git-panel`): branch
  switcher (Bezel combobox) + create branch, ahead/behind, pull/push
  (never forced, git's error verbatim), conflicted/staged/unstaged/
  untracked lists (virtualised) with stage/unstage/discard-with-confirm,
  per-file working diff (split/unified, capped with notice), merge/
  rebase state with abort, init-repo for non-git vaults.
- **Commit from the app** (`git-commit`): message field plus a scope
  toggle — *Staged only* (the index, as `git commit` does) or *All
  vault changes* (stages modified/deleted/untracked vault files first,
  then commits the vault subtree; files outside the vault and
  `.mindvault/` state are never included; refuses during conflicts or
  an in-progress operation).
- **Branch switcher dirty guard**: switching with uncommitted vault
  changes asks first — *Stash & switch* (stash, then switch; a failed
  switch leaves the stash on the stack and says so), *Switch anyway*,
  or Cancel (the combobox snaps back to the current branch).
- **Stash** (panel section + `git-stash` command): push tracked +
  untracked vault changes with an optional message (vault subtree
  only, `.mindvault/` excluded), list with selector/message/date,
  pop, apply (keep on stack), drop (confirm first). Only validated
  `stash@{n}` selectors are ever passed back to git. A pop conflict
  surfaces git's message and the conflicted files in the panel; git
  keeps the stash in that case.
- **Version history** (per note): three faces, one pane.
  - *Diff*: per-commit split/unified diff, load-older paging,
    restore-with-confirm (current text snapshotted to File recovery
    first, restored text lands as unsaved changes).
  - *Time machine* (`git-time-machine`): scrub slider (oldest →
    newest) plus Older/Newer stepping over the loaded commits, with
    a read-only preview of the note exactly as it was at the selected
    commit (display-capped; restore re-reads the full version, so a
    capped preview can never truncate a restore). Scrubbing selects
    through the normal commit-selection path, so at most one git read
    per commit step.
  - *Blame* (`git-blame`): `git blame --porcelain`, author/date/hash
    gutter repeated only when the commit changes, uncommitted lines
    labelled honestly, virtualised (capped at 20k lines with a
    truncation note), click a line to jump to that commit's diff
    (older-than-loaded commits say so instead of pretending).
- **Auto-commit snapshots** (Settings → General, per vault, **off by
  default**): Off / On save (30s debounce, so a burst of autosaves is
  one commit) / Interval (1–1440 min). Vault subtree only, never
  pushes, pauses with a notice during conflicts/operations. The panel
  footer shows the current mode. Settings write through immediately.

## Safety rules

- Discard, abort, stash-drop and history-restore always confirm.
- Stash push and commit-all never touch files outside the vault.
- Pull/push are never forced; branch switches never silently carry
  dirty changes.
- A vault the user never opted in is never auto-committed.

## Screenshots

`SHOT_GIT=panel|commit|time-machine|blame` with the headless `shot`
example against a seeded git vault (real snapshot/history/blame from
disk; nothing is committed or stashed by the shot). Wave 13 shots in
`wave13-shots/` (`git-panel.png`, `git-commit.png`,
`git-time-machine.png`, `git-blame.png`).

## Tests

`app/src/git.rs` tests run against real temp repositories: stage/
unstage/commit/branch/discard/auto-commit round trip, history paging,
stash push/pop/list/drop, commit-all scope (incl. clean/staged-empty
refusals), blame attribution across authors + uncommitted lines, and
the dirty branch-switch failure the guard exists for (stash-first
then switch succeeds).
