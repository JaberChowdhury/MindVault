//! Slides: present a note as a deck, Obsidian Slides style.
//!
//! The note body is split into slides on `---` separator lines
//! (outside code fences; `--` also breaks, flattening Advanced
//! Slides' vertical stacks into the main sequence). Speaker notes
//! are everything after a `???` line in a slide, plus HTML comments
//! (`<!-- … -->`) and Obsidian comments (`%% … %%`), which never
//! paint on the slide itself.
//!
//! Frontmatter slide options (flat `slide-theme:` spellings and a
//! nested `slides:` map both work):
//!
//! ```yaml
//! slides:
//!   theme: dark        # or light; default follows the app theme
//!   background: "#101418"
//!   controls: true
//!   progress: true
//!   slideNumber: true
//!   speaker: false     # open in speaker view
//! ```
//!
//! Presenting is a fullscreen-ish overlay over the whole window:
//! keyboard first (→/Space/PageDown next, ←/PageUp back, Home/End,
//! `S` speaker view, `O` overview grid, Esc closes), with a slide
//! counter, progress bar and click controls. Slide bodies render
//! through the real markdown engine at presentation scale, so
//! callouts, math, embeds and ` ```chart ` fences present as they
//! read. Export writes a self-contained HTML deck (keyboard nav,
//! speaker notes behind `S`) or a landscape PDF through the existing
//! PDF engine, one section per slide.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Instant;

use gpui::{AnyElement, Context, FocusHandle, Render, WeakEntity, Window, actions, prelude::*, px};
use theme::Theme;
use ui::icons::glyph;
use ui::stack;
use ui::tooltip::Tooltip;

use crate::app::NotesApp;
use crate::visual;

actions!(
    mindvault_slides,
    [
        SlideNext,
        SlidePrevious,
        SlideFirst,
        SlideLast,
        SlideSpeaker,
        SlideOverview,
        SlideClose
    ]
);

pub(crate) const SLIDES_CONTEXT: &str = "MindVaultSlides";

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SlideOptions {
    /// `dark` / `light` override; `None` follows the app theme.
    pub(crate) theme: Option<String>,
    pub(crate) background: Option<String>,
    pub(crate) controls: bool,
    pub(crate) progress: bool,
    pub(crate) slide_number: bool,
    pub(crate) speaker: bool,
}

impl Default for SlideOptions {
    fn default() -> Self {
        Self {
            theme: None,
            background: None,
            controls: true,
            progress: true,
            slide_number: true,
            speaker: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Slide {
    pub(crate) markdown: String,
    pub(crate) notes: String,
    /// First heading (or first line), for overview/speaker lists.
    pub(crate) title: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Deck {
    pub(crate) options: SlideOptions,
    pub(crate) slides: Vec<Slide>,
    /// Honest notes about options we could not honour as written.
    pub(crate) warnings: Vec<String>,
}

fn unquote(text: &str) -> &str {
    let text = text.trim();
    if text.len() >= 2
        && ((text.starts_with('"') && text.ends_with('"'))
            || (text.starts_with('\'') && text.ends_with('\'')))
    {
        &text[1..text.len() - 1]
    } else {
        text
    }
}

fn parse_bool(text: &str) -> Option<bool> {
    match unquote(text).to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" => Some(true),
        "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Slide options out of the verbatim frontmatter block. Only the
/// `slide…` keys are read; every other property is left alone.
fn parse_options(frontmatter: Option<&str>, warnings: &mut Vec<String>) -> SlideOptions {
    let mut options = SlideOptions::default();
    let Some(frontmatter) = frontmatter else {
        return options;
    };
    let mut in_slides_map = false;
    for raw in frontmatter.lines() {
        let trimmed = raw.trim();
        if trimmed == "---" || trimmed == "..." || trimmed.is_empty() {
            continue;
        }
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        let Some((key, value)) = trimmed.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if indent == 0 {
            in_slides_map =
                matches!(key.as_str(), "slide" | "slides" | "presentation") && value.is_empty();
            if in_slides_map {
                continue;
            }
        }
        // Normalise `slide-theme`, `slides_theme`, nested `theme`.
        let name = key
            .strip_prefix("slides-")
            .or_else(|| key.strip_prefix("slide-"))
            .or_else(|| key.strip_prefix("slides_"))
            .or_else(|| key.strip_prefix("slide_"))
            .unwrap_or(&key);
        let ours = in_slides_map && indent > 0
            || key.starts_with("slide-")
            || key.starts_with("slides-")
            || key.starts_with("slide_")
            || key.starts_with("slides_");
        if !ours {
            continue;
        }
        match name {
            "theme" => {
                let theme = unquote(value).to_ascii_lowercase();
                if matches!(theme.as_str(), "dark" | "light") {
                    options.theme = Some(theme);
                } else if !theme.is_empty() {
                    warnings.push(format!(
                        "slide theme `{theme}` is not dark/light — following the app theme"
                    ));
                }
            }
            "background" | "bg" => {
                if crate::chart::parse_color(unquote(value)).is_some() {
                    options.background = Some(unquote(value).to_string());
                } else if !value.is_empty() {
                    warnings.push(format!("slide background `{value}` is not a colour"));
                }
            }
            "controls" => options.controls = parse_bool(value).unwrap_or(options.controls),
            "progress" => options.progress = parse_bool(value).unwrap_or(options.progress),
            "slidenumber" | "slide-number" | "slide_number" | "number" => {
                options.slide_number = parse_bool(value).unwrap_or(options.slide_number);
            }
            "speaker" | "speakerview" | "speaker-view" => {
                options.speaker = parse_bool(value).unwrap_or(options.speaker);
            }
            "transition" => {
                let transition = unquote(value).to_ascii_lowercase();
                if !transition.is_empty() && transition != "none" {
                    warnings.push(format!(
                        "slide transition `{transition}` is not animated in the app yet (the HTML export fades)"
                    ));
                }
            }
            _ => {}
        }
    }
    options
}

/// Remove `<!-- … -->` and `%% … %%` comments from a slide body,
/// returning them as speaker notes.
fn extract_comments(markdown: &str) -> (String, Vec<String>) {
    let mut body = String::with_capacity(markdown.len());
    let mut notes = Vec::new();
    let mut rest = markdown;
    loop {
        let html = rest.find("<!--");
        let obsidian = rest.find("%%");
        let (start, open_len, close) = match (html, obsidian) {
            (Some(h), Some(o)) if o < h => (o, 2, "%%"),
            (Some(h), _) => (h, 4, "-->"),
            (None, Some(o)) => (o, 2, "%%"),
            (None, None) => break,
        };
        body.push_str(&rest[..start]);
        let after_open = &rest[start + open_len..];
        match after_open.find(close) {
            Some(end) => {
                let note = after_open[..end].trim();
                if !note.is_empty() {
                    notes.push(note.to_string());
                }
                rest = &after_open[end + close.len()..];
            }
            None => {
                // Unterminated comment: the rest is the note.
                let note = after_open.trim();
                if !note.is_empty() {
                    notes.push(note.to_string());
                }
                rest = "";
                break;
            }
        }
    }
    body.push_str(rest);
    (body, notes)
}

fn slide_title(markdown: &str, index: usize) -> String {
    for line in markdown.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let text = line.trim_start_matches('#').trim();
        let text = text.trim_matches(['*', '_', '`']);
        if !text.is_empty() {
            return text.chars().take(64).collect();
        }
    }
    format!("Slide {}", index + 1)
}

/// Split a note into a deck. `body` is the markdown without
/// frontmatter (the app keeps the two apart); `title` names the
/// fallback slide of an empty note.
pub(crate) fn parse_deck(frontmatter: Option<&str>, body: &str, title: &str) -> Deck {
    let mut warnings = Vec::new();
    let options = parse_options(frontmatter, &mut warnings);

    // Split on separator lines outside code fences.
    let mut chunks: Vec<String> = vec![String::new()];
    let mut fence: Option<(char, usize)> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        let fence_run = trimmed
            .chars()
            .take_while(|c| *c == '`' || *c == '~')
            .count();
        let fence_char = trimmed.chars().next();
        match fence {
            Some((ch, run)) => {
                if fence_char == Some(ch) && fence_run >= run {
                    fence = None;
                }
            }
            None => {
                if fence_run >= 3 && matches!(fence_char, Some('`') | Some('~')) {
                    fence = fence_char.map(|ch| (ch, fence_run));
                } else if matches!(line.trim(), "---" | "--") {
                    chunks.push(String::new());
                    continue;
                }
            }
        }
        if let Some(chunk) = chunks.last_mut() {
            chunk.push_str(line);
            chunk.push('\n');
        }
    }

    let mut slides = Vec::new();
    for chunk in chunks {
        // `???` separates the slide from its speaker notes.
        let (slide_part, notes_part) = match chunk.lines().position(|line| line.trim() == "???") {
            Some(at) => {
                let lines: Vec<&str> = chunk.lines().collect();
                (lines[..at].join("\n"), lines[at + 1..].join("\n"))
            }
            None => (chunk.clone(), String::new()),
        };
        let (markdown, comment_notes) = extract_comments(&slide_part);
        // Comments in the notes section are notes too, minus markers.
        let (notes_body, mut notes_comments) = extract_comments(&notes_part);
        let mut notes = notes_body.trim().to_string();
        notes_comments.extend(comment_notes);
        let comment_notes = notes_comments;
        for note in comment_notes {
            if !notes.is_empty() {
                notes.push_str("\n\n");
            }
            notes.push_str(&note);
        }
        let markdown = markdown.trim().to_string();
        if markdown.is_empty() && notes.is_empty() {
            continue;
        }
        let index = slides.len();
        slides.push(Slide {
            title: slide_title(&markdown, index),
            markdown,
            notes,
        });
    }
    if slides.is_empty() {
        slides.push(Slide {
            markdown: format!("# {title}"),
            notes: String::new(),
            title: title.to_string(),
        });
    }
    Deck {
        options,
        slides,
        warnings,
    }
}

/// The deck as one self-contained HTML file: scroll-snap sections,
/// arrow-key/space navigation, `S` toggles speaker notes, `O` the
/// overview. Chart fences inline as SVG via the shared HTML export.
pub(crate) fn deck_to_html(title: &str, deck: &Deck) -> String {
    let dark = deck.options.theme.as_deref() == Some("dark");
    let background = deck.options.background.clone().unwrap_or_else(|| {
        if dark {
            "#101418".into()
        } else {
            "#ffffff".into()
        }
    });
    let foreground = if dark { "#f2f4f8" } else { "#1a1a1a" };
    let mut html = String::new();
    html.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str(&format!(
        "<title>{}</title>\n",
        crate::cli::escape_html(title)
    ));
    html.push_str(&format!(
        "<style>\n\
         body {{ margin:0; font-family: system-ui, -apple-system, sans-serif; \
         background:{background}; color:{foreground}; }}\n\
         .deck {{ height:100vh; overflow-y:auto; scroll-snap-type:y mandatory; }}\n\
         section.slide {{ min-height:100vh; scroll-snap-align:start; box-sizing:border-box; \
         display:flex; flex-direction:column; justify-content:center; \
         max-width:72rem; margin:0 auto; padding:3rem 4rem; font-size:1.35rem; line-height:1.55; }}\n\
         section.slide h1 {{ font-size:2.6rem; }} section.slide h2 {{ font-size:2rem; }}\n\
         section.slide img, section.slide svg {{ max-width:100%; height:auto; }}\n\
         pre {{ overflow-x:auto; }} aside.notes {{ display:none; border-top:1px dashed #888; \
         margin-top:2rem; padding-top:1rem; font-size:1rem; opacity:.85; }}\n\
         body.speaker aside.notes {{ display:block; }}\n\
         #counter {{ position:fixed; right:1rem; bottom:.7rem; font-size:.9rem; opacity:.7; }}\n\
         #progress {{ position:fixed; left:0; bottom:0; height:3px; background:#7c5cff; }}\n\
         </style>\n</head>\n<body>\n<div class=\"deck\" id=\"deck\">\n"
    ));
    for slide in &deck.slides {
        html.push_str("<section class=\"slide\">\n");
        html.push_str(&crate::cli::markdown_to_html(&slide.markdown));
        if !slide.notes.trim().is_empty() {
            html.push_str("<aside class=\"notes\">\n");
            html.push_str(&crate::cli::markdown_to_html(&slide.notes));
            html.push_str("</aside>\n");
        }
        html.push_str("</section>\n");
    }
    html.push_str(
        "</div>\n<div id=\"counter\"></div><div id=\"progress\"></div>\n\
         <script>\n\
         const deck=document.getElementById('deck');\n\
         const slides=[...document.querySelectorAll('section.slide')];\n\
         let at=0;\n\
         function show(i){at=Math.max(0,Math.min(slides.length-1,i));\
         slides[at].scrollIntoView({behavior:'smooth'});\
         document.getElementById('counter').textContent=(at+1)+' / '+slides.length;\n\
         document.getElementById('progress').style.width=((at+1)/slides.length*100)+'%';}\n\
         addEventListener('keydown',e=>{\
         if(['ArrowRight','ArrowDown',' ','PageDown'].includes(e.key)){e.preventDefault();show(at+1);}\
         else if(['ArrowLeft','ArrowUp','PageUp'].includes(e.key)){e.preventDefault();show(at-1);}\
         else if(e.key==='Home')show(0); else if(e.key==='End')show(slides.length-1);\
         else if(e.key==='s'||e.key==='S')document.body.classList.toggle('speaker');});\n\
         deck.addEventListener('click',()=>show(at+1));\n\
         show(0);\n</script>\n</body>\n</html>\n"
    );
    html
}

/// The deck as markdown for the PDF engine: slides separated by
/// thematic breaks, speaker notes left behind.
pub(crate) fn deck_to_pdf_markdown(deck: &Deck) -> String {
    deck.slides
        .iter()
        .map(|slide| slide.markdown.as_str())
        .collect::<Vec<_>>()
        .join("\n\n---\n\n")
}

// ---- state + paint ---------------------------------------------------------

pub(crate) struct SlidesState {
    pub(crate) note_title: String,
    pub(crate) deck: Deck,
    pub(crate) current: usize,
    pub(crate) speaker: bool,
    pub(crate) overview: bool,
    pub(crate) focus: FocusHandle,
    pub(crate) focus_next: bool,
    pub(crate) started: Instant,
    /// Note folder, for resolving relative images/embeds.
    pub(crate) base_dir: Option<PathBuf>,
    /// Parsed slide documents by index, so painting never re-parses.
    cache: RefCell<Vec<Option<markdown::Doc>>>,
}

impl SlidesState {
    pub(crate) fn new(
        note_title: String,
        deck: Deck,
        speaker: bool,
        base_dir: Option<PathBuf>,
        cx: &mut Context<NotesApp>,
    ) -> Self {
        let count = deck.slides.len();
        Self {
            note_title,
            deck,
            current: 0,
            speaker,
            overview: false,
            focus: cx.focus_handle(),
            focus_next: true,
            started: Instant::now(),
            base_dir,
            cache: RefCell::new((0..count).map(|_| None).collect()),
        }
    }

    pub(crate) fn step(&mut self, delta: isize) {
        let last = self.deck.slides.len().saturating_sub(1) as isize;
        self.current = (self.current as isize + delta).clamp(0, last) as usize;
        self.overview = false;
    }

    fn slide_element(
        &self,
        index: usize,
        scale: f32,
        text_color: Option<gpui::Hsla>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> AnyElement {
        let Some(slide) = self.deck.slides.get(index) else {
            return gpui::div().into_any_element();
        };
        let mut cache = self.cache.borrow_mut();
        if cache.len() != self.deck.slides.len() {
            *cache = (0..self.deck.slides.len()).map(|_| None).collect();
        }
        if let Some(slot) = cache.get_mut(index)
            && slot.is_none()
        {
            *slot = Some(markdown::parse(&slide.markdown));
        }
        let Some(doc) = cache.get(index).and_then(Option::as_ref) else {
            return gpui::div().into_any_element();
        };
        markdown::render_with(
            doc,
            markdown::Editing {
                caption: markdown::Caption::Hidden,
                copy: markdown::CopyButton::Hidden,
                base: self.base_dir.as_deref(),
                typography: Some(markdown::Typography::default().scaled(scale)),
                text_color,
                ..markdown::Editing::default()
            },
            window,
            cx,
        )
    }
}

/// The presentation as its own entity, rendered as a child of the
/// app window — never inside `NotesApp::render`. That separation is
/// load-bearing: slide bodies paint through the markdown engine,
/// whose fence/link/embed callbacks read the app entity; doing that
/// while the app entity is leased for its own render panics
/// ("cannot read NotesApp while it is already being updated") on
/// any slide with a code fence or web link. As a child entity this
/// renders after the app render returns, so those reads are safe
/// and tasks/dataview/plugin fences, previews and embeds all work
/// on slides exactly as in the editor.
pub(crate) struct SlidesView {
    pub(crate) state: SlidesState,
    host: WeakEntity<NotesApp>,
}

impl SlidesView {
    pub(crate) fn new(state: SlidesState, host: WeakEntity<NotesApp>) -> Self {
        Self { state, host }
    }

    fn step(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.state.step(delta);
        cx.notify();
    }

    fn goto(&mut self, index: usize, cx: &mut Context<Self>) {
        self.state.current = index.min(self.state.deck.slides.len().saturating_sub(1));
        self.state.overview = false;
        cx.notify();
    }

    fn last(&mut self, cx: &mut Context<Self>) {
        self.state.current = self.state.deck.slides.len().saturating_sub(1);
        self.state.overview = false;
        cx.notify();
    }

    fn toggle_overview(&mut self, cx: &mut Context<Self>) {
        self.state.overview = !self.state.overview;
        cx.notify();
    }

    fn toggle_speaker(&mut self, cx: &mut Context<Self>) {
        self.state.speaker = !self.state.speaker;
        self.state.overview = false;
        let speaker = self.state.speaker;
        let host = self.host.clone();
        host.update(cx, |app, cx| app.slides_speaker_pref(speaker, cx))
            .ok();
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        let host = self.host.clone();
        host.update(cx, |app, cx| app.slides_close(cx)).ok();
    }

    fn export_html(&mut self, cx: &mut Context<Self>) {
        let (title, deck) = (self.state.note_title.clone(), self.state.deck.clone());
        let host = self.host.clone();
        host.update(cx, |app, cx| app.slides_export_html_deck(title, deck, cx))
            .ok();
    }

    fn export_pdf(&mut self, cx: &mut Context<Self>) {
        let (title, deck) = (self.state.note_title.clone(), self.state.deck.clone());
        let host = self.host.clone();
        host.update(cx, |app, cx| app.slides_export_pdf_deck(title, deck, cx))
            .ok();
    }
}

impl Render for SlidesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(cx).clone();
        render(self, &theme, window, cx)
    }
}

fn elapsed_label(started: Instant) -> String {
    let seconds = started.elapsed().as_secs();
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

fn render(
    view: &SlidesView,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<SlidesView>,
) -> AnyElement {
    let state = &view.state;
    let total = state.deck.slides.len();
    let current = state.current.min(total.saturating_sub(1));
    let options = &state.deck.options;
    let dark_override = options.theme.as_deref() == Some("dark");
    let light_override = options.theme.as_deref() == Some("light");
    let background = options
        .background
        .as_deref()
        .and_then(crate::chart::parse_color)
        .map(|color| color.to_hsla())
        .unwrap_or_else(|| {
            if dark_override {
                gpui::hsla(0.62, 0.18, 0.07, 1.0)
            } else if light_override {
                gpui::hsla(0.0, 0.0, 0.98, 1.0)
            } else {
                theme.content_bg()
            }
        });
    let text_color = if dark_override {
        Some(gpui::hsla(0.6, 0.10, 0.94, 1.0))
    } else if light_override {
        Some(gpui::hsla(0.6, 0.10, 0.10, 1.0))
    } else {
        None
    };
    let chrome_fg = text_color.unwrap_or(theme.text_muted);
    let painter = motion::Painter::of(cx);

    let top = stack::row()
        .flex_none()
        .items_center()
        .gap(px(theme::layout::space_6()))
        .px(px(theme::layout::space_14()))
        .py(px(theme::layout::space_8()))
        .child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(chrome_fg)
                .child(state.note_title.clone()),
        )
        .child(crate::shell::spacer())
        .child(
            visual::chip(theme, "slides-overview", "Overview (O)", state.overview)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_overview(cx))),
        )
        .child(
            visual::chip(theme, "slides-speaker", "Speaker (S)", state.speaker)
                .on_click(cx.listener(|this, _, _, cx| this.toggle_speaker(cx))),
        )
        .child(
            visual::chip(theme, "slides-export-html", "Export HTML", false)
                .on_click(cx.listener(|this, _, _, cx| this.export_html(cx))),
        )
        .child(
            visual::chip(theme, "slides-export-pdf", "Export PDF", false)
                .on_click(cx.listener(|this, _, _, cx| this.export_pdf(cx))),
        )
        // A labelled Exit chip, never a bare ✕: the ✕ sat exactly
        // over the window's own caption close button, and without
        // occlusion (below) one click hit both — exiting the deck
        // and closing the app. The label also says what it does.
        .child(
            visual::chip(theme, "slides-exit", "Exit presentation (Esc)", false)
                .tooltip(|window, cx| Tooltip::text("Exit presentation (Esc)", window, cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close(cx);
                })),
        );

    let body: AnyElement = if state.overview {
        let mut grid = gpui::div()
            .id("slides-overview-grid")
            .flex()
            .flex_wrap()
            .gap(px(theme::layout::space_14()))
            .p(px(theme::layout::space_24()))
            .overflow_y_scroll();
        for (index, slide) in state.deck.slides.iter().enumerate() {
            let preview: String = slide
                .markdown
                .lines()
                .filter(|line| !line.trim().is_empty())
                .skip(1)
                .take(3)
                .collect::<Vec<_>>()
                .join(" ");
            let preview: String = preview.chars().take(140).collect();
            grid = grid.child(
                gpui::div()
                    .id(gpui::SharedString::from(format!("slide-card-{index}")))
                    .w(px(theme::layout::WIDTH_300))
                    .h(px(theme::layout::HEIGHT_176))
                    .flex()
                    .flex_col()
                    .gap(px(theme::layout::space_6()))
                    .p(px(theme::layout::space_14()))
                    .rounded(px(theme::corner::radius(10.0)))
                    .border_1()
                    .border_color(if index == current {
                        theme.accent_strong
                    } else {
                        theme.border
                    })
                    .bg(theme.surface_card)
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.goto(index, cx)))
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_LABEL)
                            .text_color(theme.text_faint)
                            .child(format!("{}", index + 1)),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_HEADLINE)
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child(slide.title.clone()),
                    )
                    .child(
                        gpui::div()
                            .text_size(crate::ui_tokens::TEXT_SMALL)
                            .text_color(theme.text_muted)
                            .child(preview),
                    ),
            );
        }
        grid.into_any_element()
    } else if state.speaker {
        let slide = state.deck.slides.get(current);
        let notes = slide
            .map(|s| s.notes.trim().to_string())
            .unwrap_or_default();
        let next_title = state.deck.slides.get(current + 1).map(|s| s.title.clone());
        let mut notes_col = stack::column()
            .flex_1()
            .min_w_0()
            .justify_start()
            .gap(px(theme::layout::space_10()))
            .p(px(theme::layout::space_18()))
            .child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(theme.text_faint)
                    .child(format!(
                        "SPEAKER NOTES · {} · {}",
                        elapsed_label(state.started),
                        match &next_title {
                            Some(next) => format!("next: {next}"),
                            None => "last slide".to_string(),
                        }
                    )),
            );
        if notes.is_empty() {
            notes_col = notes_col.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_BODY)
                    .text_color(theme.text_faint)
                    .child(
                        "No notes on this slide. Add them after a ??? line, \
                         or in an HTML comment.",
                    ),
            );
        } else {
            for paragraph in notes.split("\n\n") {
                notes_col = notes_col.child(
                    gpui::div()
                        .text_size(crate::ui_tokens::TEXT_HEADLINE)
                        .text_color(theme.text)
                        .child(paragraph.replace('\n', " ")),
                );
            }
        }
        for warning in &state.deck.warnings {
            notes_col = notes_col.child(
                gpui::div()
                    .text_size(crate::ui_tokens::TEXT_LABEL)
                    .text_color(theme.danger)
                    .child(warning.clone()),
            );
        }
        stack::row()
            .flex_1()
            .min_h_0()
            .child(
                gpui::div()
                    .id("slides-speaker-current")
                    .w(gpui::relative(0.58))
                    .h_full()
                    .overflow_y_scroll()
                    .px(px(theme::layout::space_36()))
                    .py(px(theme::layout::space_24()))
                    .child(state.slide_element(current, 1.15, text_color, window, cx)),
            )
            .child(
                gpui::div()
                    .w(px(theme::layout::WIDTH_1))
                    .h_full()
                    .bg(theme.border_faint),
            )
            .child(notes_col)
            .into_any_element()
    } else {
        gpui::div()
            .id("slides-stage")
            .flex_1()
            .min_h_0()
            .flex()
            .justify_center()
            .items_center()
            .overflow_hidden()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.step(1, cx)))
            .child(
                gpui::div()
                    .id("slides-stage-scroll")
                    .w_full()
                    .max_w(px(theme::layout::WIDTH_1160))
                    .max_h_full()
                    .overflow_y_scroll()
                    .px(px(theme::layout::space_56()))
                    .py(px(theme::layout::space_40()))
                    .child(state.slide_element(current, 1.55, text_color, window, cx)),
            )
            .into_any_element()
    };

    let mut footer = stack::row()
        .flex_none()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .px(px(theme::layout::space_14()))
        .py(px(theme::layout::space_8()));
    if options.controls {
        footer = footer
            .child(
                crate::shell::icon(theme, painter, "slides-prev", glyph::ChevronLeft, false)
                    .id("slides-prev")
                    .tooltip(|window, cx| Tooltip::text("Previous slide (←)", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.step(-1, cx))),
            )
            .child(
                crate::shell::icon(theme, painter, "slides-next", glyph::ChevronRight, false)
                    .id("slides-next")
                    .tooltip(|window, cx| Tooltip::text("Next slide (→)", window, cx))
                    .on_click(cx.listener(|this, _, _, cx| this.step(1, cx))),
            );
    }
    footer = footer.child(crate::shell::spacer());
    if options.slide_number {
        footer = footer.child(
            gpui::div()
                .text_size(crate::ui_tokens::TEXT_SMALL)
                .text_color(chrome_fg)
                .child(format!("{} / {}", current + 1, total)),
        );
    }

    let progress = options.progress.then(|| {
        gpui::div()
            .flex_none()
            .w_full()
            .h(px(theme::layout::HEIGHT_3))
            .bg(theme.border_faint)
            .child(
                gpui::div()
                    .h_full()
                    .w(gpui::relative((current + 1) as f32 / total.max(1) as f32))
                    .bg(theme.accent_strong),
            )
    });

    stack::column()
        .id("slides-overlay")
        .absolute()
        .inset_0()
        // Occlude: without this, clicks fall through to the app
        // underneath — the header controls sit over the window's
        // caption buttons, so the old ✕ also hit window-close and
        // quit the app. A fullscreen overlay owns every click.
        .occlude()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        // Opaque, always: the glass content background is
        // translucent, which let the editor bleed through and the
        // slide title float over it. A presentation is fullscreen.
        .bg(background.opacity(1.0))
        .font_family(theme.font_sans.clone())
        .key_context(SLIDES_CONTEXT)
        .track_focus(&state.focus)
        .on_action(cx.listener(|this, _: &SlideNext, _, cx| this.step(1, cx)))
        .on_action(cx.listener(|this, _: &SlidePrevious, _, cx| this.step(-1, cx)))
        .on_action(cx.listener(|this, _: &SlideFirst, _, cx| this.goto(0, cx)))
        .on_action(cx.listener(|this, _: &SlideLast, _, cx| this.last(cx)))
        .on_action(cx.listener(|this, _: &SlideSpeaker, _, cx| this.toggle_speaker(cx)))
        .on_action(cx.listener(|this, _: &SlideOverview, _, cx| this.toggle_overview(cx)))
        .on_action(cx.listener(|this, _: &SlideClose, _, cx| this.close(cx)))
        .child(top)
        .child(body)
        .child(footer)
        .children(progress)
        .into_any_element()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn splits_on_separators_outside_fences() {
        let deck = parse_deck(
            None,
            "# One\n\nhello\n\n---\n\n# Two\n\n```\n---\n```\n\n---\n\n# Three\n",
            "Deck",
        );
        assert_eq!(deck.slides.len(), 3);
        assert_eq!(deck.slides[0].title, "One");
        assert!(deck.slides[1].markdown.contains("```\n---\n```"));
        assert_eq!(deck.slides[2].title, "Three");
    }

    #[test]
    fn speaker_notes_from_marker_and_comments() {
        let deck = parse_deck(
            None,
            "# One\n\nvisible\n\n<!-- whisper this -->\n\n???\nremember the demo\n\n---\n\n# Two %% aside %%\n",
            "Deck",
        );
        assert_eq!(deck.slides.len(), 2);
        assert!(!deck.slides[0].markdown.contains("whisper"));
        assert!(deck.slides[0].notes.contains("remember the demo"));
        assert!(deck.slides[0].notes.contains("whisper this"));
        assert!(deck.slides[1].notes.contains("aside"));
        assert!(!deck.slides[1].markdown.contains("aside"));
    }

    #[test]
    fn frontmatter_options_flat_and_nested() {
        let deck = parse_deck(
            Some(
                "---\ntitle: Talk\nslides:\n  theme: dark\n  controls: false\n  slideNumber: false\n---\n",
            ),
            "# One\n",
            "Deck",
        );
        assert_eq!(deck.options.theme.as_deref(), Some("dark"));
        assert!(!deck.options.controls);
        assert!(!deck.options.slide_number);
        assert!(deck.options.progress);

        let flat = parse_deck(
            Some(
                "---\nslide-theme: light\nslide-background: \"#123456\"\nslide-speaker: true\n---\n",
            ),
            "# One\n",
            "Deck",
        );
        assert_eq!(flat.options.theme.as_deref(), Some("light"));
        assert_eq!(flat.options.background.as_deref(), Some("#123456"));
        assert!(flat.options.speaker);
    }

    #[test]
    fn empty_note_is_one_title_slide_and_bad_options_warn() {
        let deck = parse_deck(
            Some("---\nslides:\n  theme: ultraviolet\n  transition: zoom\n---\n"),
            "\n\n---\n\n",
            "My Talk",
        );
        assert_eq!(deck.slides.len(), 1);
        assert_eq!(deck.slides[0].markdown, "# My Talk");
        assert_eq!(deck.warnings.len(), 2);
    }

    /// Regression: the old bare ✕ sat over the window caption
    /// close button and, with no occlusion, one click exited the
    /// deck AND closed the app. The overlay must occlude and the
    /// exit control must be a labelled chip. (No GPUI test
    /// harness exists to click through, so this guards the two
    /// properties the fix rests on.)
    #[test]
    fn exit_chip_is_labelled_and_overlay_occludes() {
        let source = include_str!("slides.rs");
        assert!(source.contains("\"Exit presentation (Esc)\""));
        assert!(!source.contains("\"slides-close\""));
        let overlay = source
            .split("\"slides-overlay\"")
            .nth(1)
            .expect("overlay root");
        assert!(overlay[..overlay.len().min(600)].contains(".occlude()"));
    }

    #[test]
    fn html_export_has_sections_notes_and_nav() {
        let deck = parse_deck(None, "# One\n\n???\nsecret\n\n---\n\n# Two\n", "Talk");
        let html = deck_to_html("Talk", &deck);
        assert_eq!(html.matches("<section class=\"slide\">").count(), 2);
        assert!(html.contains("aside class=\"notes\""));
        assert!(html.contains("ArrowRight"));
        assert!(!deck_to_pdf_markdown(&deck).contains("secret"));
    }
}
