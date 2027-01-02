//! Find and replace in the active note (Ctrl+F / Ctrl+H, F3 / Shift+F3).
//!
//! The search runs over the note *body* only: frontmatter is split off
//! before the document ever sees the note (see `frontmatter.rs`), so a
//! replace can neither match nor rewrite YAML properties, and the block
//! is rejoined verbatim on save exactly as before.
//!
//! Bezel-first: there is no editor search API, but the pieces are all
//! there — matches paint through `Document::set_source_anchors` with
//! `Annotation::Match` / `Annotation::Current` (the find-hit washes the
//! markdown renderer already defines), jumping selects the anchor's
//! range in the editor (which scrolls it into view), and replacing goes
//! through `Document::apply`, so one replace — and a whole replace-all —
//! is a single undo step. The pure half (matching, replacement
//! expansion, wrap-around stepping) is tested below; the state and bar
//! follow the quick-capture module's shape.

use std::ops::Range;

use editor::{AnchorId, SourceAnchor, SourceEdit};
use gpui::{AnyElement, Context, Entity, Window, actions, prelude::*, px};
use markdown::Annotation;
use theme::Theme;
use ui::icons::glyph;
use ui::input::TextField;
use ui::stack;

use crate::app::NotesApp;

actions!(mindvault_find, [FindNext, FindPrevious, CloseFind]);

/// The find fields' key context, so Enter / Shift+Enter step through
/// matches and Escape closes the bar only while a find field holds the
/// keyboard (the search/property fields' pattern).
pub(crate) const FIND_CONTEXT: &str = "MindVaultFind";

/// How a query is matched. Defaults are Obsidian's: case-insensitive,
/// literal, substring.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FindOptions {
    pub(crate) case_sensitive: bool,
    pub(crate) regex: bool,
    pub(crate) whole_word: bool,
}

/// Compile `query` under `options`; `None` for an empty query (nothing
/// to find, not an error), `Err` with a user-facing message for a bad
/// regular expression.
fn compile(query: &str, options: FindOptions) -> Result<Option<regex::Regex>, String> {
    if query.is_empty() {
        return Ok(None);
    }
    let pattern = if options.regex {
        query.to_string()
    } else {
        regex::escape(query)
    };
    // The regex crate has no look-around, so whole-word is `\b…\b`: exact
    // for word-character queries (the normal case), and a query that
    // starts or ends with punctuation simply needs a word boundary
    // there, which is the same behaviour Obsidian's toggle shows.
    let pattern = if options.whole_word {
        format!(r"\b(?:{pattern})\b")
    } else {
        pattern
    };
    regex::RegexBuilder::new(&pattern)
        .case_insensitive(!options.case_sensitive)
        .multi_line(true)
        .build()
        .map(Some)
        .map_err(|error| format!("Invalid regular expression: {error}"))
}

/// Every non-overlapping match of `query` in `text`, in order, as byte
/// ranges. Zero-width regex matches (`a*`, `^`) are dropped: they have
/// nothing to highlight or replace.
pub(crate) fn find_matches(
    text: &str,
    query: &str,
    options: FindOptions,
) -> Result<Vec<Range<usize>>, String> {
    let Some(regex) = compile(query, options)? else {
        return Ok(Vec::new());
    };
    Ok(regex
        .find_iter(text)
        .map(|found| found.range())
        .filter(|range| !range.is_empty())
        .collect())
}

/// Every match paired with the text that would replace it. In regex
/// mode the replacement expands capture references (`$1`, `${name}`,
/// `$$` for a literal dollar, as the regex crate spells them); in
/// literal mode it is used verbatim, dollars and all.
pub(crate) fn replacements(
    text: &str,
    query: &str,
    replacement: &str,
    options: FindOptions,
) -> Result<Vec<(Range<usize>, String)>, String> {
    let Some(regex) = compile(query, options)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for captures in regex.captures_iter(text) {
        let Some(found) = captures.get(0) else {
            continue;
        };
        if found.range().is_empty() {
            continue;
        }
        let expanded = if options.regex {
            let mut expanded = String::new();
            captures.expand(replacement, &mut expanded);
            expanded
        } else {
            replacement.to_string()
        };
        out.push((found.range(), expanded));
    }
    Ok(out)
}

/// Step `current` by `delta` through `len` matches, wrapping at both
/// ends. `None` (no current match yet) enters at the edge the direction
/// points from.
pub(crate) fn step(current: Option<usize>, len: usize, delta: isize) -> Option<usize> {
    if len == 0 {
        return None;
    }
    let len = len as isize;
    let next = match current {
        None => {
            if delta >= 0 {
                0
            } else {
                len - 1
            }
        }
        Some(at) => (at as isize + delta).rem_euclid(len),
    };
    Some(next as usize)
}

/// The first match starting at or after `offset`, wrapping to the first
/// match when none does — where "current" lands after the text or the
/// query changes under the bar.
pub(crate) fn first_at_or_after(matches: &[Range<usize>], offset: usize) -> Option<usize> {
    if matches.is_empty() {
        return None;
    }
    Some(
        matches
            .iter()
            .position(|range| range.start >= offset)
            .unwrap_or(0),
    )
}

/// Which find field takes the keyboard on the next frame.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FindFocus {
    Query,
    Replacement,
}

/// The find bar's state. One bar, bound to the note it was opened on;
/// it hides while another tab is active and its matches refresh when
/// that note is edited.
pub(crate) struct FindState {
    pub(crate) open: bool,
    pub(crate) replace_open: bool,
    pub(crate) note: Option<usize>,
    pub(crate) query: Entity<TextField>,
    pub(crate) replacement: Entity<TextField>,
    pub(crate) options: FindOptions,
    pub(crate) matches: Vec<Range<usize>>,
    pub(crate) current: Option<usize>,
    pub(crate) error: Option<String>,
    pub(crate) focus_next: Option<FindFocus>,
}

impl FindState {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        let query = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Find in note…")
                .with_key_context(FIND_CONTEXT)
        });
        let replacement = cx.new(|cx| {
            TextField::new(cx)
                .with_placeholder("Replace with…")
                .with_key_context(FIND_CONTEXT)
        });
        Self {
            open: false,
            replace_open: false,
            note: None,
            query,
            replacement,
            options: FindOptions::default(),
            matches: Vec::new(),
            current: None,
            error: None,
            focus_next: None,
        }
    }

    /// The `3/12` counter, or why there is nothing to count.
    fn counter(&self) -> String {
        if self.error.is_some() {
            return "Invalid regex".to_string();
        }
        match (self.current, self.matches.len()) {
            (_, 0) => "No results".to_string(),
            (Some(current), total) => format!("{}/{}", current + 1, total),
            (None, total) => format!("0/{total}"),
        }
    }
}

impl NotesApp {
    pub(crate) fn find_state(&self) -> &FindState {
        &self.find
    }

    /// Open the find bar on the active note (`replace` also opens the
    /// replace row). A non-empty editor selection seeds the query, the
    /// way Obsidian does; otherwise the last query stays. The current
    /// match is the first at or after the caret, and it is selected.
    pub(crate) fn open_find(&mut self, replace: bool, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note first", cx);
            return;
        };
        if self.find.note != Some(note) {
            self.clear_find_anchors(cx);
            self.find.note = Some(note);
            self.find.current = None;
        }
        self.find.open = true;
        if replace {
            self.find.replace_open = true;
        }
        let caret = self.selection_source_range(note, cx);
        if let Some((source, range)) = &caret
            && !range.is_empty()
            && let Some(selected) = source.get(range.clone())
            && !selected.contains('\n')
        {
            let selected = selected.to_string();
            self.find
                .query
                .update(cx, |field, cx| field.set_content(selected, cx));
        }
        let from = caret.map_or(0, |(_, range)| range.start);
        self.refresh_find(from, true, cx);
        self.find.focus_next = Some(if replace {
            FindFocus::Replacement
        } else {
            FindFocus::Query
        });
        cx.notify();
    }

    /// Close the bar and take its highlights off the note.
    pub(crate) fn close_find(&mut self, cx: &mut Context<Self>) {
        if !self.find.open {
            return;
        }
        self.find.open = false;
        self.clear_find_anchors(cx);
        cx.notify();
    }

    pub(crate) fn find_is_open(&self) -> bool {
        self.find.open
    }

    /// F3 / Shift+F3 and the bar's arrows. With the bar closed this
    /// reopens it on the last query, so F3 alone keeps searching.
    pub(crate) fn find_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if !self.find.open || self.find.note != self.active_note() {
            self.open_find(false, cx);
            return;
        }
        let Some(note) = self.find.note else {
            return;
        };
        // Recompute first: the note may have changed since the last
        // refresh (external reload), and stepping over stale ranges
        // would select the wrong words.
        let from = self
            .find
            .current
            .and_then(|current| self.find.matches.get(current))
            .map_or(0, |range| range.start);
        self.refresh_find(from, false, cx);
        self.find.current = step(self.find.current, self.find.matches.len(), delta);
        self.paint_find_anchors(note, cx);
        self.select_current_match(note, cx);
        cx.notify();
    }

    /// Replace the current match and move to the next one. One
    /// `Document::apply`, so one undo step.
    pub(crate) fn replace_current(&mut self, cx: &mut Context<Self>) {
        if self.active_view_mode().is_reading() {
            self.show_notice(
                "Reading view is read-only — switch to editing to replace",
                cx,
            );
            return;
        }
        let Some((note, range, expanded)) = self.current_replacement(cx) else {
            return;
        };
        let after = range.start + expanded.len();
        if !self.apply_find_edits(note, vec![SourceEdit::new(range, expanded)], cx) {
            return;
        }
        self.refresh_find(after, true, cx);
        cx.notify();
    }

    /// Replace every match as a single undo step. Edits go in
    /// back-to-front so each range still names the same text when
    /// `Document::apply` reaches it.
    pub(crate) fn replace_all(&mut self, cx: &mut Context<Self>) {
        if self.active_view_mode().is_reading() {
            self.show_notice(
                "Reading view is read-only — switch to editing to replace",
                cx,
            );
            return;
        }
        let Some(note) = self.find.note else {
            return;
        };
        let Some(open) = self.open.get(&note) else {
            return;
        };
        let source = open.document.read(cx).source();
        let query = self.find.query.read(cx).content().to_string();
        let replacement = self.find.replacement.read(cx).content().to_string();
        let found = match replacements(&source, &query, &replacement, self.find.options) {
            Ok(found) => found,
            Err(error) => {
                self.find.error = Some(error);
                cx.notify();
                return;
            }
        };
        if found.is_empty() {
            self.show_notice("No matches to replace", cx);
            return;
        }
        let count = found.len();
        let edits: Vec<SourceEdit> = found
            .into_iter()
            .rev()
            .map(|(range, text)| SourceEdit::new(range, text))
            .collect();
        if !self.apply_find_edits(note, edits, cx) {
            return;
        }
        self.refresh_find(0, false, cx);
        self.show_notice(
            if count == 1 {
                "Replaced 1 match".to_string()
            } else {
                format!("Replaced {count} matches")
            },
            cx,
        );
        cx.notify();
    }

    /// Flip one of the match toggles and re-run the search.
    pub(crate) fn toggle_find_option(&mut self, option: &str, cx: &mut Context<Self>) {
        match option {
            "case" => self.find.options.case_sensitive = !self.find.options.case_sensitive,
            "regex" => self.find.options.regex = !self.find.options.regex,
            "word" => self.find.options.whole_word = !self.find.options.whole_word,
            _ => return,
        }
        let from = self
            .find
            .current
            .and_then(|current| self.find.matches.get(current))
            .map_or(0, |range| range.start);
        self.refresh_find(from, false, cx);
        cx.notify();
    }

    pub(crate) fn toggle_find_replace_row(&mut self, cx: &mut Context<Self>) {
        self.find.replace_open = !self.find.replace_open;
        cx.notify();
    }

    /// The query field changed: re-run the search from the current
    /// match's position, without yanking the editor selection around
    /// on every keystroke beyond selecting the new current match.
    pub(crate) fn find_query_changed(&mut self, cx: &mut Context<Self>) {
        if !self.find.open {
            return;
        }
        let from = self
            .find
            .current
            .and_then(|current| self.find.matches.get(current))
            .map_or(0, |range| range.start);
        self.refresh_find(from, true, cx);
        cx.notify();
    }

    /// The bound note was edited (typed in, reloaded, replaced):
    /// matches and highlights follow the text, the current match stays
    /// the one nearest where it was.
    pub(crate) fn find_note_edited(&mut self, note: usize, cx: &mut Context<Self>) {
        if !self.find.open || self.find.note != Some(note) {
            return;
        }
        let from = self
            .find
            .current
            .and_then(|current| self.find.matches.get(current))
            .map_or(0, |range| range.start);
        self.refresh_find(from, false, cx);
        cx.notify();
    }

    // ---- internals -----------------------------------------------------

    /// Recompute matches over the note's current body, land `current`
    /// on the first match at or after `from`, repaint the highlights,
    /// and optionally select the current match in the editor.
    fn refresh_find(&mut self, from: usize, select: bool, cx: &mut Context<Self>) {
        let Some(note) = self.find.note else {
            return;
        };
        let Some(open) = self.open.get(&note) else {
            self.find.matches.clear();
            self.find.current = None;
            return;
        };
        let source = open.document.read(cx).source();
        let query = self.find.query.read(cx).content().to_string();
        match find_matches(&source, &query, self.find.options) {
            Ok(matches) => {
                self.find.error = None;
                self.find.current = first_at_or_after(&matches, from);
                self.find.matches = matches;
            }
            Err(error) => {
                self.find.error = Some(error);
                self.find.matches.clear();
                self.find.current = None;
            }
        }
        self.paint_find_anchors(note, cx);
        if select {
            self.select_current_match(note, cx);
        }
    }

    /// Paint every match with the renderer's find washes: `Match` for
    /// the crowd, `Current` for the one the reader is on.
    fn paint_find_anchors(&mut self, note: usize, cx: &mut Context<Self>) {
        let Some(open) = self.open.get(&note) else {
            return;
        };
        let document = open.document.clone();
        let source = document.read(cx).source();
        let anchors: Vec<SourceAnchor> = self
            .find
            .matches
            .iter()
            .enumerate()
            .map(|(index, range)| SourceAnchor {
                id: AnchorId(index as u64),
                range: range.clone(),
                state: if self.find.current == Some(index) {
                    Annotation::Current
                } else {
                    Annotation::Match
                },
                actionable: false,
            })
            .collect();
        document.update(cx, |document, cx| {
            document.set_source_anchors(&source, anchors, cx);
        });
    }

    fn clear_find_anchors(&mut self, cx: &mut Context<Self>) {
        if let Some(note) = self.find.note
            && let Some(open) = self.open.get(&note)
        {
            let document = open.document.clone();
            let source = document.read(cx).source();
            document.update(cx, |document, cx| {
                document.set_source_anchors(&source, Vec::new(), cx);
            });
        }
        self.find.matches.clear();
        self.find.current = None;
        self.find.error = None;
    }

    /// Select the current match in the editor, scrolling it into view.
    /// The anchor the paint step just placed already holds the range in
    /// document coordinates, in either editing mode.
    fn select_current_match(&mut self, note: usize, cx: &mut Context<Self>) {
        let (Some(current), Some(open)) = (self.find.current, self.open.get(&note)) else {
            return;
        };
        let document = open.document.clone();
        let editor = open.editor.clone();
        let range = document
            .read(cx)
            .anchors()
            .get(current)
            .map(|anchor| anchor.range);
        if let Some(range) = range {
            editor.update(cx, |editor, cx| editor.select(range, cx));
            // In reading view the editor is hidden: scroll the
            // read-only surface to the match instead.
            self.scroll_reading_to(note, range.head.block);
        }
    }

    /// The current match and its replacement text, recomputed against
    /// the live body so a stale range can never be replaced.
    fn current_replacement(
        &mut self,
        cx: &mut Context<Self>,
    ) -> Option<(usize, Range<usize>, String)> {
        let note = self.find.note?;
        let open = self.open.get(&note)?;
        let source = open.document.read(cx).source();
        let query = self.find.query.read(cx).content().to_string();
        let replacement = self.find.replacement.read(cx).content().to_string();
        let found = match replacements(&source, &query, &replacement, self.find.options) {
            Ok(found) => found,
            Err(error) => {
                self.find.error = Some(error);
                cx.notify();
                return None;
            }
        };
        // Keep the reader on the same occurrence: the match at the old
        // current position, or the next one after it.
        let from = self
            .find
            .current
            .and_then(|current| self.find.matches.get(current))
            .map_or(0, |range| range.start);
        let ranges: Vec<Range<usize>> = found.iter().map(|(range, _)| range.clone()).collect();
        let index = first_at_or_after(&ranges, from)?;
        self.find.matches = ranges;
        self.find.current = Some(index);
        let (range, expanded) = found.into_iter().nth(index)?;
        Some((note, range, expanded))
    }

    /// Apply replace edits as one undo step; a refusal (the document
    /// moved under us) is reported, never half-applied.
    fn apply_find_edits(
        &mut self,
        note: usize,
        edits: Vec<SourceEdit>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = self.open.get(&note) else {
            return false;
        };
        let document = open.document.clone();
        let revision = document.read(cx).revision();
        let result = document.update(cx, |document, cx| document.apply(revision, &edits, cx));
        match result {
            Ok(()) => true,
            Err(error) => {
                self.show_notice(format!("Replace failed: {error:?}"), cx);
                false
            }
        }
    }

    /// The editor selection as a byte range into the note body, with
    /// the body itself — the insert-template path's offset mapping.
    fn selection_source_range(
        &self,
        note: usize,
        cx: &mut Context<Self>,
    ) -> Option<(String, Range<usize>)> {
        let open = self.open.get(&note)?;
        let selection = open.editor.read(cx).selection();
        match open.editor.read(cx).mode() {
            editor::Mode::Source | editor::Mode::LivePreview => {
                let source = open.document.read(cx).source();
                let (start, end) = (
                    selection.anchor.offset.min(selection.head.offset),
                    selection.anchor.offset.max(selection.head.offset),
                );
                Some((source, start..end))
            }
            editor::Mode::Blocks => {
                let marks = <gpui::App as markdown::AppExt>::marks(cx);
                let (source, offsets) = markdown::serialize_at_many(
                    open.document.read(cx).doc(),
                    &[selection.anchor, selection.head],
                    &marks,
                );
                let end_of_source = source.len();
                let start = offsets.first().copied().flatten().unwrap_or(end_of_source);
                let end = offsets.get(1).copied().flatten().unwrap_or(end_of_source);
                Some((source, start.min(end)..start.max(end)))
            }
        }
    }

    // ---- find-field key actions -----------------------------------------

    pub(crate) fn on_find_next(&mut self, _: &FindNext, _: &mut Window, cx: &mut Context<Self>) {
        self.find_step(1, cx);
    }

    pub(crate) fn on_find_previous(
        &mut self,
        _: &FindPrevious,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.find_step(-1, cx);
    }

    pub(crate) fn on_close_find(&mut self, _: &CloseFind, _: &mut Window, cx: &mut Context<Self>) {
        self.close_find(cx);
    }
}

/// The find bar, between the tab strip and the document: query, counter,
/// match toggles, step arrows, and — when open — the replace row.
pub(crate) fn render_bar(app: &NotesApp, theme: &Theme, cx: &mut Context<NotesApp>) -> AnyElement {
    let state = app.find_state();
    let hover = theme.element_hover;

    let toggle = |id: &'static str,
                  label: &'static str,
                  tip: &'static str,
                  active: bool,
                  option: &'static str,
                  cx: &mut Context<NotesApp>| {
        gpui::div()
            .id(id)
            .flex_none()
            .px(px(theme::layout::space_7()))
            .py(px(theme::layout::space_3()))
            .rounded(px(theme::corner::radius(6.0)))
            .border_1()
            .border_color(if active {
                theme.accent
            } else {
                theme.border_faint
            })
            .bg(if active {
                theme.element_hover
            } else {
                theme.surface_raised
            })
            .text_size(crate::ui_tokens::TEXT_LABEL)
            .text_color(if active { theme.text } else { theme.text_muted })
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .tooltip(move |window, cx| ui::tooltip::Tooltip::text(tip, window, cx))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_find_option(option, cx)))
            .child(label)
    };

    let icon_button = |id: &'static str,
                       icon: &'static [u8],
                       tip: &'static str,
                       keystroke: Option<&'static str>,
                       cx: &mut Context<NotesApp>,
                       on_click: fn(&mut NotesApp, &mut Context<NotesApp>)| {
        gpui::div()
            .id(id)
            .flex_none()
            .p(px(theme::layout::space_5()))
            .rounded(px(theme::corner::radius(6.0)))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .tooltip(move |window, cx| match keystroke {
                Some(key) => ui::tooltip::Tooltip::with_keystroke(tip, key, window, cx),
                None => ui::tooltip::Tooltip::text(tip, window, cx),
            })
            .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
            .child(
                ui::icons::icon(icon)
                    .size(crate::ui_tokens::icon_14())
                    .text_color(theme.text_muted),
            )
    };

    let mut bar = stack::column()
        .flex_none()
        .w_full()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_12()))
        .py(px(theme::layout::space_8()))
        .bg(theme.sidebar_bg())
        .border_b_1()
        .border_color(theme.border_faint)
        .child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(
                    ui::icons::icon(glyph::Search)
                        .size(crate::ui_tokens::icon_15())
                        .text_color(theme.text_muted),
                )
                .child(gpui::div().flex_1().min_w_0().child(state.query.clone()))
                .child(
                    gpui::div()
                        .flex_none()
                        .text_size(crate::ui_tokens::TEXT_SMALL)
                        .text_color(if state.error.is_some() {
                            theme.danger
                        } else {
                            theme.text_muted
                        })
                        .child(state.counter()),
                )
                .child(toggle(
                    "find-toggle-case",
                    "Aa",
                    "Match case",
                    state.options.case_sensitive,
                    "case",
                    cx,
                ))
                .child(toggle(
                    "find-toggle-regex",
                    ".*",
                    "Regular expression",
                    state.options.regex,
                    "regex",
                    cx,
                ))
                .child(toggle(
                    "find-toggle-word",
                    "Word",
                    "Whole word",
                    state.options.whole_word,
                    "word",
                    cx,
                ))
                .child(icon_button(
                    "find-previous",
                    glyph::ChevronUp,
                    "Previous match",
                    Some("Shift+F3"),
                    cx,
                    |this, cx| this.find_step(-1, cx),
                ))
                .child(icon_button(
                    "find-next",
                    glyph::ChevronDown,
                    "Next match",
                    Some("F3"),
                    cx,
                    |this, cx| this.find_step(1, cx),
                ))
                .child(icon_button(
                    "find-toggle-replace",
                    glyph::Replace,
                    "Toggle replace",
                    None,
                    cx,
                    |this, cx| this.toggle_find_replace_row(cx),
                ))
                .child(icon_button(
                    "find-close",
                    glyph::X,
                    "Close find",
                    Some("Esc"),
                    cx,
                    |this, cx| this.close_find(cx),
                )),
        );

    if state.replace_open {
        let button = |id: &'static str,
                      label: &'static str,
                      cx: &mut Context<NotesApp>,
                      on_click: fn(&mut NotesApp, &mut Context<NotesApp>)| {
            gpui::div()
                .id(id)
                .flex_none()
                .px(px(theme::layout::space_10()))
                .py(px(theme::layout::space_5()))
                .rounded(px(theme::corner::radius(8.0)))
                .bg(theme.surface_raised)
                .border_1()
                .border_color(theme.border_faint)
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(theme.text_muted)
                .cursor_pointer()
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
                .child(label)
        };
        bar = bar.child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .child(gpui::div().w(px(theme::layout::WIDTH_15)).flex_none())
                .child(
                    gpui::div()
                        .flex_1()
                        .min_w_0()
                        .child(state.replacement.clone()),
                )
                .child(button("find-replace-one", "Replace", cx, |this, cx| {
                    this.replace_current(cx)
                }))
                .child(button("find-replace-all", "Replace all", cx, |this, cx| {
                    this.replace_all(cx)
                })),
        );
        if let Some(error) = &state.error {
            bar = bar.child(
                gpui::div()
                    .pl(px(theme::layout::space_23()))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.danger)
                    .child(error.clone()),
            );
        }
    }

    bar.into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn options(case: bool, regex: bool, word: bool) -> FindOptions {
        FindOptions {
            case_sensitive: case,
            regex,
            whole_word: word,
        }
    }

    #[test]
    fn literal_search_is_case_insensitive_by_default() {
        let text = "Cat cat CAT scatter";
        assert_eq!(
            find_matches(text, "cat", options(false, false, false)).unwrap(),
            vec![0..3, 4..7, 8..11, 13..16]
        );
        assert_eq!(
            find_matches(text, "cat", options(true, false, false)).unwrap(),
            vec![4..7, 13..16]
        );
    }

    #[test]
    fn whole_word_excludes_substrings() {
        let text = "cat scatter cat.";
        assert_eq!(
            find_matches(text, "cat", options(false, false, true)).unwrap(),
            vec![0..3, 12..15]
        );
    }

    #[test]
    fn literal_query_is_not_a_regex() {
        assert_eq!(
            find_matches("a.c abc", "a.c", options(false, false, false)).unwrap(),
            vec![0..3]
        );
        assert_eq!(
            find_matches("a.c abc", "a.c", options(false, true, false)).unwrap(),
            vec![0..3, 4..7]
        );
    }

    #[test]
    fn regex_anchors_and_zero_width_matches() {
        assert_eq!(
            find_matches("one\ntwo\none", "^one", options(false, true, false)).unwrap(),
            vec![0..3, 8..11]
        );
        // `x*` matches empty everywhere; only the real run counts.
        assert_eq!(
            find_matches("abxxc", "x*", options(false, true, false)).unwrap(),
            vec![2..4]
        );
        assert!(find_matches("text", "(", options(false, true, false)).is_err());
        assert_eq!(
            find_matches("text", "", options(false, true, false)).unwrap(),
            Vec::<Range<usize>>::new()
        );
    }

    #[test]
    fn unicode_matches_are_byte_ranges() {
        let text = "café CAFÉ";
        assert_eq!(
            find_matches(text, "café", options(false, false, false)).unwrap(),
            vec![0..5, 6..11]
        );
    }

    #[test]
    fn regex_replacement_expands_captures() {
        let found = replacements(
            "2026-12-21 and 2027-01-01",
            r"(\d{4})-(\d{2})-(\d{2})",
            "$3/$2/$1",
            options(false, true, false),
        )
        .unwrap();
        assert_eq!(
            found,
            vec![
                (0..10, "21/12/2026".to_string()),
                (15..25, "01/01/2027".to_string())
            ]
        );
    }

    #[test]
    fn literal_replacement_is_verbatim() {
        let found =
            replacements("price price", "price", "$5", options(false, false, false)).unwrap();
        assert_eq!(
            found,
            vec![(0..5, "$5".to_string()), (6..11, "$5".to_string())]
        );
    }

    #[test]
    fn stepping_wraps_and_enters_from_the_edge() {
        assert_eq!(step(None, 3, 1), Some(0));
        assert_eq!(step(None, 3, -1), Some(2));
        assert_eq!(step(Some(2), 3, 1), Some(0));
        assert_eq!(step(Some(0), 3, -1), Some(2));
        assert_eq!(step(Some(0), 0, 1), None);
    }

    #[test]
    fn current_lands_at_or_after_the_caret() {
        let matches = vec![2..4, 10..12, 20..22];
        assert_eq!(first_at_or_after(&matches, 0), Some(0));
        assert_eq!(first_at_or_after(&matches, 3), Some(1));
        assert_eq!(first_at_or_after(&matches, 20), Some(2));
        assert_eq!(first_at_or_after(&matches, 21), Some(0));
        assert_eq!(first_at_or_after(&[], 0), None);
    }

    /// The frontmatter guarantee, end to end over the pure halves: the
    /// search sees the body `split` returns, so replacing every match
    /// and rejoining leaves the YAML block byte-for-byte intact even
    /// when the query appears in it.
    #[test]
    fn replace_all_never_touches_frontmatter() {
        let source = "---\ntitle: cat\ntags: [cat]\n---\nThe cat sat. Cat!\n";
        let (frontmatter, body) = crate::frontmatter::split(source);
        let found = replacements(&body, "cat", "dog", options(false, false, false)).unwrap();
        assert_eq!(found.len(), 2);
        let mut edited = body;
        for (range, text) in found.into_iter().rev() {
            edited.replace_range(range, &text);
        }
        assert_eq!(
            crate::frontmatter::join(frontmatter.as_deref(), &edited),
            "---\ntitle: cat\ntags: [cat]\n---\nThe dog sat. dog!\n"
        );
    }
}
