# Vim mode

Settings → Editor → **Vim key bindings** (off by default, written
through immediately; also the "Toggle Vim mode" command). The current
mode shows in the status bar (`-- NORMAL --`, `-- INSERT --`,
`-- VISUAL --`, plus any half-typed command like `2d`), and the caret
is a block in normal/visual mode, a bar in insert mode.

This is an Obsidian-compatible subset mapped onto MindVault's block
editor: a "line" is a block in live preview (a soft-break segment or
a fence line counts as its own line) and a source line in source
mode. The caret is an insertion point in every mode, so `$`/`e` land
just past the last character and `Esc` does not step left.

## Supported

- Modes: normal, insert (`i a A I o O`), visual (`v`, `Esc`/`v` to
  leave, `o` swaps ends)
- Motions: `h j k l`, `w b e`, `0 ^ $`, `gg`, `G`, with counts
  (`3j`, `2w`, `3gg`, `2G`, `2$`); arrows/Home/End/Backspace/Enter
  follow the same grammar in normal/visual mode
- Operators: `dd`, `yy`, `p`, `P`, `x`, and operators over motions
  (`dw`, `d$`, `y2w`, `dj`, `dgg`, `dG`), counts multiplying
  (`2d3d` deletes six lines)
- Visual `d`/`y`/`x`/`p`; yanks and deletes go to the clipboard, and
  `p` with nothing yanked pastes the clipboard (linewise when it
  ends in a newline)
- `u` undo, `Ctrl+R` redo (counts repeat)
- `Esc` (or `Ctrl+[`) returns to normal mode. Menus (slash,
  wikilink, …) and host dialogs (settings, palette, …) keep their
  `Esc` first; a clean normal mode does not consume it at all.
  App chords (`Ctrl+S`, `Ctrl+P`, …) keep working in every mode.

## Not supported

Ex commands (`:`), search (`/ ? n N`), marks, macros, named
registers, text objects (`iw`, `a(`), visual-line/block, `f`/`t`
motions, `.` repeat, insert-mode `Ctrl+W`/`Ctrl+U`, display-line
motion (`j`/`k` move by logical line, so a wrapped paragraph is one
line), and count-repeated insert text (`3i…`). Unknown normal-mode
keys are swallowed rather than typed, as in vim.
