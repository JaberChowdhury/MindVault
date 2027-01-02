//! Live MCP log modal (MD, 2026-12-23): structured tail of
//! `<vault>/.mindvault/mcp-log.jsonl`, written by the `mindvault-mcp`
//! server process on every request (see `mcp_log.rs`). Opened from
//! Settings → General → MCP server → View log, the `open-mcp-log`
//! command, or the status-bar MCP indicator.
//!
//! Cleaner than a raw log dump: one row per call (time, tool, client,
//! duration, status, tier), expandable pretty-JSON arguments/result,
//! text filter, errors-only, pause, clear, copy, export, auto-scroll.

use super::*;
use crate::mcp_log::{self, McpLogEntry};

pub(super) struct McpLogPane {
    entries: Vec<McpLogEntry>,
    filter: Entity<TextField>,
    errors_only: bool,
    paused: bool,
    auto_scroll: bool,
    expanded: std::collections::HashSet<usize>,
    fingerprint: (u64, Option<std::time::SystemTime>),
    scroll: ScrollHandle,
    /// Bumped on open/close so a stale poll loop stops itself.
    generation: u64,
}

impl NotesApp {
    pub(crate) fn open_mcp_log(&mut self, cx: &mut Context<Self>) {
        let filter = cx.new(|cx| {
            TextField::new(cx).with_placeholder("Filter tool, client, arguments, result…")
        });
        cx.subscribe(&filter, |_, _, _, cx| cx.notify()).detach();
        let generation = self.mcp_log_generation.wrapping_add(1);
        self.mcp_log_generation = generation;
        let entries = self
            .vault_path
            .as_deref()
            .map(|vault| mcp_log::read_tail(vault, 500))
            .unwrap_or_default();
        let fingerprint = self
            .vault_path
            .as_deref()
            .map(mcp_log::fingerprint)
            .unwrap_or((0, None));
        self.mcp_log = Some(McpLogPane {
            entries,
            filter,
            errors_only: false,
            paused: false,
            auto_scroll: true,
            expanded: std::collections::HashSet::new(),
            fingerprint,
            scroll: ScrollHandle::new(),
            generation,
        });
        // Live tail: poll the log file twice a second while open.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(500))
                    .await;
                let keep_going = this
                    .update(cx, |this, cx| this.poll_mcp_log(generation, cx))
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    /// Screenshot seed: realistic entries, one expanded, in memory.
    pub(super) fn seed_mcp_log_shot(&mut self) {
        let entry = |time: &str,
                     tool: &str,
                     tier: &str,
                     duration_ms: u64,
                     status: &str,
                     args: &str,
                     result: &str| McpLogEntry {
            time: time.to_string(),
            tool: tool.to_string(),
            client: Some("claude-code 2.1".to_string()),
            duration_ms,
            status: status.to_string(),
            tier: Some(tier.to_string()),
            args: Some(args.to_string()),
            result: Some(result.to_string()),
        };
        if let Some(pane) = &mut self.mcp_log {
            pane.entries = vec![
                entry(
                    "2026-12-23T23:31:02+06:00",
                    "initialize",
                    "read",
                    3,
                    "ok",
                    "{}",
                    "{\"tiers\": \"read+write+destructive+admin\"}",
                ),
                entry(
                    "2026-12-23T23:31:05+06:00",
                    "search_notes",
                    "read",
                    42,
                    "ok",
                    "{\n  \"query\": \"release plan\"\n}",
                    "{\n  \"total\": 3,\n  \"results\": [\n    { \"path\": \"Projects/Plan.md\", \"score\": 4.21 }\n  ]\n}",
                ),
                entry(
                    "2026-12-23T23:31:09+06:00",
                    "todo_add_card",
                    "write",
                    18,
                    "ok",
                    "{\n  \"path\": \"Release.todo\",\n  \"title\": \"Ship v0.0.4\",\n  \"priority\": \"high\"\n}",
                    "{\n  \"card_id\": \"card-9f31ac\",\n  \"column_id\": \"col-12ab\"\n}",
                ),
                entry(
                    "2026-12-23T23:31:14+06:00",
                    "delete_note",
                    "destructive",
                    6,
                    "error",
                    "{\n  \"path\": \"Scratch.md\"\n}",
                    "the destructive tier is disabled for this vault",
                ),
                entry(
                    "2026-12-23T23:31:20+06:00",
                    "command_execute",
                    "admin",
                    11,
                    "ok",
                    "{\n  \"command\": \"open-graph\"\n}",
                    "{\n  \"dispatched\": true\n}",
                ),
            ];
            pane.expanded.insert(1);
        }
    }

    fn poll_mcp_log(&mut self, generation: u64, cx: &mut Context<Self>) -> bool {
        let Some(pane) = &mut self.mcp_log else {
            return false;
        };
        if pane.generation != generation {
            return false;
        }
        if pane.paused {
            return true;
        }
        let Some(vault) = self.vault_path.clone() else {
            return true;
        };
        let fingerprint = mcp_log::fingerprint(&vault);
        if fingerprint != pane.fingerprint {
            pane.fingerprint = fingerprint;
            pane.entries = mcp_log::read_tail(&vault, 500);
            if pane.auto_scroll {
                let max = pane.scroll.max_offset();
                pane.scroll
                    .set_offset(gpui::point(px(theme::layout::LENGTH_0), -max.y));
            }
            cx.notify();
        }
        true
    }

    pub(super) fn close_mcp_log(&mut self, cx: &mut Context<Self>) {
        if self.mcp_log.take().is_some() {
            self.mcp_log_generation = self.mcp_log_generation.wrapping_add(1);
            self.refocus_editor();
            cx.notify();
        }
    }

    fn mcp_log_visible(&self, cx: &Context<Self>) -> Vec<(usize, McpLogEntry)> {
        let Some(pane) = &self.mcp_log else {
            return Vec::new();
        };
        let query = pane.filter.read(cx).content().to_string();
        pane.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| !pane.errors_only || entry.is_error())
            .filter(|(_, entry)| entry.matches(&query))
            .map(|(index, entry)| (index, entry.clone()))
            .collect()
    }

    pub(super) fn render_mcp_log(&mut self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(pane) = &self.mcp_log else {
            return gpui::div().into_any_element();
        };
        let painter = self.painter;
        let paused = pane.paused;
        let errors_only = pane.errors_only;
        let auto_scroll = pane.auto_scroll;
        let total = pane.entries.len();
        let errors = pane.entries.iter().filter(|entry| entry.is_error()).count();
        let filter = pane.filter.clone();
        let scroll = pane.scroll.clone();
        let expanded = pane.expanded.clone();
        let visible = self.mcp_log_visible(cx);

        let chip =
            |id: &'static str,
             label: String,
             active: bool,
             on_click: Box<dyn Fn(&mut NotesApp, &mut Context<NotesApp>)>| {
                let bg = if active {
                    theme.accent
                } else {
                    theme.surface_raised
                };
                let fg = if active {
                    theme.on_accent
                } else {
                    theme.text_muted
                };
                gpui::div()
                    .id(id)
                    .flex_none()
                    .px(px(theme::layout::space_10()))
                    .py(px(theme::layout::space_5()))
                    .rounded(px(theme::layout::RADIUS_PILL))
                    .bg(bg)
                    .border_1()
                    .border_color(theme.border_faint)
                    .text_size(crate::ui_tokens::TEXT_SMALL)
                    .text_color(fg)
                    .cursor_pointer()
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| on_click(this, cx)))
                    .into_any_element()
            };

        let toolbar = stack::row()
            .flex_none()
            .items_center()
            .gap(px(theme::layout::space_8()))
            .px(px(theme::layout::space_16()))
            .py(px(theme::layout::space_10()))
            .border_b_1()
            .border_color(theme.border_faint)
            .child(gpui::div().flex_1().min_w_0().child(filter))
            .child(chip(
                "mcp-log-errors",
                format!("Errors ({errors})"),
                errors_only,
                Box::new(|this, cx| {
                    if let Some(pane) = &mut this.mcp_log {
                        pane.errors_only = !pane.errors_only;
                    }
                    cx.notify();
                }),
            ))
            .child(chip(
                "mcp-log-pause",
                if paused {
                    "Resume".to_string()
                } else {
                    "Pause".to_string()
                },
                paused,
                Box::new(|this, cx| {
                    if let Some(pane) = &mut this.mcp_log {
                        pane.paused = !pane.paused;
                    }
                    cx.notify();
                }),
            ))
            .child(chip(
                "mcp-log-autoscroll",
                "Auto-scroll".to_string(),
                auto_scroll,
                Box::new(|this, cx| {
                    if let Some(pane) = &mut this.mcp_log {
                        pane.auto_scroll = !pane.auto_scroll;
                    }
                    cx.notify();
                }),
            ))
            .child(chip(
                "mcp-log-copy",
                "Copy".to_string(),
                false,
                Box::new(|this, cx| {
                    let entries: Vec<McpLogEntry> = this
                        .mcp_log_visible(cx)
                        .into_iter()
                        .map(|(_, entry)| entry)
                        .collect();
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(mcp_log::export_json(
                        &entries,
                    )));
                    this.show_notice("MCP log copied", cx);
                }),
            ))
            .child(chip(
                "mcp-log-export",
                "Export".to_string(),
                false,
                Box::new(|this, cx| {
                    let Some(vault) = this.vault_path.clone() else {
                        return;
                    };
                    let entries: Vec<McpLogEntry> = this
                        .mcp_log_visible(cx)
                        .into_iter()
                        .map(|(_, entry)| entry)
                        .collect();
                    let path = vault.join("mcp-log-export.json");
                    match crate::save::atomic_write(&path, &mcp_log::export_json(&entries)) {
                        Ok(()) => {
                            this.show_notice(format!("MCP log exported to {}", path.display()), cx)
                        }
                        Err(error) => this.show_notice(format!("Export failed: {error}"), cx),
                    }
                }),
            ))
            .child(chip(
                "mcp-log-clear",
                "Clear".to_string(),
                false,
                Box::new(|this, cx| {
                    if let Some(vault) = this.vault_path.clone() {
                        match mcp_log::clear(&vault) {
                            Ok(()) => {
                                if let Some(pane) = &mut this.mcp_log {
                                    pane.entries.clear();
                                    pane.expanded.clear();
                                    pane.fingerprint = mcp_log::fingerprint(&vault);
                                }
                            }
                            Err(error) => this.show_notice(error, cx),
                        }
                    }
                    cx.notify();
                }),
            ));

        let mut rows = stack::column()
            .gap(px(theme::layout::space_2()))
            .p(px(theme::layout::space_8()));
        if visible.is_empty() {
            rows = rows.child(
                stack::column()
                    .items_center()
                    .gap(px(theme::layout::space_6()))
                    .py(px(theme::layout::space_48()))
                    .child(
                        theme
                            .icon(glyph::Plug)
                            .size(px(theme::layout::SIZE_28))
                            .text_color(theme.text_faint),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_BODY)
                            .text_color(theme.text_muted)
                            .child(if total == 0 {
                                "No MCP activity yet"
                            } else {
                                "No entries match the filter"
                            }),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_faint)
                            .child("Tool calls from connected MCP clients will appear here live."),
                    ),
            );
        }
        for (index, entry) in visible {
            let is_expanded = expanded.contains(&index);
            let status_color = if entry.is_error() {
                theme.danger
            } else {
                theme.success
            };
            let time = entry
                .time
                .split('T')
                .nth(1)
                .unwrap_or(&entry.time)
                .chars()
                .take(8)
                .collect::<String>();
            let mut row = stack::column()
                .rounded(px(theme::layout::RADIUS_8))
                .border_1()
                .border_color(theme.border_faint)
                .bg(theme.surface_raised)
                .child(
                    stack::row()
                        .id(SharedString::from(format!("mcp-log-row-{index}")))
                        .items_center()
                        .gap(px(theme::layout::space_10()))
                        .px(px(theme::layout::space_12()))
                        .py(px(theme::layout::space_8()))
                        .cursor_pointer()
                        .child(
                            gpui::div()
                                .flex_none()
                                .w(px(theme::layout::WIDTH_8))
                                .h(px(theme::layout::HEIGHT_8))
                                .rounded(px(theme::layout::RADIUS_PILL))
                                .bg(status_color),
                        )
                        .child(
                            gpui::div()
                                .flex_none()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text_faint)
                                .child(time),
                        )
                        .child(
                            gpui::div()
                                .flex_none()
                                .text_size(crate::ui_tokens::TEXT_BODY)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(entry.tool.clone()),
                        )
                        .when_some(entry.tier.clone(), |row, tier| {
                            row.child(
                                gpui::div()
                                    .flex_none()
                                    .px(px(theme::layout::space_6()))
                                    .py(px(theme::layout::space_1()))
                                    .rounded(px(theme::layout::RADIUS_PILL))
                                    .bg(theme.surface)
                                    .text_size(crate::ui_tokens::TEXT_SMALL)
                                    .text_color(theme.text_muted)
                                    .child(tier),
                            )
                        })
                        .child(
                            gpui::div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text_muted)
                                .child(entry.client.clone().unwrap_or_default()),
                        )
                        .child(
                            gpui::div()
                                .flex_none()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text_faint)
                                .child(format!("{} ms", entry.duration_ms)),
                        )
                        .child(
                            theme
                                .icon(if is_expanded {
                                    glyph::ChevronDown
                                } else {
                                    glyph::ChevronRight
                                })
                                .size(crate::ui_tokens::icon_12())
                                .text_color(theme.text_faint),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(pane) = &mut this.mcp_log {
                                if !pane.expanded.remove(&index) {
                                    pane.expanded.insert(index);
                                }
                            }
                            cx.notify();
                        })),
                );
            if is_expanded {
                let detail = |label: &'static str, text: &str| {
                    stack::column()
                        .gap(px(theme::layout::space_4()))
                        .px(px(theme::layout::space_12()))
                        .pb(px(theme::layout::space_10()))
                        .child(
                            gpui::div()
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .font_weight(gpui::FontWeight::SEMIBOLD)
                                .text_color(theme.text_muted)
                                .child(label),
                        )
                        .child(
                            gpui::div()
                                .p(px(theme::layout::space_10()))
                                .rounded(px(theme::layout::RADIUS_6))
                                .bg(theme.surface)
                                .border_1()
                                .border_color(theme.border_faint)
                                .text_size(crate::ui_tokens::TEXT_SMALL)
                                .text_color(theme.text)
                                .child(text.to_string()),
                        )
                };
                if let Some(args) = &entry.args {
                    row = row.child(detail("Arguments", args));
                }
                if let Some(result) = &entry.result {
                    row = row.child(detail(
                        if entry.is_error() { "Error" } else { "Result" },
                        result,
                    ));
                }
            }
            rows = rows.child(row);
        }

        let close = crate::modal::close_button(theme, painter, "mcp-log-close", "Close (Esc)")
            .on_click(cx.listener(|this, _, _, cx| this.close_mcp_log(cx)));
        let card = crate::modal::card(theme)
            .w(px(theme::layout::WIDTH_860))
            // Compact windows: never wider/taller than the window.
            .max_w_full()
            .max_h_full()
            .h(px(theme::layout::HEIGHT_640))
            .child(crate::modal::topbar(
                theme,
                &format!("MCP log — {total} calls, {errors} errors"),
                close,
            ))
            .child(toolbar)
            .child(
                ui::scroll::pane("mcp-log-list", ui::scroll::Axes::Vertical)
                    .flex_1()
                    .min_h_0()
                    .track_scroll(&scroll)
                    .child(rows),
            );

        crate::modal::backdrop(theme, "mcp-log-overlay")
            .occlude()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.close_mcp_log(cx)),
            )
            .on_scroll(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                gpui::div()
                    .key_context(super::DIALOG_CONTEXT)
                    .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(card),
            )
            .into_any_element()
    }
}
