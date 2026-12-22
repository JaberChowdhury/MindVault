//! `NotesApp` methods: the Wave 10 visual surfaces — slides,
//! mind map and chart insertion. The surfaces themselves live in
//! `slides.rs` / `mindmap_view.rs` / `chart.rs`; this is the host
//! half that owns their state on the app, like `graph_kanban.rs`.

use super::*;

impl NotesApp {
    // ---- shared ----------------------------------------------------

    pub(crate) fn visual_settings(&self) -> &crate::visual::VisualSettings {
        &self.visual_settings
    }

    /// The active note's (title, frontmatter, body, folder) — what
    /// slides and the mind map are built from. The body is the live
    /// buffer: `note.source` is kept in sync on every edit.
    fn active_visual_source(
        &self,
    ) -> Option<(usize, String, Option<String>, String, Option<PathBuf>)> {
        let note = self.active_note()?;
        let entry = self.notes.get(note)?;
        Some((
            note,
            entry.title.clone(),
            entry.frontmatter.clone(),
            entry.source.clone(),
            entry
                .path
                .as_ref()
                .and_then(|path| path.parent().map(PathBuf::from)),
        ))
    }

    // ---- slides ------------------------------------------------------

    pub(crate) fn slides_state(&self) -> Option<&crate::slides::SlidesState> {
        self.slides.as_ref()
    }

    /// Start presenting the active note (Obsidian: "Start
    /// presentation"). Speaker view follows the frontmatter option,
    /// then the persisted per-vault preference.
    pub(crate) fn slides_start(&mut self, cx: &mut Context<Self>) {
        let Some((_, title, frontmatter, body, base_dir)) = self.active_visual_source() else {
            self.show_notice("Open a note to present it as slides", cx);
            return;
        };
        let deck = crate::slides::parse_deck(frontmatter.as_deref(), &body, &title);
        let speaker = deck.options.speaker || self.visual_settings.slides_speaker;
        self.slides = Some(crate::slides::SlidesState::new(
            title, deck, speaker, base_dir, cx,
        ));
        self.mindmap = None;
        cx.notify();
    }

    pub(crate) fn slides_close(&mut self, cx: &mut Context<Self>) {
        if self.slides.take().is_some() {
            // Hand the keyboard back to the editor.
            if let Some(note) = self.active_note() {
                self.pending_focus = self.note_id(note);
            }
            cx.notify();
        }
    }

    pub(crate) fn slides_step(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.slides {
            state.step(delta);
            cx.notify();
        }
    }

    pub(crate) fn slides_goto(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.slides {
            state.current = index.min(state.deck.slides.len().saturating_sub(1));
            state.overview = false;
            cx.notify();
        }
    }

    pub(crate) fn slides_last(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.slides {
            state.current = state.deck.slides.len().saturating_sub(1);
            state.overview = false;
            cx.notify();
        }
    }

    pub(crate) fn slides_toggle_speaker(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.slides {
            state.speaker = !state.speaker;
            state.overview = false;
            // The preference writes through immediately.
            self.visual_settings.slides_speaker = state.speaker;
            self.persist_state(cx);
            cx.notify();
        }
    }

    pub(crate) fn slides_toggle_overview(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.slides {
            state.overview = !state.overview;
            cx.notify();
        }
    }

    /// The deck to export: the presenting one, or the active note's.
    fn slides_deck_for_export(&self) -> Option<(String, crate::slides::Deck)> {
        if let Some(state) = &self.slides {
            return Some((state.note_title.clone(), state.deck.clone()));
        }
        let (_, title, frontmatter, body, _) = self.active_visual_source()?;
        Some((
            title.clone(),
            crate::slides::parse_deck(frontmatter.as_deref(), &body, &title),
        ))
    }

    pub(crate) fn slides_export_html(&mut self, cx: &mut Context<Self>) {
        let Some((title, deck)) = self.slides_deck_for_export() else {
            self.show_notice("Open a note to export its slides", cx);
            return;
        };
        let html = crate::slides::deck_to_html(&title, &deck);
        crate::visual::export_file(self, format!("{title} slides.html"), html.into_bytes(), cx);
    }

    pub(crate) fn slides_export_pdf(&mut self, cx: &mut Context<Self>) {
        let Some((title, deck)) = self.slides_deck_for_export() else {
            self.show_notice("Open a note to export its slides", cx);
            return;
        };
        let markdown = crate::slides::deck_to_pdf_markdown(&deck);
        let options = crate::pdf_export::PdfExportOptions {
            orientation: crate::pdf_export::Orientation::Landscape,
            title: title.clone(),
            font_size: 16.0,
            margins_mm: (14.0, 18.0, 14.0, 18.0),
            ..crate::pdf_export::PdfExportOptions::default()
        };
        match crate::pdf_export::export_markdown_to_pdf(&markdown, &options) {
            Ok(bytes) => {
                crate::visual::export_file(self, format!("{title} slides.pdf"), bytes, cx);
            }
            Err(error) => {
                self.show_notice(format!("Slides PDF export failed: {error}"), cx);
            }
        }
    }

    // ---- mind map ----------------------------------------------------

    pub(crate) fn mindmap_state(&self) -> Option<&crate::mindmap_view::MindMapState> {
        self.mindmap.as_ref()
    }

    /// Open the mind map for the active note, or close it when it is
    /// already showing that note.
    pub(crate) fn mindmap_toggle(&mut self, cx: &mut Context<Self>) {
        let Some((note, title, _, body, _)) = self.active_visual_source() else {
            self.show_notice("Open a note to see its mind map", cx);
            return;
        };
        if self
            .mindmap
            .as_ref()
            .is_some_and(|state| state.note == note)
        {
            self.mindmap_close(cx);
            return;
        }
        if !self.leave_panes(cx) {
            return;
        }
        let (tree, dropped) =
            crate::mindmap_view::build_tree(&title, &body, self.visual_settings.mindmap_links);
        let placed = crate::mindmap_view::layout(&tree);
        self.mindmap = Some(crate::mindmap_view::MindMapState::new(
            note, title, placed, dropped, cx,
        ));
        self.graph = None;
        self.base_pane = None;
        self.history_tab_active = false;
        self.attachment_preview = None;
        cx.notify();
    }

    pub(crate) fn mindmap_close(&mut self, cx: &mut Context<Self>) {
        if self.mindmap.take().is_some() {
            if let Some(note) = self.active_note() {
                self.pending_focus = self.note_id(note);
            }
            cx.notify();
        }
    }

    /// Rebuild the open map after the wikilink toggle, keeping the
    /// camera where it was.
    fn mindmap_rebuild(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.mindmap.as_ref().map(|state| state.note) else {
            return;
        };
        let Some(entry) = self.notes.get(note) else {
            return;
        };
        let (title, body) = (entry.title.clone(), entry.source.clone());
        let (tree, dropped) =
            crate::mindmap_view::build_tree(&title, &body, self.visual_settings.mindmap_links);
        let placed = crate::mindmap_view::layout(&tree);
        if let Some(state) = &mut self.mindmap {
            state.title = title;
            state.placed = placed;
            state.dropped = dropped;
            state.fit_next = true;
        }
        cx.notify();
    }

    pub(crate) fn mindmap_toggle_links(&mut self, cx: &mut Context<Self>) {
        self.visual_settings.mindmap_links = !self.visual_settings.mindmap_links;
        self.persist_state(cx);
        self.mindmap_rebuild(cx);
    }

    pub(crate) fn mindmap_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.mindmap {
            state.fit();
            cx.notify();
        }
    }

    pub(crate) fn mindmap_zoom_at(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        factor: f32,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.mindmap {
            state.zoom_at(position, factor);
            cx.notify();
        }
    }

    pub(crate) fn mindmap_zoom_step(&mut self, factor: f32, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.mindmap {
            let centre = state
                .bounds
                .get()
                .map(|bounds| bounds.center())
                .unwrap_or_default();
            state.zoom_at(centre, factor);
            cx.notify();
        }
    }

    pub(crate) fn mindmap_drag_start(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.mindmap {
            state.suppress_click = false;
            state.drag = Some((position, state.pan, false));
            cx.notify();
        }
    }

    pub(crate) fn mindmap_drag_move(
        &mut self,
        position: gpui::Point<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) {
        if let Some(state) = &mut self.mindmap
            && let Some((from, pan, _)) = state.drag
        {
            let dx = f32::from(position.x) - f32::from(from.x);
            let dy = f32::from(position.y) - f32::from(from.y);
            state.pan = (pan.0 + dx, pan.1 + dy);
            state.drag = Some((from, pan, dx.abs() + dy.abs() > 3.0));
            cx.notify();
        }
    }

    pub(crate) fn mindmap_drag_end(&mut self, cx: &mut Context<Self>) {
        if let Some(state) = &mut self.mindmap
            && let Some((_, _, moved)) = state.drag.take()
        {
            state.suppress_click = moved;
            cx.notify();
        }
    }

    /// A node click: headings jump the editor to the heading,
    /// wikilinks open their note, the root just closes the map.
    pub(crate) fn mindmap_node_click(
        &mut self,
        kind: crate::mindmap_view::NodeKind,
        label: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::mindmap_view::NodeKind;
        // A click that ends a pan drag is not a click.
        if let Some(state) = &mut self.mindmap
            && std::mem::take(&mut state.suppress_click)
        {
            return;
        }
        let Some(note) = self.mindmap.as_ref().map(|state| state.note) else {
            return;
        };
        match kind {
            NodeKind::Root => self.mindmap_close(cx),
            NodeKind::Heading => {
                let label = label.to_string();
                self.mindmap = None;
                self.show(note, cx);
                self.jump_to_heading(note, &label, window, cx);
            }
            NodeKind::Link => {
                let label = label.to_string();
                match self
                    .notes
                    .iter()
                    .position(|entry| entry.title.eq_ignore_ascii_case(&label))
                {
                    Some(target) => {
                        self.mindmap = None;
                        self.show(target, cx);
                    }
                    None => {
                        self.show_notice(
                            format!(
                                "“{label}” does not exist yet — create it from the editor link"
                            ),
                            cx,
                        );
                    }
                }
            }
        }
    }

    pub(crate) fn mindmap_export(&mut self, png: bool, cx: &mut Context<Self>) {
        let Some(state) = &self.mindmap else {
            self.show_notice("Open a mind map to export it", cx);
            return;
        };
        let svg = crate::mindmap_view::to_svg(&state.placed);
        let title = state.title.clone();
        if png {
            match crate::mindmap_view::svg_to_png(&svg, 2.0) {
                Some(bytes) => {
                    crate::visual::export_file(self, format!("{title} mind map.png"), bytes, cx);
                }
                None => {
                    self.show_notice(
                        "This mind map is too large to rasterise — export SVG instead",
                        cx,
                    );
                }
            }
        } else {
            crate::visual::export_file(self, format!("{title} mind map.svg"), svg.into_bytes(), cx);
        }
    }

    // ---- chart ---------------------------------------------------------

    /// Insert a chart block at the caret, type selected for editing.
    pub(crate) fn insert_chart_block(&mut self, cx: &mut Context<Self>) {
        self.insert_text_at_caret(
            "```chart\ntype: bar\ntitle: Chart\nlabels: [Q1, Q2, Q3, Q4]\nseries:\n  - title: Series\n    data: [12, 19, 8, 15]\n```\n",
            13..16,
            cx,
        );
    }
}

impl NotesApp {
    /// SHOT_SLIDES / SHOT_MINDMAP seed: one in-memory deck note with
    /// headings, wikilinks, a chart and speaker notes. In-memory
    /// only, like the other SHOT_ seeds.
    pub(super) fn seed_visual_shot_note(&mut self, cx: &mut Context<Self>) {
        let title = "MindVault Roadmap".to_string();
        self.notes.push(Note {
            id: NoteId::next(),
            source: concat!(
                "# MindVault Roadmap\n\n",
                "A better Obsidian, built in the open. See [[Vision]] and [[Principles]].\n\n",
                "---\n\n",
                "## Where we are\n\n",
                "- Editor core, graph, canvas and Bases are in\n",
                "- Wave 10 adds viewers, slides, mind maps and charts\n",
                "- [[Wave 10]] tracks the remaining surfaces\n\n",
                "???\n",
                "Open with the wave story: nine waves landed, this is the visual one.\n",
                "<!-- mention the screenshot-verified rule -->\n\n",
                "---\n\n",
                "## Adoption\n\n",
                "```chart\n",
                "type: bar\n",
                "title: Notes per vault (thousands)\n",
                "labels: [Q1, Q2, Q3, Q4]\n",
                "series:\n",
                "  - title: 2025\n",
                "    data: [12, 19, 8, 15]\n",
                "  - title: 2026\n",
                "    data: [9, 14, 17, 21]\n",
                "```\n\n",
                "---\n\n",
                "## Next\n\n",
                "### UI polish wave\n\n",
                "Every surface, audited pixel by pixel. [[Wave 11]]\n\n",
                "### Ecosystem\n\n",
                "Sync, publish and mobile. [[Wave 12]]\n",
            )
            .to_string(),
            title: title.clone(),
            frontmatter: Some("---\nslides:\n  theme: dark\n  progress: true\n---\n".to_string()),
            folder: None,
            path: None,
        });
        let ix = self.notes.len() - 1;
        self.tabs = Strip::from_iter(self.note_id(ix));
        if let Some(id) = self.note_id(ix) {
            self.tabs.activate(&id);
        }
        self.ensure_open(ix, cx);
        self.pending_focus = self.note_id(ix);
        self.left_open = false;
        self.right_open = false;
    }

    /// SHOT_CHART seed: one note with every chart kind plus a broken
    /// block, so the honest error state photographs too.
    pub(super) fn seed_chart_shot_note(&mut self, cx: &mut Context<Self>) {
        let title = "Chart blocks".to_string();
        self.notes.push(Note {
            id: NoteId::next(),
            source: concat!(
                "# Chart blocks\n\n",
                "```chart\n",
                "type: bar\n",
                "title: Quarterly sales\n",
                "labels: [Q1, Q2, Q3, Q4]\n",
                "series:\n",
                "  - title: 2025\n",
                "    data: [12, 19, 8, 15]\n",
                "  - title: 2026\n",
                "    data: [9, 14, 17, 21]\n",
                "```\n\n",
                "```chart\n",
                "type: pie\n",
                "title: Share\n",
                "labels: [Editor, Graph, Canvas, Bases]\n",
                "data: [42, 26, 18, 14]\n",
                "```\n\n",
                "```chart\n",
                "type: radar\n",
                "data: [1, 2, 3]\n",
                "```\n\n",
                "```chart\n",
                "type: scatter\n",
                "title: Effort vs payoff\n",
                "series:\n",
                "  - title: Features\n",
                "    data: [[1, 8], [2, 6], [3, 9], [5, 4], [7, 7], [9, 3]]\n",
                "```\n\n"
            )
            .to_string(),
            title,
            frontmatter: None,
            folder: None,
            path: None,
        });
        let ix = self.notes.len() - 1;
        self.tabs = Strip::from_iter(self.note_id(ix));
        if let Some(id) = self.note_id(ix) {
            self.tabs.activate(&id);
        }
        self.ensure_open(ix, cx);
        self.pending_focus = self.note_id(ix);
        self.left_open = false;
        self.right_open = false;
    }
}
