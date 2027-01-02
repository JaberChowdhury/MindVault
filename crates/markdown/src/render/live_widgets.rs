//! Live preview's widgets: the constructs that paint as a thing rather
//! than as decorated text — a diagram fence, a picture alone on its line,
//! an embed alone on its line.
//!
//! The block renderer already paints all three; this module is the
//! adapter that lets a line of the source stand for one. [`super::live`]
//! decides which lines are widgets and hides the lines a fence widget
//! replaces; what is here parses a sole image or embed off one line and
//! builds the element, reusing the block painters — the fence registry
//! ([`fence::render`], so chart, tasks and dataview fences paint exactly
//! as they do in blocks), the app's embed element, and the picture
//! loading the image block uses. Mermaid is the one exception: its block
//! box caps the height and pans, which is a reading surface's answer; in
//! live preview the diagram stands at full height and a press on it
//! reveals its source, so it paints through
//! `fence::mermaid::render_full` instead.
//!
//! Which fence languages paint is the registry's business, and the
//! registry answers only by painting — there is no list to ask. The
//! languages named in [`fence_paints`] are the ones the installed
//! renderer and the mermaid feature claim; a language a plugin claims
//! dynamically cannot be known before its body lines are hidden, so it
//! keeps its decorated source here rather than collapsing on a guess.

use super::*;

/// A widget standing for a span of the source. Ranges are byte offsets
/// into the whole source, as every live-preview span is.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Widget {
    /// A painted fence: its opening line carries the widget, its body and
    /// closing lines are hidden while it stands.
    Fence {
        language: String,
        /// The fence body's slice of the source.
        code: Range<usize>,
        /// The height its info string states, if any.
        height: Option<u32>,
        /// Opening line through closing line.
        span: Range<usize>,
    },
    /// `![alt|width](url)` alone on its line.
    Image {
        url: String,
        alt: String,
        width: Option<u32>,
        span: Range<usize>,
    },
    /// `![[note]]`, `![[note#heading]]`, `![[image.png]]` alone on its
    /// line: the app's transclusion, picture or placeholder.
    /// Inline `<svg>…</svg>`, one line or many: the diagram paints
    /// at its first line, the rest hide while it stands.
    Svg { span: Range<usize> },
    Embed {
        destination: String,
        display: String,
        /// Past the per-document embed cap: the notice paints instead.
        capped: bool,
        span: Range<usize>,
    },
}

impl Widget {
    pub(super) fn span(&self) -> Range<usize> {
        match self {
            Widget::Fence { span, .. }
            | Widget::Image { span, .. }
            | Widget::Svg { span }
            | Widget::Embed { span, .. } => span.clone(),
        }
    }

    /// What distinguishes this widget in a column height key, beyond its
    /// first line's own text: a fence whose body changed is another
    /// height, and a widget is not the decorated line it replaces.
    pub(super) fn key(&self, code: &str) -> u64 {
        let mut hasher = DefaultHasher::new();
        match self {
            Widget::Fence {
                language,
                code: body,
                height,
                ..
            } => {
                "live-fence".hash(&mut hasher);
                language.hash(&mut hasher);
                code[body.clone()].hash(&mut hasher);
                height.hash(&mut hasher);
            }
            Widget::Image { url, width, .. } => {
                "live-image".hash(&mut hasher);
                url.hash(&mut hasher);
                width.hash(&mut hasher);
            }
            Widget::Svg { span } => {
                "live-svg".hash(&mut hasher);
                code[span.clone()].hash(&mut hasher);
            }
            Widget::Embed {
                destination,
                display,
                capped,
                ..
            } => {
                "live-embed".hash(&mut hasher);
                destination.hash(&mut hasher);
                display.hash(&mut hasher);
                capped.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    /// The height to stand this widget at before it has been measured:
    /// its stated height, a drawn diagram's scaled height, or a round
    /// figure the measured height replaces after the first frame it
    /// builds in. The column keeps measured heights by [`Self::key`], so
    /// a guess is paid once per widget, not per scroll past it.
    pub(super) fn guess_height(&self, code: &str, cx: &mut App) -> f32 {
        // The wrapper's vertical padding, and a fence panel's band.
        const PAD: f32 = 8.0;
        const BAND: f32 = 33.0;
        match self {
            Widget::Fence {
                language,
                code: body,
                height,
                ..
            } => match height {
                Some(height) => *height as f32 + PAD,
                None if language == "mermaid" => {
                    #[cfg(feature = "mermaid")]
                    if let Some(natural) = fence::mermaid::cached_natural(&code[body.clone()], cx) {
                        // Scaled to a typical column, capped as the
                        // painted diagram caps its scale-up.
                        let scale = (720.0 / natural.0.max(1.0)).min(1.6);
                        return natural.1 * scale + BAND + PAD;
                    }
                    280.0
                }
                None if language == "chart" => 300.0,
                None => 220.0,
            },
            Widget::Image { alt, width, .. } => {
                let picture = width.map_or(260.0, |width| (width as f32 * 0.75).clamp(60.0, 520.0));
                picture + if alt.is_empty() { 0.0 } else { 24.0 } + PAD
            }
            Widget::Svg { .. } => 288.0,
            Widget::Embed { .. } => 220.0,
        }
    }

    /// The widget as an element, recording its box with `layouts` so a
    /// press on it lands at its span's start and reveals the source.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint(
        &self,
        code: &str,
        line: usize,
        base: Option<&Path>,
        opacity: f32,
        layouts: &BlockLayouts,
        theme: &Theme,
        typography: &Typography,
        window: &mut Window,
        cx: &mut App,
    ) -> AnyElement {
        let element = match self {
            Widget::Fence {
                language,
                code: body,
                height,
                ..
            } => fence_element(
                language,
                &code[body.clone()],
                *height,
                line,
                theme,
                typography,
                window,
                cx,
            ),
            Widget::Image {
                url, alt, width, ..
            } => image_element(url, alt, *width, base, theme, typography, window, cx),
            Widget::Svg { span } => {
                #[cfg(feature = "mermaid")]
                {
                    super::svg::inline_element(&code[span.clone()], cx)
                        .unwrap_or_else(|| div().child("SVG").into_any_element())
                }
                #[cfg(not(feature = "mermaid"))]
                {
                    let _ = span;
                    div().child("SVG").into_any_element()
                }
            }
            Widget::Embed {
                destination,
                display,
                capped,
                ..
            } => embed_element(
                destination,
                display,
                *capped,
                base,
                line,
                theme,
                typography,
                window,
                cx,
            ),
        };
        let sink = layouts.clone();
        let span = self.span();
        // The recording canvas sits on the unpadded box: inside the
        // padded one its bounds would start at the content edge and
        // run a padding's width past the widget's foot, into the line
        // below.
        // A flex column at the column's full width, so the widget
        // stretches to the readable column instead of shrink-wrapping
        // its panel to the diagram's (or chart canvas's) min-content
        // inside the gutter's flex row — the band, Expand and Copy
        // then sit at the panel's real edges, and a diagram centres
        // in the room it has. A picture still hugs its stated width
        // (`self_start` in `image_element`).
        div()
            .relative()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .opacity(opacity)
            // The painted block's key context, as in blocks: a control
            // the widget paints (a dataview input, a tasks checkbox)
            // keeps its keys, and the editor's bindings stop at it.
            .key_context(PAINTED_CONTEXT)
            .child(
                canvas(
                    move |bounds, _, _| sink.record_widget(0, Part::Code, span.clone(), bounds),
                    |_, _, _, _| (),
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .px(px(CODE_PADDING_X))
                    .py(px(theme::layout::SPACE_4))
                    .child(div().w_full().min_w_0().child(element)),
            )
            .into_any_element()
    }
}

/// Whether a fence in `language` paints as a widget rather than as its
/// decorated source: the languages the block renderer paints — mermaid
/// (ZenUML diagrams ride inside it, detected from the body), and the
/// installed renderer's chart, tasks and dataview fences.
pub(super) fn fence_paints(language: &str) -> bool {
    matches!(
        language,
        "mermaid" | "svg" | "chart" | "tasks" | "dataview" | "dataviewjs"
    )
}

/// A painted fence, through the same registry the block renderer asks —
/// except mermaid, whose live-preview box stands at full height (see the
/// module docs). A fence the registry declines, or a diagram that does
/// not draw, paints its code in the panel with the note under it: the
/// source is readable where it stands, and a press reveals it editable.
#[allow(clippy::too_many_arguments)]
fn fence_element(
    language: &str,
    code: &str,
    height: Option<u32>,
    line: usize,
    theme: &Theme,
    typography: &Typography,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    #[cfg(feature = "mermaid")]
    if language == fence::mermaid::LANGUAGE {
        return match fence::mermaid::render_full(
            code,
            height,
            line,
            typography.body.size() / cx.typography().body.size(),
            window,
            cx,
        ) {
            Ok(element) => element,
            Err(note) => code_panel(language, code, Some(note), theme, *typography),
        };
    }
    let painted = fence::render(
        &fence::Fence {
            language,
            code,
            height,
            // No rewrite channel: live preview edits the fence by
            // revealing its source, and the widgets that write (tasks,
            // dataview) write through the app that installed them.
            rewrite: None,
        },
        line,
        typography.body.size() / cx.typography().body.size(),
        window,
        cx,
    );
    match painted {
        fence::Painted::Block(element) => element,
        fence::Painted::Code(note) => code_panel(language, code, note, theme, *typography),
    }
}

/// A fence's code in its panel, with the note it earned under it.
fn code_panel(
    language: &str,
    code: &str,
    note: Option<SharedString>,
    theme: &Theme,
    typography: Typography,
) -> AnyElement {
    fence_panel(theme)
        .child(
            fence_band(theme)
                .flex_none()
                .text_color(theme.text_muted)
                .child(SharedString::from(language.to_string())),
        )
        .child(
            div()
                .px(px(CODE_PADDING_X))
                .py(px(CODE_PADDING_Y))
                .font_family(theme.font_mono.clone())
                .text_size(px(typography.code.size()))
                .line_height(px(typography.code.line_height()))
                .text_color(theme.code_text)
                .child(SharedString::from(code.to_string())),
        )
        .when_some(note, |el, note| el.child(fence_note(note, theme)))
        .into_any_element()
}

/// A picture alone on its line, sized as the image block sizes it: a
/// stated width is the box's, unstated it hugs the picture at its own
/// size, either way held inside the column. Loading is the image
/// block's: a remote picture paints when it arrives, the last decoded
/// copy stands while it reloads. A picture that fails to load says so
/// where it stands — an invisible widget could not be pressed to reveal
/// its source. The alt text captions it, as the block's caption does,
/// but as a mark rather than a text a caret can sit in: the caret
/// edits the line's source, revealed by pressing the picture.
#[allow(clippy::too_many_arguments)]
fn image_element(
    url: &str,
    alt: &str,
    width: Option<u32>,
    base: Option<&Path>,
    theme: &Theme,
    typography: &Typography,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    #[cfg(feature = "mermaid")]
    if let Some(picture) = super::svg::local_element(url, base, width, cx) {
        return div()
            .flex()
            .flex_col()
            .gap(px(CAPTION_GAP))
            .child(picture)
            .when(!alt.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(typography.caption.size()))
                        .line_height(px(typography.caption.line_height()))
                        .text_color(theme.text_muted)
                        .child(SharedString::from(alt.to_string())),
                )
            })
            .into_any_element();
    }
    let picture = img(steady(image_source(url, base), window, cx));
    let (border, muted) = (theme.border, theme.text_muted);
    let label = SharedString::from(if alt.is_empty() {
        format!("🖼 {url}")
    } else {
        format!("🖼 {alt}")
    });
    let fallback = move || {
        div()
            .h(px(IMAGE_EMPTY_HEIGHT))
            .flex()
            .items_center()
            .px(px(CARD_PADDING))
            .rounded(px(Theme::button_radius()))
            .border_1()
            .border_dashed()
            .border_color(border)
            .text_color(muted)
            .child(label.clone())
            .into_any_element()
    };
    let box_ = div()
        .self_start()
        .max_w_full()
        .relative()
        .rounded(px(Theme::button_radius()))
        .overflow_hidden()
        .border_1()
        .border_color(theme.border);
    let box_ = match width {
        Some(width) => box_.w(px(width as f32)).child(
            picture
                .w(px(width as f32))
                .max_w_full()
                .with_fallback(fallback),
        ),
        None => box_.child(picture.max_w_full().with_fallback(fallback)),
    };
    div()
        .flex()
        .flex_col()
        .gap(px(CAPTION_GAP))
        .child(box_)
        .when(!alt.is_empty(), |el| {
            el.child(
                div()
                    .text_size(px(typography.caption.size()))
                    .line_height(px(typography.caption.line_height()))
                    .text_color(theme.text_muted)
                    .child(SharedString::from(alt.to_string())),
            )
        })
        .into_any_element()
}

/// An embed alone on its line: the app's element for it — a note
/// transcluded whole, under a heading or at a block; a picture; a
/// drawing; a placeholder for what is missing — exactly as the block
/// renderer asks for it. Past the embed cap, the cap notice. With no
/// app answer at all, the embed's own spelling stands, pressable like
/// the rest.
#[allow(clippy::too_many_arguments)]
fn embed_element(
    destination: &str,
    display: &str,
    capped: bool,
    base: Option<&Path>,
    line: usize,
    theme: &Theme,
    typography: &Typography,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    if capped {
        return div()
            .border_l(px(theme::layout::BORDER_2))
            .border_color(theme.border)
            .pl(px(theme::layout::SPACE_12))
            .py(px(theme::layout::SPACE_4))
            .text_size(px(typography.body.size()))
            .text_color(theme.text_muted)
            .child(SharedString::from(format!(
                "Embed not expanded: this note has more than {MAX_EMBEDS_PER_DOC} embeds. \
                 Click to edit it, or open the target directly."
            )))
            .into_any_element();
    }
    let link = crate::Wikilink {
        destination: destination.to_string(),
        piped: display != destination,
        embed: true,
    };
    let url = link.to_url();
    crate::app::link::embed(crate::Link::new(&url, base), display, line, window, cx).unwrap_or_else(
        || {
            div()
                .border_l(px(theme::layout::BORDER_2))
                .border_color(theme.border)
                .pl(px(theme::layout::SPACE_12))
                .py(px(theme::layout::SPACE_4))
                .font_family(theme.font_mono.clone())
                .text_size(px(typography.code.size()))
                .text_color(theme.text_muted)
                .child(SharedString::from(format!("![[{destination}]]")))
                .into_any_element()
        },
    )
}

/// What a line that is nothing but an image or an embed holds, with the
/// construct's range within the line.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Sole {
    Image {
        url: String,
        alt: String,
        width: Option<u32>,
        range: Range<usize>,
    },
    Embed {
        destination: String,
        display: String,
        range: Range<usize>,
    },
}

/// The image or embed `line` is nothing but — surrounding space allowed,
/// nothing else. An image among words stays inline text (its alt atom),
/// as an embed among words stays a link: the widget is the shape a
/// construct takes alone on its line, in live preview as in blocks.
pub(super) fn sole(line: &str) -> Option<Sole> {
    let start = line.len() - line.trim_start().len();
    let text = line[start..].trim_end();
    let range = start..start + text.len();
    if let Some(rest) = text.strip_prefix("![[") {
        let inner = rest.strip_suffix("]]")?;
        if inner.is_empty() || inner.contains("]]") || inner.contains('[') {
            return None;
        }
        let (destination, display) = match inner.split_once('|') {
            Some((destination, display)) => (destination, display),
            None => (inner, inner),
        };
        if destination.trim().is_empty() {
            return None;
        }
        return Some(Sole::Embed {
            destination: destination.to_string(),
            display: display.to_string(),
            range,
        });
    }
    let rest = text.strip_prefix("![")?;
    // The alt's closing bracket, nested brackets counted, escapes and
    // code spans skipped — the same reading the inline decoration gives.
    let (alt, after) = bracket(text, 1)?;
    let _ = rest;
    let destination = text[after..].strip_prefix('(')?.strip_suffix(')')?;
    let url = destination_url(destination)?;
    let (caption, width) = crate::parse::split_width(&text[alt]);
    Some(Sole::Image {
        url,
        alt: caption.to_string(),
        width,
        range,
    })
}

/// The bracketed label at `at` (which holds `[`): its content range and
/// where the closing bracket ends.
fn bracket(src: &str, at: usize) -> Option<(Range<usize>, usize)> {
    let bytes = src.as_bytes();
    let mut depth = 0usize;
    let mut pos = at;
    while pos < src.len() {
        match bytes[pos] {
            b'\\' => pos += 1,
            b'`' => {
                let ticks = bytes[pos..].iter().take_while(|&&c| c == b'`').count();
                pos += ticks;
                continue;
            }
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some((at + 1..pos, pos + 1));
                }
            }
            _ => {}
        }
        pos += 1;
    }
    None
}

/// The URL inside an image's `(…)`: `<url>` with an optional title, or a
/// bare URL with an optional title after space. A reference destination
/// (`[ref]`) is not this — [`sole`] never reaches here for one, and the
/// line keeps its decorated text.
fn destination_url(destination: &str) -> Option<String> {
    let destination = destination.trim();
    if let Some(rest) = destination.strip_prefix('<') {
        let (url, _) = rest.split_once('>')?;
        return (!url.is_empty()).then(|| url.to_string());
    }
    let url = destination.split_whitespace().next()?;
    (!url.is_empty()).then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sole_images_parse_with_width_and_title() {
        assert_eq!(
            sole("![a cat](cat.png)"),
            Some(Sole::Image {
                url: "cat.png".into(),
                alt: "a cat".into(),
                width: None,
                range: 0..17,
            })
        );
        assert_eq!(
            sole("  ![a cat|320](img/cat.png \"the cat\")  "),
            Some(Sole::Image {
                url: "img/cat.png".into(),
                alt: "a cat".into(),
                width: Some(320),
                range: 2..37,
            })
        );
        assert_eq!(
            sole("![](<my pic.png>)"),
            Some(Sole::Image {
                url: "my pic.png".into(),
                alt: "".into(),
                width: None,
                range: 0..17,
            })
        );
        assert_eq!(
            sole("![remote](https://example.com/x.png)"),
            Some(Sole::Image {
                url: "https://example.com/x.png".into(),
                alt: "remote".into(),
                width: None,
                range: 0..36,
            })
        );
    }

    #[test]
    fn sole_embeds_parse_destination_and_display() {
        assert_eq!(
            sole("![[Other Note]]"),
            Some(Sole::Embed {
                destination: "Other Note".into(),
                display: "Other Note".into(),
                range: 0..15,
            })
        );
        assert_eq!(
            sole("![[Other Note#Section|alias]]"),
            Some(Sole::Embed {
                destination: "Other Note#Section".into(),
                display: "alias".into(),
                range: 0..29,
            })
        );
        assert_eq!(
            sole("![[pic.jpg|200]]"),
            Some(Sole::Embed {
                destination: "pic.jpg".into(),
                display: "200".into(),
                range: 0..16,
            })
        );
        assert_eq!(
            sole("![[Note#^block-id]]"),
            Some(Sole::Embed {
                destination: "Note#^block-id".into(),
                display: "Note#^block-id".into(),
                range: 0..19,
            })
        );
    }

    #[test]
    fn constructs_among_words_are_not_sole() {
        for line in [
            "before ![a cat](cat.png)",
            "![a cat](cat.png) after",
            "see ![[Other Note]] here",
            "![a cat][ref]",
            "![[a]] and ![[b]]",
            "[[Other Note]]",
            "![ ]()",
            "![[]]",
            "plain text",
            "",
        ] {
            assert_eq!(sole(line), None, "{line:?} is not a sole construct");
        }
    }

    #[test]
    fn painted_fence_languages_are_the_block_renderers() {
        for language in ["mermaid", "chart", "tasks", "dataview", "dataviewjs"] {
            assert!(fence_paints(language), "{language} paints");
        }
        for language in ["rust", "Mermaid", "", "kanban", "base", "excalidraw"] {
            assert!(!fence_paints(language), "{language} keeps its source");
        }
    }
}
