//! Formatting toolbar (Wave 11, Editing Toolbar parity): a
//! toggleable bar above the editor whose buttons run the same
//! registered formatting commands as the palette, lit from the
//! Bezel editor's own [`editor::Formatting`] snapshot so the bar,
//! the editor chords and the slash menu can never disagree.
//! Hidden in reading view (nothing to format) and when toggled
//! off; in source mode it stays visible but disabled with the
//! reason in every tooltip, rather than vanishing without a word.

use super::*;

/// One toolbar button: command id, label, glyph, lit?, and the
/// editor chord to name in the tooltip where the editor owns one.
struct Tool {
    id: &'static str,
    label: &'static str,
    icon: &'static [u8],
    active: bool,
    chord: Option<&'static str>,
}

impl NotesApp {
    /// The bar, or `None` when it should not paint at all.
    pub(super) fn formatting_bar(
        &self,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.formatting_toolbar {
            return None;
        }
        let open = self.active_open()?;
        if open.view.mode.is_reading() {
            return None;
        }
        let formatting = open.editor.read(cx).formatting();
        let source = formatting.mode == Mode::Source;
        let has = |mark: &markdown::Mark| formatting.marks.contains(mark);
        let block_is = |label: &str| formatting.block.as_deref() == Some(label);
        let primary = if cfg!(target_os = "macos") {
            "Cmd"
        } else {
            "Ctrl"
        };
        // Chord suffixes are the editor's own chords, named in
        // tooltips; the commands themselves ship unbound globally.
        let groups: Vec<Vec<Tool>> = vec![
            vec![
                Tool {
                    id: "heading-1",
                    label: "Heading 1",
                    icon: glyph::Heading1,
                    active: block_is("Heading 1"),
                    chord: None,
                },
                Tool {
                    id: "heading-2",
                    label: "Heading 2",
                    icon: glyph::Heading2,
                    active: block_is("Heading 2"),
                    chord: None,
                },
                Tool {
                    id: "heading-3",
                    label: "Heading 3",
                    icon: glyph::Heading3,
                    active: block_is("Heading 3"),
                    chord: None,
                },
            ],
            vec![
                Tool {
                    id: "toggle-bold",
                    label: "Bold",
                    icon: glyph::Bold,
                    active: has(&markdown::Mark::Bold),
                    chord: Some("B"),
                },
                Tool {
                    id: "toggle-italic",
                    label: "Italic",
                    icon: glyph::Italic,
                    active: has(&markdown::Mark::Italic),
                    chord: Some("I"),
                },
                Tool {
                    id: "toggle-strikethrough",
                    label: "Strikethrough",
                    icon: glyph::Strikethrough,
                    active: has(&markdown::Mark::Strike),
                    chord: Some("Shift+X"),
                },
                Tool {
                    id: "toggle-highlight",
                    label: "Highlight",
                    icon: glyph::Highlighter,
                    active: has(&markdown::Mark::Custom(editor::HIGHLIGHT_MARK.to_string())),
                    chord: Some("Shift+H"),
                },
                Tool {
                    id: "toggle-underline",
                    label: "Underline",
                    icon: glyph::Underline,
                    active: has(&markdown::Mark::Underline),
                    chord: None,
                },
                Tool {
                    id: "toggle-inline-code",
                    label: "Inline code",
                    icon: glyph::Code,
                    active: has(&markdown::Mark::Code),
                    chord: Some("E"),
                },
            ],
            vec![
                Tool {
                    id: "toggle-bullet-list",
                    label: "Bullet list",
                    icon: glyph::List,
                    active: block_is("Bullet"),
                    chord: None,
                },
                Tool {
                    id: "toggle-numbered-list",
                    label: "Numbered list",
                    icon: glyph::ListOrdered,
                    active: block_is("Numbered"),
                    chord: None,
                },
                Tool {
                    id: "toggle-task-list",
                    label: "Task list",
                    icon: glyph::ListChecks,
                    active: block_is("Task"),
                    chord: None,
                },
                Tool {
                    id: "toggle-blockquote",
                    label: "Blockquote",
                    icon: glyph::Quote,
                    active: formatting.quote.is_some(),
                    chord: None,
                },
            ],
            vec![
                Tool {
                    id: "insert-wikilink",
                    label: "Insert wikilink",
                    icon: glyph::Link2,
                    active: false,
                    chord: None,
                },
                Tool {
                    id: "insert-embed",
                    label: "Insert embed",
                    icon: glyph::Paperclip,
                    active: false,
                    chord: None,
                },
            ],
        ];
        let painter = self.painter;
        let mut bar = shell::bar()
            .h(px(theme::layout::HEIGHT_34))
            .gap(px(theme::layout::space_2()))
            .px(px(theme::layout::space_8()))
            .border_b_1()
            .border_color(theme.border_faint);
        // Current block kind, named — the bar says where the caret is.
        bar = bar.child(
            gpui::div()
                .flex_none()
                .min_w(px(theme::layout::WIDTH_64))
                .text_size(crate::ui_tokens::TEXT_LABEL)
                .text_color(theme.text_faint)
                .child(
                    formatting
                        .block
                        .as_ref()
                        .map(|label| label.to_string())
                        .unwrap_or_else(|| "Text".to_string()),
                ),
        );
        for (group_index, group) in groups.into_iter().enumerate() {
            if group_index > 0 {
                bar = bar.child(
                    gpui::div()
                        .flex_none()
                        .w(px(theme::layout::WIDTH_1))
                        .h(px(theme::layout::HEIGHT_18))
                        .mx(px(theme::layout::space_4()))
                        .bg(theme.border_faint),
                );
            }
            for tool in group {
                let tip = if source {
                    format!(
                        "{} — formatting applies in the block editor and live preview",
                        tool.label
                    )
                } else {
                    match tool.chord {
                        Some(chord) => format!("{} ({primary}+{chord})", tool.label),
                        None => tool.label.to_string(),
                    }
                };
                let id = tool.id;
                let mut button = shell::icon(
                    theme,
                    painter,
                    SharedString::from(format!("format-{id}")),
                    tool.icon,
                    tool.active && !source,
                )
                .id(SharedString::from(format!("format-{id}")))
                .w(px(theme::layout::WIDTH_30))
                .h(px(theme::layout::HEIGHT_28))
                .tooltip(move |window, cx| Tooltip::text(tip.clone(), window, cx));
                if !source {
                    button = button.on_click(
                        cx.listener(move |this, _, window, cx| this.run_command(id, window, cx)),
                    );
                }
                bar = bar.child(button);
            }
        }
        if source {
            bar = bar.child(
                gpui::div()
                    .flex_none()
                    .pl(px(theme::layout::space_8()))
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.text_faint)
                    .child("Source mode — switch to the block editor or live preview to format"),
            );
        }
        bar = bar.child(shell::spacer()).child(
            shell::icon(theme, painter, "format-toolbar-hide", glyph::X, false)
                .id("format-toolbar-hide")
                .w(px(theme::layout::WIDTH_30))
                .h(px(theme::layout::HEIGHT_28))
                .tooltip(|window, cx| {
                    Tooltip::text(
                        "Hide formatting toolbar (command palette brings it back)",
                        window,
                        cx,
                    )
                })
                .on_click(cx.listener(|this, _, _, cx| this.toggle_formatting_toolbar(cx))),
        );
        Some(bar.into_any_element())
    }
}
