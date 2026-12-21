# RTL / complex-script / IME notes (Wave 8)

Audit and fixes for the roadmap item "RTL / complex script support —
bidi text, IME correctness audit". Branch `muse/wave-8-rtl`.

## What already worked (verified, not assumed)

- **Shaping and bidi reordering are the text system's.** The bezel-gpui
  renderer shapes with cosmic-text (`Shaping::Advanced`, harfrust under
  it): glyphs come back in visual order with logical byte indices,
  Arabic letters join, Hebrew points attach, and Bengali/Devanagari
  conjuncts (ক্ষ, স্ত্রী, क्ष) shape as clusters. Font fallback walks
  system fonts, so Arabic/Hebrew/Bengali render in the body font's
  place without configuration (Noto families on the VM; the screenshot
  is the evidence).
- **IME plumbing exists on every platform** in bezel-gpui-platform:
  Wayland text-input and X11 preedit on Linux, NSTextInputClient on
  macOS, TSF on Windows, composition events on web. Offsets cross the
  boundary in UTF-16 and were already converted both ways, with a test
  for Chinese + emoji.

## What was broken, and the fix

1. **No paragraph direction.** Every block painted from the left, so an
   Arabic paragraph hung from the wrong edge and its trailing
   punctuation landed at the wrong end. Blocks (and table cells in a
   left-aligned column) now auto-direct by first strong character
   (`crates/markdown/src/bidi.rs`, UAX #9 P2/P3) and hang from the
   right when RTL. HTML export writes `dir="rtl"` on RTL blocks and
   `dir="ltr"` on `<pre>`.
2. **Caret/selection/hit geometry read logical order as visual.**
   gpui's `x_for_index` returns the first glyph (visual order) whose
   index is at or past the target; in an RTL run that is the wrong end
   of the line. Selection rects computed `right - left` from it and
   simply did not paint over RTL text; `closest_index_for_x` landed
   clicks on the wrong letter; the IME candidate bounds had negative
   width. `render/text.rs` now answers all of these from shaped glyph
   cells (visual order, cluster ranges, alignment offset), including
   disjoint rects for a selection crossing a direction boundary, and
   alignment offsets gpui paints but does not record (which also fixes
   caret geometry in centre/right-aligned table cells).
3. **Arrow keys were logical.** Left in an Arabic word moved the caret
   right on screen. Left/Right now step visually
   (`bidi::visual_step`, a small UAX #9 subset: strong L/R/AL,
   European and Arabic-Indic numbers, neutrals; no explicit
   embeddings/isolates). Alt-Left/Right swap in an RTL line;
   delete-word keeps the logical reading. Home/End are the row's
   visual edges.
4. **Caret steps were per character.** `Cursor::left/right` stepped one
   `char`, splitting Bengali conjuncts, vowel signs and ZWJ emoji;
   backspace deleted half a cluster. Steps are grapheme clusters now,
   and word motion/double-click use UAX #29 word bounds (a virama is
   not alphanumeric, so the old run-of-alphanumerics rule cut Bengali
   words at every conjunct).
5. **IME composition was never underlined.** The marked range was
   recorded and never painted; preedit read as committed text. It now
   paints as a straight underline (`Annotation::Composing`) in prose
   blocks.
6. **A composition committed by `unmark_text` alone was lost to
   history and autosave.** Only the composing change was ever
   published, so the reported source never gained the text until some
   later edit. Commit now records the pre-composition state as the
   undo step and publishes the edit. The same snapshot fixes undo
   after a normal commit, which used to restore the half-composed
   text. A press, arrow key or undo during composition commits first.
7. **Composition over a selection kept the selected text.** The Linux
   platforms send no replacement range; the preedit inserted beside
   the selection instead of replacing it.

## Honest limits

- **Dual caret.** A boundary between opposite-direction runs has two
  visual homes; with one offset to spend, `visual_step` reads it with
  the following grapheme's affinity and steps over a slot no boundary
  owns. The caret always moves the way the key asked, occasionally by
  two slots at a direction boundary. There is no split caret paint.
- **Explicit bidi controls** (RLE/LRI/isolates) shape correctly in the
  text system, but paragraph direction and visual steps read the first
  strong character and ignore them. RLM/LRM/ALM are honoured.
- **Chrome does not mirror.** List markers, task checkboxes, quote bars,
  callout icons, table column order and the gutter stay on the left;
  only the text inside a block right-aligns. A fully mirrored layout
  is a Wave 11 (UI/UX) decision.
- **Link clicks** resolve through gpui `InteractiveText`, whose
  index-for-position is logical-order; a click on an RTL link can land
  on the wrong link when links are adjacent in a run. Shift-press
  hit-testing (ours) is fixed. The overdraw that re-inks glyphs over a
  selection (ui crate) has the same flaw, so it is skipped over RTL
  text and non-left alignment; the selection rect still paints, the
  glyphs keep their own colour. Gpui's decoration runs (glyph colour,
  underline, strikethrough) also advance in logical order, so over an
  RTL run a link's underline or an inline-code colour can bleed past
  the run; weights and washes are unaffected, and the composition /
  misspelling underlines are painted by our overlay instead where
  that would bite.
- **Composition underline** paints in prose blocks only — not in code
  fences or source mode, where annotations do not paint.
- **Cancelling** a composition that replaced a selection does not
  restore the selected text (undo does, in one step).
- **Vim** `h`/`l` and word motions remain logical and per-character,
  as in vim without `rightleft`; the block caret covers the grapheme
  after the caret, which in RTL is the one to its left.
- **Text fields** (search box, palette, rename) are `ui::TextField`:
  they shape and reorder, but stay left-aligned with logical arrows.
  The editor is the surface this wave fixed.
- **PDF export** (app crate) was out of scope and still lays RTL text
  out left-to-right through its own pipeline.
- **Numbers**: European and Arabic-Indic digits inside RTL text keep
  their internal order and sit where UAX #9 puts them (tested in
  `crates/markdown/tests/bidi.rs`); percentages, dates and phone
  numbers with internal punctuation follow the shaper, not a
  number-specific rule of ours.
