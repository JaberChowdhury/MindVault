//! `NotesApp` methods: reading view (Wave 10).
//!
//! The per-tab mode logic lives in `crate::reading`; this module
//! is the host wiring: switching a tab's face (editor form,
//! focus, persistence) and painting the read-only document with
//! Bezel's selectable renderer. While a tab reads, its editor is
//! simply not painted — no caret, no gutter handle, no input
//! handler, no key context — so nothing typed can reach the
//! document. Links still follow (the renderer's own click
//! handling, routed to the vault by `wikilinks::VaultLinks`),
//! embeds transclude, and tables/callouts/math/mermaid paint
//! exactly as the rendered editing faces paint them, minus
//! editing controls.

use super::*;
use crate::reading::{TabView, ViewMode};
use markdown::render::selectable::{self, Pointer};
use std::rc::Rc;

impl NotesApp {
    /// The active tab's view mode (block editor when no note is
    /// open, matching a fresh tab).
    pub(crate) fn active_view_mode(&self) -> ViewMode {
        self.active_open()
            .map(|open| open.view.mode)
            .unwrap_or_default()
    }

    /// A note's view mode, for tab strips and menus.
    pub(super) fn view_mode_of(&self, note: usize) -> ViewMode {
        self.open
            .get(&note)
            .map(|open| open.view.mode)
            .unwrap_or_default()
    }

    /// Switch the active tab to `mode`, write-through persisted
    /// with the layout like every other workspace change.
    pub(super) fn set_view_mode(&mut self, mode: ViewMode, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            return;
        };
        if self.set_view_mode_for(note, mode, cx) {
            self.persist_state(cx);
            cx.notify();
        }
    }

    /// Switch one note's tab to `mode` without persisting (layout
    /// restore applies many tabs, then persists once). The
    /// editor is put in the form the mode needs; entering reading
    /// moves keyboard focus to the read-only surface so the copy
    /// chord and Ctrl/Cmd+E land there, never in the hidden
    /// editor. Returns whether the mode changed.
    pub(super) fn set_view_mode_for(
        &mut self,
        note: usize,
        mode: ViewMode,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(open) = self.open.get_mut(&note) else {
            return false;
        };
        let changed = open.view.set(mode);
        let editor = open.editor.clone();
        // The split pane's duplicate editor of the same note
        // mirrors the mode: one note, one face, both panes.
        let note_id = self.note_id(note);
        let split_editor = match &mut self.split_editor {
            Some((id, alt)) if note_id == Some(*id) => {
                alt.view.set(mode);
                Some(alt.editor.clone())
            }
            _ => None,
        };
        let target = mode.editor_mode();
        editor.update(cx, |editor, cx| editor.set_mode(target, cx));
        if let Some(alt) = split_editor {
            alt.update(cx, |editor, cx| editor.set_mode(target, cx));
        }
        if changed && self.active_note() == Some(note) {
            // Focus follows the face on the next frame (the
            // pending-focus path in `Render`): the editor for an
            // editing face, the reading surface for reading.
            self.pending_focus = self.note_id(note);
        }
        changed
    }

    /// Obsidian's Ctrl/Cmd+E and the book icon: reading <->
    /// editing, returning to the tab's last editing face.
    pub(super) fn toggle_reading(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            return;
        };
        let next = self
            .open
            .get(&note)
            .map(|open| open.view.mode.toggled_reading(open.view.edit_mode));
        if let Some(next) = next {
            self.set_view_mode(next, cx);
        }
    }

    /// The source toggle (Ctrl/Cmd+Shift+E, the code icon):
    /// source <-> the rendered face the tab came from (block
    /// editor or live preview). From reading it lands in source.
    pub(super) fn toggle_source(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            return;
        };
        let next = self
            .open
            .get(&note)
            .map(|open| open.view.mode.toggled_source(open.view.pre_source_mode));
        if let Some(next) = next {
            self.set_view_mode(next, cx);
        }
    }

    /// Cycle block editor -> live preview -> source -> reading
    /// (status-bar chip).
    pub(super) fn cycle_view_mode(&mut self, cx: &mut Context<Self>) {
        let next = self.active_view_mode().cycled();
        self.set_view_mode(next, cx);
    }

    /// Obsidian's Ctrl/Cmd+E while the document holds focus.
    /// The command's global binding cannot win inside the editor
    /// (its context binds Ctrl/Cmd+E to inline code, deeper than
    /// any global chord), and shadowing that binding would break
    /// rebinding — so the app's keystroke interceptor, which
    /// already runs before every binding for hotkey capture,
    /// answers the effective chord here, only when the active
    /// tab's editor or reading surface is the focused element.
    /// Everywhere else (search field, dialogs, sidebars) the
    /// global command binding still applies, and inline code
    /// keeps its chord whenever the reading toggle is rebound
    /// or unbound in Settings -> Hotkeys.
    pub(super) fn reading_keystroke(
        &mut self,
        keystroke: &gpui::Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(command) = crate::commands::command("toggle-reading-view") else {
            return false;
        };
        let Some(chord) = crate::commands::effective_chord(command, &self.hotkey_overrides) else {
            return false;
        };
        if crate::commands::Chord::from_keystroke(keystroke).as_ref() != Some(&chord) {
            return false;
        }
        let Some(open) = self.active_open() else {
            return false;
        };
        let document_focused = open.view.focus.is_focused(window)
            || open.editor.read(cx).focus_handle(cx).is_focused(window);
        if !document_focused {
            return false;
        }
        self.toggle_reading(cx);
        true
    }

    /// The read-only document for a tab in reading view.
    /// `alt_editor` paints the split pane's duplicate (its own
    /// selection/fold state, same note and mode).
    pub(super) fn reading_document(
        &self,
        note: usize,
        open: &OpenNote,
        alt_editor: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let editor = open.editor.read(cx);
        let doc = editor.doc().clone();
        let typography = editor.resolved_typography(cx);
        let font_body = editor.font_family().cloned();
        let base = editor.base().map(Path::to_path_buf);
        let view: TabView = open.view.clone();
        // Find highlights paint in reading too: the same anchors
        // the editor washes, in blocks coordinates (reading keeps
        // the blocks form, so they line up).
        let mut annotations: Vec<(Selection, markdown::Annotation)> = open
            .document
            .read(cx)
            .anchors()
            .iter()
            .filter(|anchor| !anchor.detached())
            .map(|anchor| (anchor.range.clamp(&doc), anchor.state))
            .collect();
        // An outline jump's highlight flash paints in reading too.
        if let Some(flash) = editor.flash() {
            annotations.push((flash.clamp(&doc), markdown::Annotation::Current));
        }
        let scroll = open.scroll.clone();
        let layouts = view.layouts.clone();
        let jump_layouts = layouts.clone();
        let jump_scroll = scroll.clone();
        let toggle_note = note;
        let body = selectable::render_with(
            SharedString::from(format!(
                "reading-{note}-{}",
                if alt_editor { "alt" } else { "main" }
            )),
            &doc,
            &layouts,
            view.selection,
            view.dragging,
            markdown::Editing {
                caption: markdown::Caption::Hidden,
                typography: Some(typography),
                font_body,
                // No checkbox control, no table controls, no
                // fence host: reading paints marks, not controls.
                // (Obsidian lets reading-view checkboxes toggle;
                // here reading is honestly read-only.)
                toggle: None,
                table_controls: false,
                fence: None,
                base: base.as_deref(),
                annotations: &annotations,
                scroll: Some(&scroll),
                indent_guides: self.settings.show_indent_guides,
                callout_folds: &view.callout_folds,
                callout_toggle: Some(Rc::new(move |block, _, cx| {
                    // The app entity is reached through the host
                    // global the wikilink installer set, the same
                    // route embed headers take.
                    if let Some(host) = crate::wikilinks::host(cx) {
                        host.update(cx, |app, cx| {
                            app.toggle_reading_callout(toggle_note, alt_editor, block, cx)
                        })
                        .ok();
                    }
                })),
                jump: Some(Rc::new(move |block, _, _| {
                    // A `#fragment` / footnote click: scroll the
                    // target block to the top of the pane. The
                    // layouts estimate off-screen blocks, so a
                    // far heading lands close and settles as it
                    // is measured.
                    let at = Cursor::new(block, Part::Body, 0);
                    if let Some(top) = jump_layouts.top(at) {
                        let bounds = jump_scroll.bounds();
                        let offset = jump_scroll.offset();
                        let dy = top - bounds.top() - px(theme::layout::LENGTH_16);
                        jump_scroll.set_offset(gpui::point(offset.x, offset.y - dy));
                    }
                })),
                ..markdown::Editing::default()
            },
            window,
            cx,
            move |app: &mut NotesApp, pointer, cx| {
                app.reading_pointer(note, alt_editor, pointer, cx);
            },
        );
        // Focus-on-click + platform copy chord for the selection.
        selectable::surface(&view.focus, &doc, view.selection, cx)
            .w_full()
            .child(body)
            .into_any_element()
    }

    /// [`Self::scroll_reading_to`] as a smooth glide (outline
    /// click), unless reduced motion asks for one step. The
    /// target is recomputed each tick as off-screen heights
    /// settle; a hand scroll mid-glide cancels it.
    pub(crate) fn scroll_reading_to_animated(
        &self,
        note: usize,
        block: usize,
        animate: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open.get(&note) else {
            return;
        };
        if !animate || !open.view.mode.is_reading() {
            self.scroll_reading_to(note, block);
            return;
        }
        let scroll = open.scroll.clone();
        let layouts = open.view.layouts.clone();
        let from = scroll.offset().y;
        let Some(top) = layouts.top(Cursor::new(block, Part::Body, 0)) else {
            return;
        };
        let target = from - (top - scroll.bounds().top() - px(theme::layout::LENGTH_16));
        if (target - from).abs() <= px(theme::layout::LENGTH_8) {
            self.scroll_reading_to(note, block);
            return;
        }
        let duration = std::time::Duration::from_millis(
            (220.0 + f32::from(target - from).abs() * 0.12).clamp(220.0, 600.0) as u64,
        );
        cx.spawn(async move |this, cx| {
            let start = std::time::Instant::now();
            let mut last = from;
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(16))
                    .await;
                let done = this
                    .update(cx, |_, cx| {
                        let offset = scroll.offset();
                        if (offset.y - last).abs() > px(theme::layout::LENGTH_1) {
                            return true; // reader took over
                        }
                        let Some(top) = layouts.top(Cursor::new(block, Part::Body, 0)) else {
                            return true;
                        };
                        let target =
                            offset.y - (top - scroll.bounds().top() - px(theme::layout::LENGTH_16));
                        let t = start.elapsed().as_secs_f32() / duration.as_secs_f32();
                        if t >= 1.0 {
                            scroll.set_offset(gpui::point(offset.x, target));
                            cx.notify();
                            return true;
                        }
                        let eased = 1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3);
                        last = from + (target - from) * eased;
                        scroll.set_offset(gpui::point(offset.x, last));
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
    }

    /// Scroll a reading tab so `block` sits at the top of its
    /// pane (outline / fragment / find jumps). No-op when the
    /// tab is not reading or the block has not been placed yet.
    pub(crate) fn scroll_reading_to(&self, note: usize, block: usize) {
        let Some(open) = self.open.get(&note) else {
            return;
        };
        if !open.view.mode.is_reading() {
            return;
        }
        if let Some(top) = open.view.layouts.top(Cursor::new(block, Part::Body, 0)) {
            let bounds = open.scroll.bounds();
            let offset = open.scroll.offset();
            let dy = top - bounds.top() - px(theme::layout::LENGTH_16);
            open.scroll.set_offset(gpui::point(offset.x, offset.y - dy));
        }
    }

    fn toggle_reading_callout(
        &mut self,
        note: usize,
        alt_editor: bool,
        block: usize,
        cx: &mut Context<Self>,
    ) {
        let note_id = self.note_id(note);
        let source_folded = self
            .open
            .get(&note)
            .and_then(|open| {
                open.editor
                    .read(cx)
                    .doc()
                    .blocks
                    .get(block)
                    .and_then(|b| b.quote.as_ref())
                    .and_then(|quote| quote.alert.as_ref())
                    .and_then(|callout| callout.fold)
            })
            .unwrap_or(false);
        let view = if alt_editor {
            match &mut self.split_editor {
                Some((id, alt)) if note_id == Some(*id) => Some(&mut alt.view),
                _ => None,
            }
        } else {
            self.open.get_mut(&note).map(|open| &mut open.view)
        };
        if let Some(view) = view {
            // No entry follows the source (`[!note]-` folded,
            // `[!note]+` open); the first press flips whichever
            // the source said, which the renderer reports by
            // asking us — so store the negation of the current
            // effective state as far as we know it: an absent
            // entry toggles to folded only when the source was
            // open. The block's own fold state is in the doc;
            // read it rather than guessing.
            let current = view
                .callout_folds
                .get(&block)
                .copied()
                .unwrap_or(source_folded);
            view.callout_folds.insert(block, !current);
            cx.notify();
        }
    }

    /// Pointer selection in reading view: press starts (char /
    /// word / line by click count), drag extends, release ends.
    /// A plain click on a link still follows it — the renderer's
    /// own click handling runs alongside, as in Obsidian.
    fn reading_pointer(
        &mut self,
        note: usize,
        alt_editor: bool,
        pointer: Pointer,
        cx: &mut Context<Self>,
    ) {
        // The document, for word/line units.
        let doc = self
            .open
            .get(&note)
            .map(|open| open.editor.read(cx).doc().clone());
        let note_id = self.note_id(note);
        let view = if alt_editor {
            match &mut self.split_editor {
                Some((id, alt)) if note_id == Some(*id) => Some(&mut alt.view),
                _ => None,
            }
        } else {
            self.open.get_mut(&note).map(|open| &mut open.view)
        };
        let Some(view) = view else {
            return;
        };
        match pointer {
            Pointer::Down(cursor, unit) => {
                let (start, end) = match doc
                    .as_ref()
                    .and_then(|doc| doc.blocks.get(cursor.block))
                    .and_then(|block| block.text_at(cursor.part))
                {
                    Some(text) => {
                        let range = unit.around(&text.text, cursor.offset.min(text.text.len()));
                        (
                            Cursor::new(cursor.block, cursor.part, range.start),
                            Cursor::new(cursor.block, cursor.part, range.end),
                        )
                    }
                    None => (cursor, cursor),
                };
                view.drag_anchor = Some((start, end));
                view.selection = Some(Selection::new(start, end));
                view.dragging = true;
            }
            Pointer::Move(cursor) => {
                if view.dragging {
                    let (start, end) = view.drag_anchor.unwrap_or((cursor, cursor));
                    let (anchor, head) = if cursor < start {
                        (end, cursor)
                    } else {
                        (start, cursor.max(end))
                    };
                    view.selection = Some(Selection::new(anchor, head));
                }
            }
            Pointer::Up => {
                view.dragging = false;
            }
        }
        cx.notify();
    }
}
