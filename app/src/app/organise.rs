//! `NotesApp` methods: organisation (Wave 9) — the vault-wide
//! properties section, health reports, vault statistics, tag
//! rename/merge, note composer (extract/split; merge already existed
//! as `merge_note_with_picker`) and random note.
//!
//! All counting lives in `crate::organise` over the vault index, so
//! the numbers are the index's ground truth for saved notes. Writes
//! follow the link-rewrite policy: dirty buffers are rewritten in
//! place and stay dirty (never silently saved or clobbered), clean
//! notes are written atomically with a snapshot of the previous
//! version, and a clean buffer whose file changed on disk is
//! skipped and reported.

use super::*;

use crate::organise::{ReportKind, Reports, VaultStats};

/// A truncating row label in the primary text tone (`shell::line`
/// inherits the pane's dim default, which is too faint for rows).
fn row_label(theme: &Theme, text: String) -> gpui::Div {
    shell::text(TextStyle::Callout, theme.text, text)
        .flex_1()
        .min_w_0()
        .truncate()
}

// ---- statistics chart helpers (native GPUI, theme tokens only) -----------

fn fmt_num(value: usize) -> String {
    let text = value.to_string();
    let mut out = String::new();
    for (index, c) in text.chars().enumerate() {
        if index > 0 && (text.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn fmt_bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn section(theme: &Theme, title: &'static str) -> gpui::Div {
    shell::text(TextStyle::Caption, theme.text_faint, title)
}

/// Horizontal bars: (label, value, value caption).
fn hbars(theme: &Theme, rows: &[(String, usize, String)], color: gpui::Hsla) -> gpui::Div {
    let max = rows.iter().map(|(_, v, _)| *v).max().unwrap_or(1).max(1) as f32;
    let mut column = stack::column().gap(px(theme::layout::space_4()));
    if rows.is_empty() {
        return column.child(shell::hint(theme, "None."));
    }
    for (label, value, caption) in rows {
        column = column.child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_8()))
                .px(px(theme::layout::space_6()))
                .child(
                    gpui::div()
                        .w(px(theme::layout::WIDTH_200))
                        .flex_none()
                        .child(row_label(theme, label.clone())),
                )
                .child(
                    gpui::div()
                        .w(px((380.0 * *value as f32 / max).max(2.0)))
                        .h(px(theme::layout::HEIGHT_10))
                        .flex_none()
                        .rounded(px(theme::corner::radius(3.0)))
                        .bg(color),
                )
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    caption.clone(),
                )),
        );
    }
    column
}

/// Vertical bar chart with value on top, label below.
fn vbars(theme: &Theme, rows: &[(String, usize)], color: gpui::Hsla, height: f32) -> gpui::Div {
    let max = rows.iter().map(|(_, v)| *v).max().unwrap_or(1).max(1) as f32;
    let mut chart = stack::row()
        .items_end()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_6()));
    for (label, value) in rows {
        chart = chart.child(
            stack::column()
                .flex_1()
                .items_center()
                .gap(px(theme::layout::space_4()))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_muted,
                    fmt_num(*value),
                ))
                .child(
                    gpui::div()
                        .w_full()
                        .max_w(px(theme::layout::WIDTH_64))
                        .h(px((height * *value as f32 / max).max(2.0)))
                        .rounded(px(theme::corner::radius(3.0)))
                        .bg(color),
                )
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    label.clone(),
                )),
        );
    }
    chart
}

/// Stacked proportion bar with legend captions.
fn proportion_bar(theme: &Theme, parts: &[(String, usize, gpui::Hsla)]) -> gpui::Div {
    let total: usize = parts.iter().map(|(_, v, _)| *v).sum::<usize>().max(1);
    let mut bar = stack::row()
        .h(px(theme::layout::HEIGHT_16))
        .w_full()
        .rounded(px(theme::corner::radius(4.0)))
        .overflow_hidden();
    let mut legend = stack::row().flex_wrap().gap(px(theme::layout::space_14()));
    for (label, value, color) in parts {
        if *value > 0 {
            bar = bar.child(
                gpui::div()
                    .h_full()
                    .w(px(860.0 * *value as f32 / total as f32))
                    .bg(*color),
            );
        }
        legend = legend.child(
            stack::row()
                .items_center()
                .gap(px(theme::layout::space_6()))
                .child(
                    gpui::div()
                        .w(px(theme::layout::WIDTH_10))
                        .h(px(theme::layout::HEIGHT_10))
                        .rounded(px(theme::layout::RADIUS_2))
                        .bg(*color),
                )
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_muted,
                    format!("{label}: {} ({}%)", fmt_num(*value), value * 100 / total),
                )),
        );
    }
    stack::column()
        .gap(px(theme::layout::space_6()))
        .child(bar)
        .child(legend)
}

/// GitHub-style activity heatmap: 52 week columns × 7 weekday rows,
/// accent opacity by notes modified that day.
fn heatmap(theme: &Theme, stats: &VaultStats) -> gpui::Div {
    let max = stats.heatmap.iter().copied().max().unwrap_or(1).max(1) as f32;
    let cell = 11.0f32;
    let mut grid = stack::row()
        .gap(px(theme::layout::space_2()))
        .px(px(theme::layout::space_6()));
    // Weekday labels.
    let mut labels = stack::column().gap(px(theme::layout::space_2()));
    for day in ["M", "", "W", "", "F", "", ""] {
        labels = labels.child(
            gpui::div()
                .h(px(cell))
                .w(px(theme::layout::WIDTH_14))
                .child(shell::text(TextStyle::Caption, theme.text_faint, day)),
        );
    }
    grid = grid.child(labels);
    // Pad the first column so weekdays line up (Mon = row 0).
    let mut cells: Vec<Option<usize>> = vec![None; stats.heatmap_start_weekday];
    cells.extend(stats.heatmap.iter().map(|c| Some(*c)));
    for week in cells.chunks(7) {
        let mut column = stack::column().gap(px(theme::layout::space_2()));
        for day in week {
            let bg = match day {
                None => gpui::transparent_black(),
                Some(0) => theme.surface_card,
                Some(count) => theme.accent.opacity(0.25 + 0.75 * (*count as f32 / max)),
            };
            column = column.child(
                gpui::div()
                    .w(px(cell))
                    .h(px(cell))
                    .flex_none()
                    .rounded(px(theme::layout::RADIUS_2))
                    .bg(bg),
            );
        }
        grid = grid.child(column);
    }
    let mut legend = stack::row()
        .items_center()
        .gap(px(theme::layout::space_4()))
        .px(px(theme::layout::space_6()));
    legend = legend.child(shell::text(TextStyle::Caption, theme.text_faint, "Less"));
    for step in 0..5 {
        legend = legend.child(
            gpui::div()
                .w(px(cell))
                .h(px(cell))
                .rounded(px(theme::layout::RADIUS_2))
                .bg(if step == 0 {
                    theme.surface_card
                } else {
                    theme.accent.opacity(0.25 + 0.75 * step as f32 / 4.0)
                }),
        );
    }
    legend = legend.child(shell::text(
        TextStyle::Caption,
        theme.text_faint,
        format!("More · busiest day {} notes", max as usize),
    ));
    stack::column()
        .gap(px(theme::layout::space_6()))
        .child(grid)
        .child(legend)
}

/// Grouped monthly bars: modified (accent) vs created (success).
fn monthly_chart(theme: &Theme, stats: &VaultStats) -> gpui::Div {
    let max = stats
        .monthly
        .iter()
        .map(|m| m.modified.max(m.created))
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let mut chart = stack::row()
        .items_end()
        .gap(px(theme::layout::space_8()))
        .px(px(theme::layout::space_6()));
    for month in &stats.monthly {
        let bar = |value: usize, color: gpui::Hsla| {
            gpui::div()
                .w(px(theme::layout::WIDTH_16))
                .h(px((100.0 * value as f32 / max).max(2.0)))
                .rounded(px(theme::corner::radius(3.0)))
                .bg(color)
        };
        chart = chart.child(
            stack::column()
                .flex_1()
                .items_center()
                .gap(px(theme::layout::space_4()))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_muted,
                    format!("{}/{}", month.modified, month.created),
                ))
                .child(
                    stack::row()
                        .items_end()
                        .gap(px(theme::layout::space_3()))
                        .child(bar(month.modified, theme.accent))
                        .child(bar(month.created, theme.success)),
                )
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    month.label[2..].to_string(),
                )),
        );
    }
    stack::column()
        .gap(px(theme::layout::space_6()))
        .child(chart)
        .child(
            stack::row()
                .gap(px(theme::layout::space_14()))
                .px(px(theme::layout::space_6()))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_muted,
                    "■ modified  ■ created (counts above bars: modified/created)",
                )),
        )
}

impl NotesApp {
    // ---- shared data -----------------------------------------------------

    fn attachment_paths(&self) -> Vec<PathBuf> {
        self.attachments.iter().map(|a| a.path.clone()).collect()
    }

    /// Reports + statistics for the current index revision, cached:
    /// computing them walks every link and stats every file, which
    /// must not happen per frame while a panel is open.
    fn organise_data(&self) -> (std::rc::Rc<Reports>, std::rc::Rc<VaultStats>) {
        let revision = self.index.revision();
        if let Some((cached_revision, reports, stats)) = self.organise_cache.borrow().as_ref()
            && *cached_revision == revision
        {
            return (reports.clone(), stats.clone());
        }
        let notes: Vec<&crate::vault_index::IndexedNote> = self.index.entries().collect();
        let attachments = self.attachment_paths();
        let reports = crate::organise::reports(self.index.root(), &notes, &attachments);
        // One stat per file per index revision (cached above):
        // modified/created/size for analytics, never per frame.
        let epoch = |time: std::io::Result<std::time::SystemTime>| {
            time.ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
        };
        let mut meta: HashMap<PathBuf, crate::organise::FileMeta> = HashMap::new();
        for note in &notes {
            if let Ok(m) = std::fs::metadata(&note.path) {
                meta.insert(
                    note.path.clone(),
                    crate::organise::FileMeta {
                        modified: epoch(m.modified()),
                        created: epoch(m.created()),
                        size: m.len(),
                    },
                );
            }
        }
        let attachment_sizes: Vec<(PathBuf, u64)> = attachments
            .iter()
            .map(|path| {
                (
                    path.clone(),
                    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
                )
            })
            .collect();
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let tz_offset = {
            use chrono::Offset as _;
            chrono::Local::now().offset().fix().local_minus_utc() as i64
        };
        let stats = crate::organise::vault_stats(
            self.index.root(),
            &notes,
            &attachment_sizes,
            &meta,
            now,
            tz_offset,
        );
        let reports = std::rc::Rc::new(reports);
        let stats = std::rc::Rc::new(stats);
        *self.organise_cache.borrow_mut() = Some((revision, reports.clone(), stats.clone()));
        (reports, stats)
    }

    /// Honest scope line for index-derived panels.
    fn organise_scope_note(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.index_building {
            parts.push("index still building — counts will grow".to_string());
        }
        if !self.dirty.is_empty() {
            parts.push(format!(
                "{} unsaved note{} not counted yet",
                self.dirty.len(),
                if self.dirty.len() == 1 { "" } else { "s" }
            ));
        }
        if let Some(notice) = &self.vault_truncation {
            parts.push(notice.clone());
        }
        (!parts.is_empty()).then(|| parts.join("; "))
    }

    pub(super) fn open_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match self.note_index_for_path(path) {
            Some(note) => self.show(note, cx),
            None => self.show_notice(
                format!(
                    "{} is indexed but not loaded in the explorer",
                    path.display()
                ),
                cx,
            ),
        }
    }

    // ---- properties: all-properties section --------------------------------

    /// Vault-wide property summaries, cached on (index revision,
    /// dirty-frontmatter fingerprint). Saved notes come from the
    /// index; dirty/file-less notes override with their live
    /// frontmatter so an unsaved property still shows.
    pub(super) fn property_summaries(&self) -> std::rc::Rc<Vec<crate::organise::PropertySummary>> {
        let mut fingerprint = 0xcbf2_9ce4_8422_2325u64;
        for (index, note) in self.notes.iter().enumerate() {
            if self.dirty.contains(&index) || note.path.is_none() {
                fingerprint = fingerprint_usize(fingerprint, index);
                if let Some(raw) = &note.frontmatter {
                    fingerprint = fingerprint_bytes(fingerprint, raw.as_bytes());
                }
            }
        }
        let key = (self.index.revision(), fingerprint);
        if let Some((cached_key, summaries)) = self.prop_cache.borrow().as_ref()
            && *cached_key == key
        {
            return summaries.clone();
        }
        let dirty_paths: HashSet<PathBuf> = self
            .notes
            .iter()
            .enumerate()
            .filter(|(index, note)| self.dirty.contains(index) || note.path.is_none())
            .filter_map(|(_, note)| note.path.clone())
            .collect();
        let mut rows: Vec<(PathBuf, String, Vec<crate::properties::Property>)> = Vec::new();
        for entry in self.index.entries() {
            if dirty_paths.contains(&entry.path) {
                continue;
            }
            rows.push((
                entry.path.clone(),
                entry.title.clone(),
                crate::properties::parse(entry.frontmatter.as_deref()),
            ));
        }
        for (index, note) in self.notes.iter().enumerate() {
            if self.dirty.contains(&index) || note.path.is_none() {
                rows.push((
                    note.path.clone().unwrap_or_default(),
                    note.title.clone(),
                    crate::properties::parse(note.frontmatter.as_deref()),
                ));
            }
        }
        let summaries = std::rc::Rc::new(crate::organise::property_summaries(
            rows.iter()
                .map(|(path, title, props)| (path.as_path(), title.as_str(), props.clone())),
        ));
        *self.prop_cache.borrow_mut() = Some((key, summaries.clone()));
        summaries
    }

    /// The "All properties in vault" section under the current
    /// file's properties: every key with note count and types;
    /// clicking a key filters to the notes carrying it, clicking a
    /// note opens it.
    pub(super) fn all_properties_section(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let summaries = self.property_summaries();
        let mut column = stack::column()
            .gap(px(theme::layout::space_4()))
            .pt(px(theme::layout::space_14()));
        column = column
            .child(shell::text(
                TextStyle::Caption,
                theme.text_faint,
                "VAULT LIBRARY",
            ))
            .child(shell::hint(
                theme,
                "Properties your other notes already use. + adds one to this note; click a name to see the notes that have it.",
            ))
            .child(self.prop_filter.clone());
        if let Some(scope) = self.organise_scope_note() {
            column = column.child(shell::text(TextStyle::Caption, theme.text_faint, scope));
        }

        if let Some(selected) = self.selected_property.clone() {
            let summary = summaries
                .iter()
                .find(|summary| summary.key.eq_ignore_ascii_case(&selected));
            let header = stack::row()
                .items_center()
                .gap(px(theme::layout::space_4()))
                .child(
                    shell::icon(theme, self.painter, "props-back", glyph::ChevronLeft, false)
                        .id("props-back")
                        .tooltip(|window, cx| Tooltip::text("Back to vault library", window, cx))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.selected_property = None;
                            cx.notify();
                        })),
                )
                .child(shell::text(
                    TextStyle::Callout,
                    theme.text,
                    selected.clone(),
                ))
                .child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    summary.map_or_else(String::new, |s| format!("used in {} notes", s.count)),
                ));
            column = column.child(header);
            match summary {
                None => {
                    column =
                        column.child(shell::hint(theme, "No notes carry this property anymore."));
                }
                Some(summary) => {
                    let total = summary.notes.len();
                    for (row, (path, title, value)) in summary.notes.iter().take(500).enumerate() {
                        let path = path.clone();
                        column = column.child(
                            shell::item(theme, ("prop-note", row))
                                .h(px(shell::TREE_ROW))
                                .gap(px(theme::layout::space_8()))
                                .px(px(theme::layout::space_8()))
                                .child(
                                    theme
                                        .icon(glyph::FileText)
                                        .size(crate::ui_tokens::icon_14())
                                        .text_color(theme.text_muted),
                                )
                                .child(row_label(theme, title.clone()))
                                .child(shell::text(
                                    TextStyle::Caption,
                                    theme.text_faint,
                                    value.clone(),
                                ))
                                .tooltip(|window, cx| Tooltip::text("Open note", window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_path(&path, cx);
                                })),
                        );
                    }
                    if total > 500 {
                        column = column
                            .child(shell::hint(theme, format!("Showing 500 of {total} notes.")));
                    }
                }
            }
            return column.into_any_element();
        }

        if summaries.is_empty() {
            column = column.child(shell::hint(
                theme,
                "No properties in your vault yet \u{2014} add one above and it will appear here for reuse.",
            ));
            return column.into_any_element();
        }
        let query = self.prop_filter.read(cx).content().to_lowercase();
        let current_keys: Vec<String> = self
            .active_note()
            .and_then(|note| self.notes.get(note))
            .map(|note| {
                crate::properties::parse(note.frontmatter.as_deref())
                    .into_iter()
                    .map(|prop| prop.key.to_lowercase())
                    .collect()
            })
            .unwrap_or_default();
        let mut shown = 0;
        for summary in summaries.iter() {
            if !query.is_empty()
                && !summary.key.to_lowercase().contains(&query)
                && !summary
                    .kinds
                    .iter()
                    .any(|k| k.to_lowercase().contains(&query))
            {
                continue;
            }
            shown += 1;
            if shown > 500 {
                break;
            }
            let key = summary.key.clone();
            let add_key = summary.key.clone();
            let kind = summary
                .kinds
                .first()
                .and_then(|label| crate::properties::PropKind::from_label(label))
                .unwrap_or(crate::properties::PropKind::Text);
            let already = current_keys.contains(&summary.key.to_lowercase());
            let count = summary.count;
            column = column.child(
                stack::row()
                    .items_center()
                    .gap(px(theme::layout::space_4()))
                    .child(
                        shell::item(theme, SharedString::from(format!("prop-summary-{key}")))
                            .flex_1()
                            .min_w_0()
                            .gap(px(theme::layout::space_6()))
                            .px(px(theme::layout::space_6()))
                            .py(px(theme::layout::space_4()))
                            .child(
                                theme
                                    .icon(Self::prop_kind_glyph(kind))
                                    .size(crate::ui_tokens::icon_14())
                                    .text_color(theme.text_muted),
                            )
                            .child(row_label(theme, summary.key.clone()))
                            .child(shell::text(
                                TextStyle::Caption,
                                theme.text_faint,
                                if count == 1 {
                                    "1 note".to_string()
                                } else {
                                    format!("{count} notes")
                                },
                            ))
                            .tooltip(|window, cx| {
                                Tooltip::text("See notes with this property", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_property = Some(key.clone());
                                cx.notify();
                            })),
                    )
                    .child(if already {
                        shell::text(TextStyle::Caption, theme.text_faint, "\u{2713} here")
                            .into_any_element()
                    } else {
                        theme
                            .button("+ Add", ButtonStyle::Secondary, None)
                            .id(SharedString::from(format!("prop-library-add-{add_key}")))
                            .tooltip(|window, cx| Tooltip::text("Add to this note", window, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.add_library_property(&add_key, kind, cx);
                            }))
                            .into_any_element()
                    }),
            );
        }
        if shown == 0 {
            column = column.child(shell::hint(theme, "No properties match your search."));
        }
        if summaries.len() > 500 {
            column = column.child(shell::hint(
                theme,
                format!(
                    "Showing 500 of {} properties \u{2014} search to narrow down.",
                    summaries.len()
                ),
            ));
        }
        column.into_any_element()
    }

    // ---- reports panel -------------------------------------------------------

    pub(super) fn reports_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.vault_path.is_none() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(shell::hint(theme, "Open a vault to see its reports."))
                .into_any_element();
        }
        let (reports, _stats) = self.organise_data();
        let kind = self.report_kind;

        let mut tabs = stack::row()
            .flex_none()
            .flex_wrap()
            .gap(px(theme::layout::space_4()))
            .px(px(theme::layout::space_8()))
            .py(px(theme::layout::space_6()));
        for tab in ReportKind::ALL {
            let active = tab == kind;
            tabs = tabs.child(
                theme
                    .button(
                        format!("{} ({})", tab.label(), reports.count(tab)),
                        if active {
                            ButtonStyle::Prominent
                        } else {
                            ButtonStyle::Secondary
                        },
                        None,
                    )
                    .id(match tab {
                        ReportKind::Orphans => "report-tab-orphans",
                        ReportKind::DeadEnds => "report-tab-dead",
                        ReportKind::BrokenLinks => "report-tab-broken",
                        ReportKind::DuplicateTitles => "report-tab-dupes",
                    })
                    .tooltip(move |window, cx| Tooltip::text(tab.explanation(), window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.report_kind = tab;
                        cx.notify();
                    })),
            );
        }

        let actions = stack::row()
            .flex_none()
            .gap(px(theme::layout::space_6()))
            .px(px(theme::layout::space_8()))
            .pb(px(theme::layout::space_6()))
            .child(
                theme
                    .button("Copy list", ButtonStyle::Secondary, None)
                    .id("report-copy")
                    .tooltip(|window, cx| {
                        Tooltip::text("Copy this report as a markdown list", window, cx)
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.copy_report(cx))),
            )
            .child(
                theme
                    .button("Export as note", ButtonStyle::Secondary, None)
                    .id("report-export")
                    .tooltip(|window, cx| {
                        Tooltip::text(
                            "Create a note in the vault root with this report",
                            window,
                            cx,
                        )
                    })
                    .on_click(cx.listener(|this, _, _, cx| this.export_report(cx))),
            );

        let mut body = stack::column().gap(px(theme::layout::space_1()));
        body = body.child(shell::hint(theme, kind.explanation()));
        if let Some(scope) = self.organise_scope_note() {
            body = body.child(shell::text(TextStyle::Caption, theme.text_faint, scope));
        }
        body = body.child(shell::text(
            TextStyle::Caption,
            theme.text_faint,
            format!("{} internal links checked", reports.links_checked),
        ));

        let note_row = |this: &Self,
                        row: usize,
                        path: PathBuf,
                        title: String,
                        detail: String,
                        cx: &mut Context<Self>| {
            let _ = this;
            shell::item(theme, ("report-note", row))
                .h(px(shell::TREE_ROW))
                .gap(px(theme::layout::space_8()))
                .px(px(theme::layout::space_8()))
                .child(
                    theme
                        .icon(glyph::FileText)
                        .size(crate::ui_tokens::icon_14())
                        .text_color(theme.text_muted),
                )
                .child(row_label(theme, title))
                .child(shell::text(TextStyle::Caption, theme.text_faint, detail))
                .tooltip(|window, cx| Tooltip::text("Open note", window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.open_path(&path, cx)))
        };

        match kind {
            ReportKind::Orphans | ReportKind::DeadEnds => {
                let rows = if kind == ReportKind::Orphans {
                    &reports.orphans
                } else {
                    &reports.dead_ends
                };
                if rows.is_empty() {
                    body = body.child(shell::hint(theme, "None — every note is connected."));
                }
                for (row, (path, title)) in rows.iter().take(500).enumerate() {
                    let detail = self.relative_display(path);
                    body = body.child(note_row(self, row, path.clone(), title.clone(), detail, cx));
                }
                if rows.len() > 500 {
                    body = body.child(shell::hint(
                        theme,
                        format!(
                            "Showing 500 of {} — copy or export for the full list.",
                            rows.len()
                        ),
                    ));
                }
            }
            ReportKind::BrokenLinks => {
                if reports.broken.is_empty() {
                    body = body.child(shell::hint(theme, "None — every link resolves."));
                }
                for (row, link) in reports.broken.iter().take(500).enumerate() {
                    let path = link.source.clone();
                    let target = link.target.clone();
                    // Only note-like targets get a create button;
                    // a missing attachment cannot be conjured.
                    let creatable = !target.rsplit_once('.').is_some_and(|(_, ext)| {
                        !ext.is_empty() && ext.len() <= 10 && !ext.eq_ignore_ascii_case("md")
                    });
                    let mut item = shell::item(theme, ("report-broken", row))
                        .h(px(shell::TREE_ROW))
                        .gap(px(theme::layout::space_8()))
                        .px(px(theme::layout::space_8()))
                        .child(
                            theme
                                .icon(glyph::Unlink)
                                .size(crate::ui_tokens::icon_14())
                                .text_color(theme.text_muted),
                        )
                        .child(row_label(
                            theme,
                            format!(
                                "{} → {}{}",
                                link.source_title,
                                if link.embed { "!" } else { "" },
                                link.target
                            ),
                        ))
                        .tooltip(|window, cx| {
                            Tooltip::text("Open the note carrying this link", window, cx)
                        })
                        .on_click(cx.listener(move |this, _, _, cx| this.open_path(&path, cx)));
                    if creatable {
                        item = item.child(
                            shell::icon(
                                theme,
                                self.painter,
                                format!("report-create-{row}"),
                                glyph::Plus,
                                false,
                            )
                            .id(("report-create", row))
                            .w(px(theme::layout::WIDTH_24))
                            .h(px(theme::layout::HEIGHT_24))
                            .tooltip(|window, cx| {
                                Tooltip::text("Create the missing note", window, cx)
                            })
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.create_note_for_wikilink(&target, cx);
                                },
                            )),
                        );
                    }
                    body = body.child(item);
                }
                if reports.broken.len() > 500 {
                    body = body.child(shell::hint(
                        theme,
                        format!(
                            "Showing 500 of {} — copy or export for the full list.",
                            reports.broken.len()
                        ),
                    ));
                }
            }
            ReportKind::DuplicateTitles => {
                if reports.duplicates.is_empty() {
                    body = body.child(shell::hint(theme, "None — every title is unique."));
                }
                let mut row = 0usize;
                for (title, notes) in reports.duplicates.iter().take(200) {
                    body = body.child(shell::text(
                        TextStyle::Callout,
                        theme.text,
                        format!("{title} ({})", notes.len()),
                    ));
                    for (path, _) in notes {
                        let detail = self.relative_display(path);
                        body = body.child(note_row(
                            self,
                            row,
                            path.clone(),
                            title.clone(),
                            detail,
                            cx,
                        ));
                        row += 1;
                    }
                }
            }
        }

        stack::column()
            .flex_1()
            .min_h_0()
            .child(tabs)
            .child(actions)
            .child(
                scroll::pane("bezel-reports", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .px(px(theme::layout::space_6()))
                    .pb(px(theme::layout::space_6()))
                    .child(body),
            )
            .into_any_element()
    }

    fn relative_display(&self, path: &Path) -> String {
        match self
            .vault_path
            .as_deref()
            .and_then(|root| path.strip_prefix(root).ok())
        {
            Some(relative) => relative.to_string_lossy().replace('\\', "/"),
            None => path.display().to_string(),
        }
    }

    fn copy_report(&mut self, cx: &mut Context<Self>) {
        let (reports, _) = self.organise_data();
        let markdown = reports.to_markdown(self.report_kind, &self.vault_name);
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(markdown));
        self.show_notice(format!("{} report copied", self.report_kind.label()), cx);
    }

    fn export_report(&mut self, cx: &mut Context<Self>) {
        let Some(vault) = self.vault_path.clone() else {
            self.show_notice("Open a vault first", cx);
            return;
        };
        let (reports, _) = self.organise_data();
        let markdown = reports.to_markdown(self.report_kind, &self.vault_name);
        let date = chrono::Local::now().format("%Y-%m-%d");
        let base = format!("Vault report - {} - {date}", self.report_kind.label());
        match self.create_note_file(&vault, cx, |attempt| {
            let stem = if attempt == 0 {
                base.clone()
            } else {
                format!("{base} {attempt}")
            };
            (stem, markdown.clone())
        }) {
            Ok((note, stem)) => {
                self.show(note, cx);
                self.show_notice(format!("Exported report to {stem}"), cx);
            }
            Err(error) => self.show_notice(error, cx),
        }
    }

    // ---- statistics center tab ---------------------------------------------
    //
    // Statistics is an isolated center tab (MD, 2026-12-22), not a
    // sidebar panel: it rides the ordinary tab strip under a
    // synthetic id, so pin/group/split/drag/close-all treat it
    // like any tab, and it persists in the layout (and named
    // workspaces) as `layout::STATS_TAB_PATH`. Exactly one exists
    // across both panes; opening focuses it wherever it lives.

    pub(super) fn is_stats_tab(&self, id: NoteId) -> bool {
        id == self.stats_tab_id
    }

    /// The statistics tab is the focused pane's active tab.
    pub(super) fn stats_tab_active(&self) -> bool {
        self.tabs.active() == Some(&self.stats_tab_id)
    }

    /// Open the statistics tab, or focus the existing one (in
    /// whichever pane holds it). Never duplicates.
    pub(crate) fn open_stats_tab(&mut self, cx: &mut Context<Self>) {
        if self.vault_path.is_none() {
            self.show_notice("Open a vault to see its statistics", cx);
            return;
        }
        if !self.tabs.contains(&self.stats_tab_id)
            && self
                .split
                .as_ref()
                .is_some_and(|split| split.other.contains(&self.stats_tab_id))
        {
            self.focus_other_pane(cx);
        }
        if !self.leave_panes(cx) {
            return;
        }
        self.base_pane = None;
        self.web_pane = None;
        self.history_tab_active = false;
        self.attachment_preview = None;
        self.graph = None;
        self.mindmap = None;
        self.slides = None;
        // Strip::open activates an existing tab in place.
        self.tabs.open(self.stats_tab_id);
        self.pending_focus = None;
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    /// Close the statistics tab (pinned refuses, like any tab).
    pub(super) fn close_stats_tab(&mut self, cx: &mut Context<Self>) {
        if !self.tabs.contains(&self.stats_tab_id)
            && self
                .split
                .as_ref()
                .is_some_and(|split| split.other.contains(&self.stats_tab_id))
        {
            self.focus_other_pane(cx);
        }
        if self.tab_state.is_pinned(self.stats_tab_id) {
            self.show_notice(
                "\u{201c}Vault statistics\u{201d} is pinned \u{2014} unpin the tab to close it",
                cx,
            );
            return;
        }
        self.tabs.close(&self.stats_tab_id);
        self.tab_state.forget(self.stats_tab_id);
        if self.tabs.is_empty()
            && let Some(split) = self.split.take()
        {
            self.tabs = split.other;
            self.tab_state = split.other_state;
            self.split_editor = None;
        }
        self.pending_focus = self.tabs.active().copied();
        self.ensure_split_editor(cx);
        self.persist_state(cx);
        cx.notify();
    }

    // ---- statistics tab body ---------------------------------------------------

    pub(super) fn stats_tab_panel(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.vault_path.is_none() {
            return stack::column()
                .flex_1()
                .min_h_0()
                .child(shell::hint(theme, "Open a vault to see its statistics."))
                .into_any_element();
        }
        let (reports, stats) = self.organise_data();
        let tab = self.stats_tab;
        let mut body = stack::column()
            .gap(px(theme::layout::space_14()))
            .p(px(theme::layout::space_28()))
            .w_full()
            .max_w(px(theme::layout::WIDTH_980));
        body = body.child(shell::text(
            TextStyle::Title,
            theme.text,
            format!("{} statistics", self.vault_name),
        ));
        if let Some(scope) = self.organise_scope_note() {
            body = body.child(shell::text(TextStyle::Caption, theme.text_faint, scope));
        }
        // Analytics tabs.
        let mut tabs = stack::row().flex_wrap().gap(px(theme::layout::space_6()));
        for (tab_index, candidate) in crate::organise::StatsTab::ALL.into_iter().enumerate() {
            let active = candidate == tab;
            tabs = tabs.child(
                theme
                    .button(
                        candidate.label(),
                        if active {
                            ButtonStyle::Prominent
                        } else {
                            ButtonStyle::Secondary
                        },
                        None,
                    )
                    .id(("stats-tab", tab_index))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.stats_tab = candidate;
                        cx.notify();
                    })),
            );
        }
        body = body.child(tabs);

        let card = |label: &'static str, value: String| {
            stack::column()
                .gap(px(theme::layout::space_2()))
                .w(px(theme::layout::WIDTH_208))
                .flex_none()
                .px(px(theme::layout::space_14()))
                .py(px(theme::layout::space_10()))
                .rounded(px(theme::corner::radius(10.0)))
                .bg(theme.surface_card)
                .border_1()
                .border_color(theme.border_faint)
                .child(shell::text(TextStyle::Title2, theme.text, value))
                .child(shell::text(TextStyle::Caption, theme.text_muted, label))
        };
        let cards = |items: Vec<(&'static str, String)>| {
            let mut row = stack::row().flex_wrap().gap(px(theme::layout::space_10()));
            for (label, value) in items {
                row = row.child(card(label, value));
            }
            row
        };

        match tab {
            crate::organise::StatsTab::Overview => {
                body = body.child(cards(vec![
                    ("Notes", fmt_num(stats.notes)),
                    ("Words", fmt_num(stats.words)),
                    ("Characters", fmt_num(stats.characters)),
                    ("Median words per note", fmt_num(stats.median_words)),
                    ("Average words per note", fmt_num(stats.average_words)),
                    (
                        "Reading time (200 wpm)",
                        format!(
                            "{}h {}m",
                            stats.reading_minutes / 60,
                            stats.reading_minutes % 60
                        ),
                    ),
                    ("Folders", fmt_num(stats.folders)),
                    (
                        "Vault size on disk",
                        fmt_bytes(stats.notes_bytes + stats.attachments_bytes),
                    ),
                    ("Notes size", fmt_bytes(stats.notes_bytes)),
                    ("Attachments", fmt_num(stats.attachments)),
                    ("Attachments size", fmt_bytes(stats.attachments_bytes)),
                    ("Internal links", fmt_num(stats.links)),
                    ("Tags", fmt_num(stats.distinct_tags)),
                    (
                        "Modified in last 7 days",
                        fmt_num(stats.modified_last_7_days),
                    ),
                    (
                        "Modified in last 30 days",
                        fmt_num(stats.modified_last_30_days),
                    ),
                ]));
                if stats.truncated_notes > 0 {
                    body = body.child(shell::text(
                        TextStyle::Caption,
                        theme.text_faint,
                        format!(
                            "{} very large note(s) are indexed truncated — word counts are a floor.",
                            stats.truncated_notes
                        ),
                    ));
                }
                body = body.child(section(theme, "WORDS PER NOTE — DISTRIBUTION"));
                body = body.child(vbars(theme, &stats.words_hist, theme.accent, 110.0));
                body = body.child(section(
                    theme,
                    "VAULT GROWTH — CUMULATIVE NOTES BY LAST-MODIFIED MONTH",
                ));
                body = body.child(hbars(
                    theme,
                    &stats
                        .growth
                        .iter()
                        .map(|b| {
                            (
                                b.label.clone(),
                                b.cumulative,
                                format!("{} (+{})", b.cumulative, b.modified),
                            )
                        })
                        .collect::<Vec<_>>(),
                    theme.accent,
                ));
                body = body.child(section(theme, "NOTES BY FOLDER"));
                body = body.child(hbars(
                    theme,
                    &stats
                        .top_folders
                        .iter()
                        .map(|(f, c)| (f.clone(), *c, format!("{c} notes")))
                        .collect::<Vec<_>>(),
                    theme.accent,
                ));
                if !stats.attachment_types.is_empty() {
                    body = body.child(section(theme, "ATTACHMENTS BY TYPE (BY SIZE)"));
                    body = body.child(hbars(
                        theme,
                        &stats
                            .attachment_types
                            .iter()
                            .map(|(kind, count, bytes)| {
                                (
                                    kind.clone(),
                                    *bytes as usize,
                                    format!("{count} · {}", fmt_bytes(*bytes)),
                                )
                            })
                            .collect::<Vec<_>>(),
                        theme.success,
                    ));
                    body = body.child(section(theme, "LARGEST ATTACHMENTS"));
                    for (name, _path, size) in &stats.largest_attachments {
                        body = body.child(
                            stack::row()
                                .items_center()
                                .gap(px(theme::layout::space_8()))
                                .px(px(theme::layout::space_8()))
                                .h(px(shell::TREE_ROW))
                                .child(row_label(theme, name.clone()))
                                .child(shell::text(
                                    TextStyle::Caption,
                                    theme.text_faint,
                                    fmt_bytes(*size),
                                )),
                        );
                    }
                }
                body = body.child(section(theme, "LONGEST NOTES"));
                body = body.child(
                    self.stats_note_rows(
                        theme,
                        &stats
                            .longest
                            .iter()
                            .map(|(t, p, w)| {
                                (t.clone(), p.clone(), format!("{} words", fmt_num(*w)))
                            })
                            .collect::<Vec<_>>(),
                        "stats-longest",
                        cx,
                    ),
                );
            }
            crate::organise::StatsTab::Writing => {
                let tasks_total = stats.tasks_open + stats.tasks_done;
                let pct = (stats.tasks_done * 100)
                    .checked_div(tasks_total)
                    .unwrap_or(0);
                body = body.child(cards(vec![
                    ("Active days (30d)", fmt_num(stats.active_days_30)),
                    ("Active days (90d)", fmt_num(stats.active_days_90)),
                    ("Current streak (days)", fmt_num(stats.current_streak)),
                    ("Longest streak (days)", fmt_num(stats.longest_streak)),
                    ("Headings", fmt_num(stats.headings)),
                    ("Code blocks", fmt_num(stats.code_blocks)),
                    ("Mermaid diagrams", fmt_num(stats.mermaid_blocks)),
                    ("Images / embeds", fmt_num(stats.images)),
                    ("Tables", fmt_num(stats.tables)),
                    ("Open tasks", fmt_num(stats.tasks_open)),
                    ("Done tasks", fmt_num(stats.tasks_done)),
                    ("Task completion", format!("{pct}%")),
                    (
                        "Notes with open tasks",
                        fmt_num(stats.notes_with_open_tasks),
                    ),
                ]));
                body = body.child(section(
                    theme,
                    "ACTIVITY — NOTES LAST MODIFIED PER DAY, LAST 12 MONTHS",
                ));
                body = body.child(heatmap(theme, &stats));
                body = body.child(section(
                    theme,
                    "MODIFIED vs CREATED PER MONTH (LAST 12 MONTHS)",
                ));
                body = body.child(monthly_chart(theme, &stats));
                body = body.child(section(theme, "MODIFIED BY WEEKDAY"));
                body = body.child(vbars(
                    theme,
                    &["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
                        .iter()
                        .zip(stats.weekday.iter())
                        .map(|(d, c)| (d.to_string(), *c))
                        .collect::<Vec<_>>(),
                    theme.accent,
                    90.0,
                ));
                body = body.child(section(theme, "MODIFIED BY HOUR OF DAY (LOCAL)"));
                body = body.child(vbars(
                    theme,
                    &(0..24)
                        .map(|h| (format!("{h}"), stats.hour[h]))
                        .collect::<Vec<_>>(),
                    theme.success,
                    90.0,
                ));
                if tasks_total > 0 {
                    body = body.child(section(theme, "TASKS — DONE vs OPEN"));
                    body = body.child(proportion_bar(
                        theme,
                        &[
                            ("Done".to_string(), stats.tasks_done, theme.success),
                            ("Open".to_string(), stats.tasks_open, theme.warning),
                        ],
                    ));
                }
                body = body.child(section(theme, "RECENTLY MODIFIED"));
                body = body.child(self.stats_note_rows(
                    theme,
                    &stats.recently_modified,
                    "stats-recent",
                    cx,
                ));
                body = body.child(section(theme, "SHORTEST NOTES"));
                body = body.child(
                    self.stats_note_rows(
                        theme,
                        &stats
                            .shortest
                            .iter()
                            .map(|(t, p, w)| (t.clone(), p.clone(), format!("{w} words")))
                            .collect::<Vec<_>>(),
                        "stats-shortest",
                        cx,
                    ),
                );
            }
            crate::organise::StatsTab::Links => {
                body = body.child(cards(vec![
                    ("Internal links", fmt_num(stats.links)),
                    (
                        "Avg links per note",
                        format!("{}.{}", stats.avg_links_x10 / 10, stats.avg_links_x10 % 10),
                    ),
                    ("External links", fmt_num(stats.external_links)),
                    ("Attachment links", fmt_num(stats.attachment_links)),
                    ("Broken links", fmt_num(stats.broken_links)),
                    ("Orphan notes", fmt_num(reports.orphans.len())),
                    ("Dead ends", fmt_num(reports.dead_ends.len())),
                ]));
                body = body.child(section(theme, "LINKS PER NOTE (IN + OUT) — DISTRIBUTION"));
                body = body.child(vbars(theme, &stats.link_hist, theme.accent, 110.0));
                body = body.child(section(theme, "MOST LINKED TO (HUBS)"));
                body = body.child(self.stats_note_rows(theme, &stats.hubs, "stats-hubs", cx));
                body = body.child(section(theme, "LINKS OUT MOST"));
                body = body.child(self.stats_note_rows(theme, &stats.linkers, "stats-linkers", cx));
                body = body.child(section(theme, "BROKEN LINKS — CLICK TO FIX SOURCE"));
                body = body.child(self.stats_note_rows(theme, &stats.broken, "stats-broken", cx));
                body = body.child(section(theme, "ORPHAN NOTES — NO LINKS IN OR OUT"));
                body = body.child(self.stats_note_rows(theme, &stats.orphans, "stats-orphans", cx));
                body = body.child(section(theme, "DEAD ENDS — LINKED TO, LINK NOWHERE"));
                body = body.child(self.stats_note_rows(theme, &stats.dead_ends, "stats-dead", cx));
            }
            crate::organise::StatsTab::Tags => {
                body = body.child(cards(vec![
                    ("Tags", fmt_num(stats.distinct_tags)),
                    ("Tag assignments", fmt_num(stats.tag_assignments)),
                    ("Untagged notes", fmt_num(stats.untagged)),
                    ("Properties", fmt_num(stats.distinct_properties)),
                    (
                        "Notes with properties",
                        fmt_num(stats.notes_with_properties),
                    ),
                    (
                        "Notes without properties",
                        fmt_num(stats.notes_without_properties),
                    ),
                ]));
                body = body.child(section(theme, "TAGGED vs UNTAGGED"));
                body = body.child(proportion_bar(
                    theme,
                    &[
                        (
                            "Tagged".to_string(),
                            stats.notes - stats.untagged,
                            theme.accent,
                        ),
                        ("Untagged".to_string(), stats.untagged, theme.warning),
                    ],
                ));
                body = body.child(section(theme, "TOP TAGS — CLICK TO SHOW NOTES"));
                let max_tag = stats
                    .top_tags
                    .iter()
                    .map(|(_, c)| *c)
                    .max()
                    .unwrap_or(1)
                    .max(1);
                for (row, (tag, count)) in stats.top_tags.iter().enumerate() {
                    let tag_click = tag.clone();
                    body = body.child(
                        shell::item(theme, ("stats-tag", row))
                            .h(px(shell::TREE_ROW))
                            .items_center()
                            .gap(px(theme::layout::space_8()))
                            .px(px(theme::layout::space_8()))
                            .child(
                                gpui::div()
                                    .w(px(theme::layout::WIDTH_200))
                                    .flex_none()
                                    .child(row_label(theme, format!("#{tag}"))),
                            )
                            .child(
                                gpui::div()
                                    .w(px((360.0 * *count as f32 / max_tag as f32).max(2.0)))
                                    .h(px(theme::layout::HEIGHT_10))
                                    .flex_none()
                                    .rounded(px(theme::corner::radius(3.0)))
                                    .bg(theme.accent),
                            )
                            .child(shell::text(
                                TextStyle::Caption,
                                theme.text_faint,
                                format!("{count}"),
                            ))
                            .tooltip(|window, cx| {
                                Tooltip::text("Show notes with this tag", window, cx)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.selected_tag = Some(tag_click.clone());
                                this.show_in_left(LeftView::Tags, cx);
                            })),
                    );
                }
                if !stats.tag_pairs.is_empty() {
                    body = body.child(section(theme, "TAGS THAT APPEAR TOGETHER"));
                    body = body.child(hbars(
                        theme,
                        &stats
                            .tag_pairs
                            .iter()
                            .map(|(a, b, c)| (format!("#{a} + #{b}"), *c, format!("{c} notes")))
                            .collect::<Vec<_>>(),
                        theme.success,
                    ));
                }
                body = body.child(section(theme, "PROPERTY USAGE"));
                body = body.child(hbars(
                    theme,
                    &stats
                        .property_usage
                        .iter()
                        .map(|(k, c)| (k.clone(), *c, format!("{c} notes")))
                        .collect::<Vec<_>>(),
                    theme.accent,
                ));
            }
            crate::organise::StatsTab::Health => {
                body = body.child(cards(vec![
                    ("Empty notes", fmt_num(stats.empty_notes.len())),
                    ("Stub notes (<50 words)", fmt_num(stats.stub_notes.len())),
                    ("Broken links", fmt_num(stats.broken_links)),
                    ("Orphan notes", fmt_num(reports.orphans.len())),
                    ("Duplicate titles", fmt_num(stats.duplicate_groups)),
                    ("Stale >90 days", fmt_num(stats.stale_90)),
                    ("Stale >180 days", fmt_num(stats.stale_180.len())),
                    ("Untagged notes", fmt_num(stats.untagged)),
                ]));
                body = body.child(shell::text(
                    TextStyle::Caption,
                    theme.text_faint,
                    "Every row opens the note — work through a list and it shrinks on refresh.",
                ));
                body = body.child(section(theme, "BROKEN LINKS"));
                body = body.child(self.stats_note_rows(theme, &stats.broken, "health-broken", cx));
                body = body.child(section(theme, "EMPTY NOTES"));
                body =
                    body.child(self.stats_note_rows(theme, &stats.empty_notes, "health-empty", cx));
                body = body.child(section(theme, "STUB NOTES (<50 WORDS)"));
                body =
                    body.child(self.stats_note_rows(theme, &stats.stub_notes, "health-stub", cx));
                body = body.child(section(theme, "DUPLICATE TITLES — AMBIGUOUS WIKILINKS"));
                body =
                    body.child(self.stats_note_rows(theme, &stats.duplicates, "health-dupes", cx));
                body = body.child(section(theme, "ORPHAN NOTES"));
                body =
                    body.child(self.stats_note_rows(theme, &stats.orphans, "health-orphans", cx));
                body = body.child(section(theme, "STALEST NOTES (>180 DAYS)"));
                body =
                    body.child(self.stats_note_rows(theme, &stats.stale_180, "health-stale", cx));
                if !stats.largest_attachments.is_empty() {
                    body = body.child(section(theme, "LARGEST ATTACHMENTS"));
                    body = body.child(hbars(
                        theme,
                        &stats
                            .largest_attachments
                            .iter()
                            .map(|(name, _, size)| (name.clone(), *size as usize, fmt_bytes(*size)))
                            .collect::<Vec<_>>(),
                        theme.warning,
                    ));
                }
            }
        }

        stack::column()
            .flex_1()
            .min_h_0()
            .child(
                scroll::pane("bezel-vault-stats", Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .child(gpui::div().flex().justify_center().w_full().child(body)),
            )
            .into_any_element()
    }

    /// Clickable note rows for analytics lists (open on click).
    fn stats_note_rows(
        &self,
        theme: &Theme,
        rows: &[crate::organise::NoteRow],
        id_prefix: &'static str,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let mut column = stack::column().gap(px(theme::layout::space_2()));
        if rows.is_empty() {
            return column.child(shell::hint(theme, "None. 🎉"));
        }
        for (row, (title, path, detail)) in rows.iter().enumerate() {
            let path = path.clone();
            column = column.child(
                shell::item(theme, (id_prefix, row))
                    .h(px(shell::TREE_ROW))
                    .items_center()
                    .gap(px(theme::layout::space_8()))
                    .px(px(theme::layout::space_8()))
                    .child(row_label(theme, title.clone()))
                    .child(shell::text(
                        TextStyle::Caption,
                        theme.text_faint,
                        detail.clone(),
                    ))
                    .tooltip(|window, cx| Tooltip::text("Open note", window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_path(&path, cx))),
            );
        }
        column
    }

    // ---- tag rename / merge ------------------------------------------------------

    /// Open the rename dialog for `tag`. Candidate contents are
    /// snapshotted now for the live preview; confirming re-reads
    /// every note fresh, so edits made while the dialog is up are
    /// rewritten as they stand, never from the stale snapshot.
    pub(super) fn open_tag_rename(&mut self, tag: String, cx: &mut Context<Self>) {
        let per_note = self.note_tags();
        let mut candidates = Vec::new();
        for (index, tags) in per_note.iter().enumerate() {
            if !tags.iter().any(|t| crate::tags::matches(t, &tag)) {
                continue;
            }
            self.commit(index, cx);
            let contents = if self.dirty.contains(&index) || self.notes[index].path.is_none() {
                self.notes[index].full_source()
            } else if let Some(path) = self.notes[index].path.clone() {
                std::fs::read_to_string(&path).unwrap_or_else(|_| self.notes[index].full_source())
            } else {
                self.notes[index].full_source()
            };
            candidates.push((index, self.notes[index].title.clone(), contents));
        }
        if candidates.is_empty() {
            self.show_notice(format!("No notes carry #{tag}"), cx);
            return;
        }
        let field = cx.new(|cx| {
            let mut field = TextField::new(cx).with_placeholder("New tag name");
            field.set_content(tag.clone(), cx);
            field
        });
        cx.subscribe(&field, |_, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                cx.notify();
            }
        })
        .detach();
        self.tag_rename = Some(TagRenameDialog {
            old: tag,
            field,
            candidates,
        });
        cx.notify();
    }

    pub(super) fn render_tag_rename(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(dialog) = self.tag_rename.as_ref() else {
            return gpui::div().into_any_element();
        };
        let typed = dialog.field.read(cx).content().to_string();
        let validation = crate::organise::validate_tag(&typed);
        let (preview, valid) = match &validation {
            Ok(new_tag) if !new_tag.eq_ignore_ascii_case(&dialog.old) => {
                let mut notes = 0usize;
                let mut occurrences = 0usize;
                let mut names: Vec<String> = Vec::new();
                for (_, title, contents) in &dialog.candidates {
                    let count =
                        crate::organise::preview_tag_rewrite(contents, &dialog.old, new_tag);
                    if count > 0 {
                        notes += 1;
                        occurrences += count;
                        if names.len() < 6 {
                            names.push(title.clone());
                        }
                    }
                }
                let merges = self
                    .tags_data()
                    .0
                    .iter()
                    .flatten()
                    .any(|tag| tag.eq_ignore_ascii_case(new_tag));
                let mut text = format!(
                    "{occurrences} occurrence(s) in {notes} note(s) will change: {}",
                    names.join(", ")
                );
                if notes > names.len() {
                    text.push_str(&format!(" and {} more", notes - names.len()));
                }
                if merges {
                    text.push_str(&format!(
                        ". #{new_tag} already exists — this merges the two tags."
                    ));
                }
                text.push_str(
                    ". Nested tags move too; frontmatter and inline tags are rewritten, code is left alone. Unsaved notes stay unsaved.",
                );
                (text, occurrences > 0)
            }
            Ok(_) => ("Enter a different tag name.".to_string(), false),
            Err(error) => (error.clone(), false),
        };
        let hover = theme.element_hover;
        let card = gpui::div()
            .id("tag-rename-card")
            .w(px(theme::layout::WIDTH_460))
            .rounded(px(theme::corner::radius(12.0)))
            .border_1()
            .border_color(theme.border)
            .bg(theme.modal_bg())
            .shadow(theme::hig::Elevation::Dialog.shadows())
            .p(px(theme::layout::space_20()))
            .flex()
            .flex_col()
            .gap(px(theme::layout::space_12()))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_HEADLINE)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .child(format!("Rename #{} across the vault", dialog.old)),
            )
            .child(dialog.field.clone())
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text_muted)
                    .child(preview),
            )
            .child(
                stack::row()
                    .justify_end()
                    .gap(px(theme::layout::space_8()))
                    .child(
                        gpui::div()
                            .id("tag-rename-cancel")
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_7()))
                            .rounded(px(theme::corner::radius(8.0)))
                            .border_1()
                            .border_color(theme.border)
                            .hover(move |style| style.bg(hover))
                            .cursor_pointer()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text)
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.tag_rename = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        gpui::div()
                            .id("tag-rename-confirm")
                            .px(px(theme::layout::space_14()))
                            .py(px(theme::layout::space_7()))
                            .rounded(px(theme::corner::radius(8.0)))
                            .bg(if valid {
                                theme.accent
                            } else {
                                theme.element_hover
                            })
                            .cursor_pointer()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if valid {
                                theme.on_accent
                            } else {
                                theme.text_faint
                            })
                            .child("Rename tag")
                            .tooltip(|window, cx| {
                                Tooltip::text(
                                    "Rewrite this tag in every note (preview above)",
                                    window,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(|this, _, _, cx| this.confirm_tag_rename(cx))),
                    ),
            );
        gpui::div()
            .id("tag-rename-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(theme.scrim())
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.tag_rename = None;
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(card)
            .into_any_element()
    }

    fn confirm_tag_rename(&mut self, cx: &mut Context<Self>) {
        let Some(dialog) = self.tag_rename.take() else {
            return;
        };
        let typed = dialog.field.read(cx).content().to_string();
        let new_tag = match crate::organise::validate_tag(&typed) {
            Ok(tag) if !tag.eq_ignore_ascii_case(&dialog.old) => tag,
            Ok(_) => {
                self.show_notice("Enter a different tag name", cx);
                return;
            }
            Err(error) => {
                self.show_notice(error, cx);
                return;
            }
        };
        // Fresh candidates: the vault may have moved while the
        // dialog was up.
        let per_note = self.note_tags();
        let candidates: Vec<usize> = per_note
            .iter()
            .enumerate()
            .filter(|(_, tags)| tags.iter().any(|t| crate::tags::matches(t, &dialog.old)))
            .map(|(index, _)| index)
            .collect();
        let mut changed_notes = 0usize;
        let mut changed_occurrences = 0usize;
        let mut problems: Vec<String> = Vec::new();
        for note in candidates {
            match self.rewrite_tag_in_note(note, &dialog.old, &new_tag, cx) {
                Ok(0) => {}
                Ok(count) => {
                    changed_notes += 1;
                    changed_occurrences += count;
                }
                Err(problem) => problems.push(problem),
            }
        }
        if let Some(selected) = &self.selected_tag
            && crate::tags::matches(selected, &dialog.old)
        {
            let suffix = &selected[dialog.old.len().min(selected.len())..];
            self.selected_tag = Some(format!("{new_tag}{suffix}"));
        }
        *self.tags_cache.borrow_mut() = None;
        if problems.is_empty() {
            self.show_notice(
                format!(
                    "Renamed #{} to #{new_tag}: {changed_occurrences} occurrence(s) in {changed_notes} note(s)",
                    dialog.old
                ),
                cx,
            );
        } else {
            self.set_status(
                format!(
                    "Renamed #{} in {changed_notes} note(s), but: {}",
                    dialog.old,
                    problems.join("; ")
                ),
                true,
            );
            cx.notify();
        }
        self.schedule_recovery_sync(cx);
        self.refresh_git_status(cx);
    }

    /// Rewrite one note's tag. Dirty buffers change in memory only;
    /// clean notes are snapshotted and written atomically; a clean
    /// buffer whose file changed on disk is skipped.
    fn rewrite_tag_in_note(
        &mut self,
        note: usize,
        old: &str,
        new_tag: &str,
        cx: &mut Context<Self>,
    ) -> Result<usize, String> {
        self.commit(note, cx);
        let dirty = self.dirty.contains(&note);
        let path = self.notes.get(note).and_then(|n| n.path.clone());
        let loaded = self.open.contains_key(&note)
            || dirty
            || self
                .notes
                .get(note)
                .is_some_and(|n| !n.source.is_empty() || n.frontmatter.is_some());
        let contents = if loaded || path.is_none() {
            self.notes[note].full_source()
        } else {
            let path = path.clone().unwrap_or_default();
            std::fs::read_to_string(&path)
                .map_err(|error| format!("{}: {error}", path.display()))?
        };
        let Some((rewritten, count)) = crate::organise::rewrite_tag(&contents, old, new_tag) else {
            return Ok(0);
        };
        if dirty || path.is_none() {
            let (frontmatter, body) = frontmatter::split(&rewritten);
            self.notes[note].frontmatter = frontmatter;
            self.notes[note].source = body.clone();
            self.reload_open_document(note, &body, cx);
            if !dirty {
                // File-less note: it is only in memory; mark dirty so
                // recovery keeps the rewrite.
                self.on_note_edited(note, cx);
            }
            return Ok(count);
        }
        let path = path.unwrap_or_default();
        if loaded
            && let Some(baseline) = self.disk_hashes.get(&path).copied()
            && crate::watcher::disk_hash(&path) != Some(baseline)
        {
            return Err(format!(
                "{} changed on disk; its tags were left alone",
                path.display()
            ));
        }
        self.snapshot_previous_version(&path, &contents);
        self.write_rewritten_file(&path, &rewritten)?;
        if loaded {
            let (frontmatter, body) = frontmatter::split(&rewritten);
            self.notes[note].frontmatter = frontmatter;
            self.notes[note].source = body.clone();
            self.index_note_content(note);
            self.reload_open_document(note, &body, cx);
        } else {
            self.index_path_from_disk(&path);
        }
        Ok(count)
    }

    // ---- note composer -----------------------------------------------------------

    /// Active note + body + selection byte range on the markdown
    /// source (the `insert_text_at_caret` mapping).
    pub(super) fn selection_range(
        &self,
        cx: &Context<Self>,
    ) -> Option<(usize, String, usize, usize)> {
        let note = self.active_note()?;
        let open = self.open.get(&note)?;
        let document = open.document.clone();
        let editor = open.editor.clone();
        let mode = editor.read(cx).mode();
        let selection = editor.read(cx).selection();
        let (source, start, end) = match mode {
            Mode::Source | Mode::LivePreview => (
                document.read(cx).source(),
                selection.anchor.offset,
                selection.head.offset,
            ),
            Mode::Blocks => {
                let marks = <App as markdown::AppExt>::marks(cx);
                let (source, offsets) = markdown::serialize_at_many(
                    document.read(cx).doc(),
                    &[selection.anchor, selection.head],
                    &marks,
                );
                let end_of_source = source.len();
                (
                    source,
                    offsets.first().copied().flatten().unwrap_or(end_of_source),
                    offsets.get(1).copied().flatten().unwrap_or(end_of_source),
                )
            }
        };
        let (low, high) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        Some((
            note,
            source.clone(),
            low.min(source.len()),
            high.min(source.len()),
        ))
    }

    /// Extract the selection into a new note, leaving a wikilink
    /// behind. The new note is created first; the source is only
    /// touched once that succeeded, and its previous version is
    /// snapshotted before the buffer changes.
    pub(super) fn extract_selection_to_note(&mut self, cx: &mut Context<Self>) {
        let Some((note, source, low, high)) = self.selection_range(cx) else {
            self.show_notice("Open a note and select text to extract", cx);
            return;
        };
        let selection = source[low..high].to_string();
        if selection.trim().is_empty() {
            self.show_notice("Select the text to extract first", cx);
            return;
        }
        let title = crate::organise::extract_title(&selection, "Extracted note");
        let dir = self.note_dir(note);
        let created = match (self.vault_path.clone(), dir) {
            (Some(_), Some(dir)) => {
                let selection_for_file = &selection;
                self.create_note_file(&dir, cx, |attempt| {
                    let stem = if attempt == 0 {
                        title.clone()
                    } else {
                        format!("{title} {attempt}")
                    };
                    let contents = crate::organise::extracted_note_body(&stem, selection_for_file);
                    (stem, contents)
                })
            }
            _ => {
                // No vault: the extracted note lives in memory.
                let id = self.notes.len();
                self.notes.push(Note {
                    id: NoteId::next(),
                    title: title.clone(),
                    source: crate::organise::extracted_note_body(&title, &selection),
                    frontmatter: None,
                    folder: None,
                    path: None,
                });
                Ok((id, title.clone()))
            }
        };
        let (new_note, stem) = match created {
            Ok(created) => created,
            Err(error) => {
                self.show_notice(format!("Could not extract: {error}"), cx);
                return;
            }
        };
        self.commit(note, cx);
        if let Some(path) = self.notes[note].path.clone() {
            let previous = self.notes[note].full_source();
            self.snapshot_previous_version(&path, &previous);
        }
        let new_body = crate::organise::body_with_link_left(&source, low, high, &stem);
        self.notes[note].source = new_body.clone();
        self.reload_open_document(note, &new_body, cx);
        self.on_note_edited(note, cx);
        self.show(new_note, cx);
        self.show_notice(
            format!("Extracted selection to [[{stem}]]; link left in the original"),
            cx,
        );
    }

    /// Split the active note at its headings into one note per
    /// section; the original keeps its preamble plus links to the
    /// new notes. Section notes are created first — on any failure
    /// the original is untouched and the notice says what was made.
    pub(super) fn split_note_by_headings(&mut self, cx: &mut Context<Self>) {
        let Some(note) = self.active_note() else {
            self.show_notice("Open a note to split", cx);
            return;
        };
        self.commit(note, cx);
        self.ensure_loaded(note);
        let body = self.notes[note].source.clone();
        let Some(plan) = crate::organise::plan_split(&body) else {
            self.show_notice(
                "Nothing to split: the note needs at least two headings at the same level (H2 or deeper)",
                cx,
            );
            return;
        };
        let Some(dir) = self.note_dir(note) else {
            self.show_notice("Open a vault before splitting a note", cx);
            return;
        };
        if self.vault_path.is_none() {
            self.show_notice("Open a vault before splitting a note", cx);
            return;
        }
        let mut created_titles: Vec<String> = Vec::new();
        for section in &plan.sections {
            let section_body = section.body.clone();
            let base = section.title.clone();
            match self.create_note_file(&dir, cx, |attempt| {
                let stem = if attempt == 0 {
                    base.clone()
                } else {
                    format!("{base} {attempt}")
                };
                (stem, section_body.clone())
            }) {
                Ok((_, stem)) => created_titles.push(stem),
                Err(error) => {
                    self.show_notice(
                        format!(
                            "Split stopped after {} note(s); the original is untouched: {error}",
                            created_titles.len()
                        ),
                        cx,
                    );
                    return;
                }
            }
        }
        if let Some(path) = self.notes[note].path.clone() {
            let previous = self.notes[note].full_source();
            self.snapshot_previous_version(&path, &previous);
        }
        let new_body = crate::organise::split_index_body(&plan.preamble, &created_titles);
        self.notes[note].source = new_body.clone();
        self.reload_open_document(note, &new_body, cx);
        self.on_note_edited(note, cx);
        self.show_notice(
            format!(
                "Split into {} notes at H{} headings; links left in the original",
                created_titles.len(),
                plan.level
            ),
            cx,
        );
    }

    // ---- random note ---------------------------------------------------------------

    fn random_seed(&self) -> u64 {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        nanos ^ (self.notes.len() as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
    }

    /// Open a random note from the vault (never the active one when
    /// there is a choice).
    pub(super) fn open_random_note(&mut self, cx: &mut Context<Self>) {
        if self.notes.is_empty() {
            self.show_notice("No notes in the vault yet", cx);
            return;
        }
        let active = self.active_note();
        let Some(pick) = crate::organise::pick_random(self.random_seed(), self.notes.len(), active)
        else {
            return;
        };
        self.show(pick, cx);
    }

    /// Open a random note from the current search results.
    pub(super) fn open_random_from_search(&mut self, cx: &mut Context<Self>) {
        if self.filter.trim().is_empty() {
            self.show_notice("Search first, then pick a random result", cx);
            return;
        }
        let candidates: Vec<usize> = match self.search_results() {
            Ok(results) => results
                .into_iter()
                .filter_map(|(_, target)| match target {
                    SearchTarget::Note(note) => Some(note),
                    SearchTarget::Pdf(_) => None,
                })
                .collect(),
            Err(error) => {
                self.show_notice(error, cx);
                return;
            }
        };
        if candidates.is_empty() {
            self.show_notice("No search results to pick from", cx);
            return;
        }
        let active = self.active_note();
        let exclude = active.and_then(|note| candidates.iter().position(|c| *c == note));
        let Some(pick) =
            crate::organise::pick_random(self.random_seed(), candidates.len(), exclude)
        else {
            return;
        };
        self.show(candidates[pick], cx);
    }
}
