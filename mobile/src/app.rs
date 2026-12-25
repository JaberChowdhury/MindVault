//! Phone-first GPUI shell: single column + bottom nav on phones, list/note
//! split at >=700pt, drawer for folders, long-press note menus, edge
//! swipe-back, pinch zoom in the reading view, IME-aware bottom inset.
//!
//! Scrolling (with platform momentum) is gpui's `overflow_y_scroll` fed by
//! gpui-mobile's touch translation; text arrives through gpui-mobile's
//! software-keyboard callback as committed fragments.

use crate::layout::{
    APP_BAR_HEIGHT, BOTTOM_NAV_HEIGHT, EdgeSwipe, Insets, LIST_PANE_WIDTH, LONG_PRESS_MS,
    LayoutMode, MIN_TARGET, ROW_HEIGHT, body_font_size, bottom_obstruction, is_long_press,
    layout_mode, pinch_zoom,
};
use crate::markdown_view::{RenderBlock, Span, plain, render_blocks};
use crate::text_buffer::TextBuffer;
use crate::vault::{NoteMeta, Vault};
use gpui::{
    Context, Div, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PinchEvent, Window, div, prelude::*, px, rgb,
};
use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

thread_local! {
    /// Committed IME fragments waiting for the next frame.
    static PENDING_TEXT: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn install_keyboard_callback() {
    gpui_mobile::set_text_input_callback(Some(Box::new(|text: &str| {
        PENDING_TEXT.with(|pending| pending.borrow_mut().push(text.to_string()));
    })));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Notes,
    Search,
    Capture,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Search,
    Editor,
    CaptureTitle,
    CaptureBody,
}

struct Press {
    rel: PathBuf,
    at: Instant,
    x: f32,
    y: f32,
    moved: f32,
    long_fired: bool,
}

#[derive(Clone, Copy)]
struct Palette {
    bg: u32,
    surface: u32,
    surface_high: u32,
    text: u32,
    subtext: u32,
    accent: u32,
    danger: u32,
    border: u32,
}

fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            bg: 0x121318,
            surface: 0x1e1f25,
            surface_high: 0x282a2f,
            text: 0xe2e2e9,
            subtext: 0xc4c6d0,
            accent: 0x8ab4f8,
            danger: 0xf28b82,
            border: 0x3a3d46,
        }
    } else {
        Palette {
            bg: 0xf7f7fa,
            surface: 0xffffff,
            surface_high: 0xededf4,
            text: 0x1a1b20,
            subtext: 0x44474f,
            accent: 0x1a56db,
            danger: 0xb3261e,
            border: 0xd6d8e0,
        }
    }
}

pub struct MindVaultApp {
    vault: Vault,
    tab: Tab,
    folder: Option<String>,
    drawer_open: bool,
    selected: Option<PathBuf>,
    editing: bool,
    editor: TextBuffer,
    search: TextBuffer,
    capture_title: TextBuffer,
    capture_body: TextBuffer,
    focus: Option<Field>,
    menu_for: Option<PathBuf>,
    zoom: f32,
    status: String,
    dark: bool,
    press: Option<Press>,
    swipe: EdgeSwipe,
}

impl MindVaultApp {
    pub fn new(vault: Vault) -> Self {
        install_keyboard_callback();
        Self {
            vault,
            tab: Tab::Notes,
            folder: None,
            drawer_open: false,
            selected: None,
            editing: false,
            editor: TextBuffer::default(),
            search: TextBuffer::default(),
            capture_title: TextBuffer::default(),
            capture_body: TextBuffer::default(),
            focus: None,
            menu_for: None,
            zoom: 1.0,
            status: String::new(),
            dark: true,
            press: None,
            swipe: EdgeSwipe::default(),
        }
    }

    fn drain_pending_text(&mut self) {
        let fragments: Vec<String> =
            PENDING_TEXT.with(|pending| pending.borrow_mut().drain(..).collect());
        if fragments.is_empty() {
            return;
        }
        let Some(field) = self.focus else { return };
        let mut changed = false;
        for fragment in &fragments {
            // Search/capture titles are single-line: Enter dismisses instead.
            if fragment == "\r" && matches!(field, Field::Search | Field::CaptureTitle) {
                self.unfocus();
                continue;
            }
            changed |= match field {
                Field::Search => self.search.apply_fragment(fragment),
                Field::Editor => self.editor.apply_fragment(fragment),
                Field::CaptureTitle => self.capture_title.apply_fragment(fragment),
                Field::CaptureBody => self.capture_body.apply_fragment(fragment),
            };
        }
        if changed && field == Field::Editor {
            self.save_editor();
        }
    }

    fn save_editor(&mut self) {
        if let Some(rel) = self.selected.clone() {
            match self.vault.write_note(&rel, &self.editor.text) {
                Ok(()) => self.status = "Saved".into(),
                Err(err) => self.status = format!("Save failed: {err}"),
            }
        }
    }

    fn focus_field(&mut self, field: Field) {
        self.focus = Some(field);
        install_keyboard_callback();
        gpui_mobile::show_keyboard();
    }

    fn unfocus(&mut self) {
        self.focus = None;
        gpui_mobile::hide_keyboard();
    }

    fn open_note(&mut self, rel: PathBuf) {
        match self.vault.read(&rel) {
            Ok(body) => {
                self.editor = TextBuffer::new(body);
                self.selected = Some(rel);
                self.editing = false;
                self.menu_for = None;
                self.status.clear();
            }
            Err(err) => self.status = format!("Could not open note: {err}"),
        }
    }

    fn back(&mut self) {
        if self.editing {
            self.save_editor();
            self.editing = false;
            self.unfocus();
        } else {
            self.selected = None;
            self.menu_for = None;
        }
    }

    fn visible_notes(&self) -> Vec<NoteMeta> {
        let notes = if self.tab == Tab::Search {
            self.vault.search(&self.search.text)
        } else {
            self.vault.notes()
        };
        match &self.folder {
            Some(folder) if self.tab == Tab::Notes => {
                notes.into_iter().filter(|n| &n.folder == folder).collect()
            }
            _ => notes,
        }
    }

    fn safe_area(&self) -> Insets {
        #[cfg(target_os = "android")]
        {
            if let Some(platform) = gpui_mobile::android::jni::platform() {
                if let Some(win) = platform.primary_window() {
                    let i = win.safe_area_insets_logical();
                    return Insets {
                        top: i.top,
                        bottom: i.bottom,
                        left: i.left,
                        right: i.right,
                    };
                }
            }
            Insets::default()
        }
        #[cfg(not(target_os = "android"))]
        {
            let (top, bottom, left, right) = gpui_mobile::safe_area_insets();
            Insets {
                top,
                bottom,
                left,
                right,
            }
        }
    }
}

// ── small building blocks ────────────────────────────────────────────────────

fn tap(
    label: impl Into<String>,
    p: Palette,
    active: bool,
    listener: impl Fn(&MouseDownEvent, &mut Window, &mut gpui::App) + 'static,
) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .min_h(px(MIN_TARGET))
        .px_3()
        .rounded_lg()
        .bg(rgb(if active { p.surface_high } else { p.surface }))
        .text_color(rgb(if active { p.accent } else { p.text }))
        .text_size(px(15.0))
        .child(label.into())
        .on_mouse_down(MouseButton::Left, listener)
}

fn span_div(span: &Span, p: Palette, size: f32) -> Div {
    let mut d = div().text_size(px(size)).child(span.text.clone());
    if span.bold {
        d = d.font_weight(FontWeight::BOLD);
    }
    if span.italic {
        d = d.italic();
    }
    if span.strike {
        d = d.line_through();
    }
    if span.code {
        d = d
            .font_family("monospace")
            .bg(rgb(p.surface_high))
            .rounded_sm()
            .px_1();
    }
    if span.link.is_some() {
        d = d.text_color(rgb(p.accent)).underline();
    }
    d
}

/// Inline spans as a wrapping row; link spans open via url_launcher.
fn inline(spans: &[Span], p: Palette, size: f32, cx: &mut Context<MindVaultApp>) -> Div {
    let mut row = div().flex().flex_row().flex_wrap().items_baseline();
    for span in spans {
        let mut d = span_div(span, p, size);
        if let Some(url) = span.link.clone() {
            d = d.on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _ev, _window, cx| {
                    if url.starts_with("http://") || url.starts_with("https://") {
                        if let Err(err) = gpui_mobile::packages::url_launcher::launch_url(&url) {
                            this.status = format!("Could not open link: {err}");
                        }
                    } else {
                        this.status = format!("Link not opened on mobile yet: {url}");
                    }
                    cx.notify();
                }),
            );
        }
        row = row.child(d);
    }
    row
}

impl MindVaultApp {
    fn render_note_list(&mut self, p: Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let notes = self.visible_notes();
        let mut list = div()
            .id("note-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .px_3()
            .py_2()
            .gap_2();
        if notes.is_empty() {
            list = list.child(
                div()
                    .py_6()
                    .text_color(rgb(p.subtext))
                    .child("No notes here yet. Capture the first one."),
            );
        }
        for note in notes {
            let rel_down = note.rel_path.clone();
            let rel_move = note.rel_path.clone();
            let rel_up = note.rel_path.clone();
            let selected = self.selected.as_ref() == Some(&note.rel_path);
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .justify_center()
                    .min_h(px(ROW_HEIGHT))
                    .px_3()
                    .py_2()
                    .rounded_lg()
                    .bg(rgb(if selected { p.surface_high } else { p.surface }))
                    .child(
                        div()
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .truncate()
                            .child(note.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(p.subtext))
                            .truncate()
                            .child(format!("{} · {}", note.display_folder(), note.excerpt)),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _window, cx| {
                            this.press = Some(Press {
                                rel: rel_down.clone(),
                                at: Instant::now(),
                                x: ev.position.x.as_f32(),
                                y: ev.position.y.as_f32(),
                                moved: 0.0,
                                long_fired: false,
                            });
                            // Long-press menu appears while still holding.
                            let rel = rel_down.clone();
                            cx.spawn(async move |this, cx| {
                                cx.background_executor()
                                    .timer(Duration::from_millis(LONG_PRESS_MS))
                                    .await;
                                let _ = this.update(cx, |this, cx| {
                                    if let Some(press) = &mut this.press {
                                        if press.rel == rel
                                            && is_long_press(
                                                press.at.elapsed().as_millis() as u64,
                                                press.moved,
                                            )
                                        {
                                            press.long_fired = true;
                                            this.menu_for = Some(rel.clone());
                                            cx.notify();
                                        }
                                    }
                                });
                            })
                            .detach();
                        }),
                    )
                    .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _window, _cx| {
                        if let Some(press) = &mut this.press {
                            if press.rel == rel_move {
                                let dx = ev.position.x.as_f32() - press.x;
                                let dy = ev.position.y.as_f32() - press.y;
                                press.moved = press.moved.max((dx * dx + dy * dy).sqrt());
                            }
                        }
                    }))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _ev: &MouseUpEvent, _window, cx| {
                            if let Some(press) = this.press.take() {
                                if press.rel == rel_up
                                    && !press.long_fired
                                    && !is_long_press(
                                        press.at.elapsed().as_millis() as u64,
                                        press.moved,
                                    )
                                    && press.moved <= 10.0
                                {
                                    this.open_note(rel_up.clone());
                                }
                            }
                            cx.notify();
                        }),
                    ),
            );
        }
        list.into_any_element()
    }

    fn render_drawer(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let mut drawer = div()
            .flex()
            .flex_col()
            .w(px(260.0))
            .h_full()
            .bg(rgb(p.surface))
            .border_r_1()
            .border_color(rgb(p.border))
            .px_3()
            .py_3()
            .gap_1()
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(rgb(p.subtext))
                    .py_1()
                    .child("FOLDERS"),
            )
            .child(tap(
                "All notes",
                p,
                self.folder.is_none(),
                cx.listener(|this, _ev, _window, cx| {
                    this.folder = None;
                    this.drawer_open = false;
                    cx.notify();
                }),
            ));
        for folder in self.vault.folders() {
            let active = self.folder.as_deref() == Some(folder.as_str());
            let picked = folder.clone();
            drawer = drawer.child(tap(
                folder,
                p,
                active,
                cx.listener(move |this, _ev, _window, cx| {
                    this.folder = Some(picked.clone());
                    this.drawer_open = false;
                    cx.notify();
                }),
            ));
        }
        drawer.child(
            div()
                .pt_4()
                .text_size(px(12.0))
                .text_color(rgb(p.subtext))
                .child(
                    "External vault folders (Android SAF / iCloud) are not \
                     supported yet — notes live in the app-private vault.",
                ),
        )
    }

    fn render_note(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let Some(rel) = self.selected.clone() else {
            return div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(p.subtext))
                .child("Select a note");
        };
        let title = rel
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut pane = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _window, _cx| {
                    this.swipe
                        .down(ev.position.x.as_f32(), ev.position.y.as_f32());
                }),
            )
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _window, cx| {
                if this
                    .swipe
                    .moved(ev.position.x.as_f32(), ev.position.y.as_f32())
                {
                    this.back();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseUpEvent, _window, _cx| this.swipe.up()),
            )
            .on_pinch(cx.listener(|this, ev: &PinchEvent, _window, cx| {
                this.zoom = pinch_zoom(this.zoom, ev.delta);
                cx.notify();
            }));

        // Header: back / title / read-edit toggle (44pt targets).
        let editing = self.editing;
        pane = pane.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .min_h(px(APP_BAR_HEIGHT))
                .child(tap(
                    "‹ Back",
                    p,
                    false,
                    cx.listener(|this, _ev, _window, cx| {
                        this.back();
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .flex_1()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title),
                )
                .child(tap(
                    if editing { "Read" } else { "Edit" },
                    p,
                    editing,
                    cx.listener(|this, _ev, _window, cx| {
                        if this.editing {
                            this.save_editor();
                            this.editing = false;
                            this.unfocus();
                        } else {
                            this.editing = true;
                            this.focus_field(Field::Editor);
                        }
                        cx.notify();
                    }),
                )),
        );

        if editing {
            pane = pane.child(
                div()
                    .id("editor-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .px_4()
                    .py_3()
                    .child(
                        div()
                            .font_family("monospace")
                            .text_size(px(15.0))
                            .child(self.editor.with_caret()),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.focus_field(Field::Editor);
                            cx.notify();
                        }),
                    ),
            );
        } else {
            let body = self.editor.text.clone();
            let size = body_font_size(self.zoom);
            let mut scroll = div()
                .id("note-scroll")
                .flex_1()
                .overflow_y_scroll()
                .px_4()
                .py_3()
                .flex()
                .flex_col()
                .gap_3();
            for block in render_blocks(&body) {
                scroll = scroll.child(self.render_block(block, p, size, cx));
            }
            pane = pane.child(scroll);
        }
        pane
    }

    fn render_block(
        &mut self,
        block: RenderBlock,
        p: Palette,
        size: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        match block {
            RenderBlock::Heading { level, spans } => {
                let scale = [1.9, 1.55, 1.3, 1.15, 1.05, 1.0][(level.clamp(1, 6) - 1) as usize];
                div().font_weight(FontWeight::BOLD).pt_2().child(inline(
                    &spans,
                    p,
                    size * scale,
                    cx,
                ))
            }
            RenderBlock::Paragraph { spans, quote } => {
                let mut d = div().child(inline(&spans, p, size, cx));
                if quote {
                    d = d
                        .border_l_2()
                        .border_color(rgb(p.accent))
                        .pl_3()
                        .text_color(rgb(p.subtext));
                }
                d
            }
            RenderBlock::Bullet { indent, spans } => div()
                .flex()
                .flex_row()
                .gap_2()
                .pl(px(16.0 * indent as f32))
                .child(div().child("•"))
                .child(div().flex_1().child(inline(&spans, p, size, cx))),
            RenderBlock::Ordered {
                indent,
                number,
                spans,
            } => div()
                .flex()
                .flex_row()
                .gap_2()
                .pl(px(16.0 * indent as f32))
                .child(div().child(format!("{number}.")))
                .child(div().flex_1().child(inline(&spans, p, size, cx))),
            RenderBlock::Task {
                indent,
                checked,
                spans,
            } => {
                let label = plain(&spans);
                let mut d = div()
                    .flex()
                    .flex_row()
                    .gap_2()
                    .items_center()
                    .min_h(px(MIN_TARGET))
                    .pl(px(16.0 * indent as f32))
                    .child(div().text_size(px(size * 1.15)).child(if checked {
                        "[x]"
                    } else {
                        "[ ]"
                    }))
                    .child(div().flex_1().child(inline(&spans, p, size, cx)));
                if checked {
                    d = d.text_color(rgb(p.subtext));
                }
                // Tapping a task toggles it in the source and saves.
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _ev, _window, cx| {
                        this.toggle_task(&label);
                        cx.notify();
                    }),
                )
            }
            RenderBlock::Code { language, code } => div()
                .flex()
                .flex_col()
                .rounded_lg()
                .bg(rgb(p.surface))
                .px_3()
                .py_2()
                .when_some(language, |d, lang| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(rgb(p.subtext))
                            .child(lang),
                    )
                })
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(size * 0.85))
                        .child(code),
                ),
            RenderBlock::Stub { label, source } => div()
                .flex()
                .flex_col()
                .rounded_lg()
                .border_1()
                .border_color(rgb(p.border))
                .px_3()
                .py_2()
                .gap_1()
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(p.subtext))
                        .child(label),
                )
                .child(
                    div()
                        .font_family("monospace")
                        .text_size(px(size * 0.85))
                        .child(source),
                ),
            RenderBlock::LinkRow { label, url } => {
                let shown = url.clone();
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .justify_center()
                    .min_h(px(MIN_TARGET))
                    .rounded_lg()
                    .bg(rgb(p.surface))
                    .px_3()
                    .child(div().child(label))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(p.accent))
                            .truncate()
                            .child(shown),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _ev, _window, cx| {
                            if url.starts_with("http") {
                                if let Err(err) =
                                    gpui_mobile::packages::url_launcher::launch_url(&url)
                                {
                                    this.status = format!("Could not open link: {err}");
                                }
                            } else {
                                this.status = "Local attachments are not on mobile yet".into();
                            }
                            cx.notify();
                        }),
                    )
            }
            RenderBlock::Rule => div().h(px(1.0)).w_full().bg(rgb(p.border)),
        }
    }

    fn toggle_task(&mut self, label: &str) {
        // Flip the first task line whose text matches; source stays canonical.
        let mut lines: Vec<String> = self.editor.text.lines().map(str::to_string).collect();
        for line in &mut lines {
            let trimmed = line.trim_start();
            for (from, to) in [
                ("- [ ] ", "- [x] "),
                ("- [x] ", "- [ ] "),
                ("- [X] ", "- [ ] "),
            ] {
                if let Some(rest) = trimmed.strip_prefix(from) {
                    if rest.trim() == label.trim() {
                        let indent = &line[..line.len() - trimmed.len()];
                        *line = format!("{indent}{to}{rest}");
                        self.editor.text = lines.join("\n");
                        if self.editor.cursor > self.editor.text.len() {
                            self.editor.cursor = self.editor.text.len();
                        }
                        self.save_editor();
                        return;
                    }
                }
            }
        }
    }

    fn render_capture(&mut self, p: Palette, cx: &mut Context<Self>) -> Div {
        let title = if self.capture_title.text.is_empty() && self.focus != Some(Field::CaptureTitle)
        {
            "Title".to_string()
        } else {
            self.capture_title.with_caret()
        };
        let body = if self.capture_body.text.is_empty() && self.focus != Some(Field::CaptureBody) {
            "Write it down…".to_string()
        } else {
            self.capture_body.with_caret()
        };
        div()
            .flex()
            .flex_col()
            .flex_1()
            .px_4()
            .py_3()
            .gap_3()
            .child(
                div()
                    .min_h(px(MIN_TARGET))
                    .flex()
                    .items_center()
                    .rounded_lg()
                    .bg(rgb(p.surface))
                    .px_3()
                    .text_size(px(17.0))
                    .child(title)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.focus_field(Field::CaptureTitle);
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .id("capture-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .rounded_lg()
                    .bg(rgb(p.surface))
                    .px_3()
                    .py_3()
                    .child(div().text_size(px(16.0)).child(body))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.focus_field(Field::CaptureBody);
                            cx.notify();
                        }),
                    ),
            )
            .child(tap(
                "Save note",
                p,
                true,
                cx.listener(|this, _ev, _window, cx| {
                    let title = this.capture_title.text.clone();
                    let body = this.capture_body.text.clone();
                    match this.vault.create(&title, &body) {
                        Ok(rel) => {
                            this.capture_title.clear();
                            this.capture_body.clear();
                            this.unfocus();
                            this.tab = Tab::Notes;
                            this.open_note(rel);
                            this.status = "Captured".into();
                        }
                        Err(err) => this.status = format!("Capture failed: {err}"),
                    }
                    cx.notify();
                }),
            ))
    }

    fn render_settings(&mut self, p: Palette, cx: &mut Context<Self>) -> gpui::AnyElement {
        let root = self.vault.root().display().to_string();
        let count = self.vault.notes().len();
        div()
            .id("settings-scroll")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .px_4()
            .py_3()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .rounded_lg()
                    .bg(rgb(p.surface))
                    .px_3()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Vault"))
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(rgb(p.subtext))
                            .child(format!("{count} notes · app-private folder")),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_family("monospace")
                            .text_color(rgb(p.subtext))
                            .child(root),
                    ),
            )
            .child(tap(
                if self.dark {
                    "Theme: Dark (tap for light)"
                } else {
                    "Theme: Light (tap for dark)"
                },
                p,
                false,
                cx.listener(|this, _ev, _window, cx| {
                    this.dark = !this.dark;
                    cx.notify();
                }),
            ))
            .child(
                div()
                    .rounded_lg()
                    .border_1()
                    .border_color(rgb(p.border))
                    .px_3()
                    .py_3()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Not yet on mobile"),
                    )
                    .child(div().text_size(px(13.0)).text_color(rgb(p.subtext)).child(
                        "External vault folders (Android SAF / iCloud), sync, \
                         mermaid/table rendering, and attachments. The file \
                         picker in gpui-mobile imports copies, so external \
                         vaults wait for a real folder API rather than \
                         pretending a copy is your vault.",
                    )),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(p.subtext))
                    .child("MindVault mobile · gpui 0.3 + gpui-mobile"),
            )
            .into_any_element()
    }

    fn render_menu(&mut self, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let rel = self.menu_for.clone()?;
        let name = rel
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let open_rel = rel.clone();
        let edit_rel = rel.clone();
        let trash_rel = rel.clone();
        Some(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_end()
                .bg(gpui::rgba(0x00000066))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _ev, _window, cx| {
                        this.menu_for = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .bg(rgb(p.surface))
                        .rounded_t_lg()
                        .px_4()
                        .py_3()
                        .gap_1()
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .py_1()
                                .truncate()
                                .child(name),
                        )
                        .child(tap(
                            "Open",
                            p,
                            false,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.open_note(open_rel.clone());
                                cx.notify();
                            }),
                        ))
                        .child(tap(
                            "Edit",
                            p,
                            false,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.open_note(edit_rel.clone());
                                this.editing = true;
                                this.focus_field(Field::Editor);
                                cx.notify();
                            }),
                        ))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .min_h(px(MIN_TARGET))
                                .rounded_lg()
                                .bg(rgb(p.surface))
                                .text_color(rgb(p.danger))
                                .child("Move to trash")
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _ev, _window, cx| {
                                        match this.vault.trash(&trash_rel) {
                                            Ok(()) => {
                                                if this.selected.as_ref() == Some(&trash_rel) {
                                                    this.selected = None;
                                                }
                                                this.status = "Moved to trash".into();
                                            }
                                            Err(err) => {
                                                this.status = format!("Trash failed: {err}")
                                            }
                                        }
                                        this.menu_for = None;
                                        cx.notify();
                                    }),
                                ),
                        ),
                ),
        )
    }
}

impl Render for MindVaultApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drain_pending_text();
        let p = palette(self.dark);
        let safe = self.safe_area();
        let keyboard = gpui_mobile::keyboard_height();
        let width = window.viewport_size().width.as_f32();
        let mode = layout_mode(width);
        let show_note = self.selected.is_some() && matches!(self.tab, Tab::Notes | Tab::Search);
        let phone_note = show_note && mode == LayoutMode::Phone;

        let mut root = div()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, cx| {
                if ev.keystroke.key == "escape" {
                    if this.drawer_open {
                        this.drawer_open = false;
                    } else if this.menu_for.is_some() {
                        this.menu_for = None;
                    } else if this.focus.is_some() {
                        this.unfocus();
                    } else if this.selected.is_some() {
                        this.back();
                    }
                    cx.notify();
                }
            }))
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(rgb(p.bg))
            .text_color(rgb(p.text));

        if safe.top > 0.0 {
            root = root.child(div().w_full().h(px(safe.top)));
        }

        // App bar (hidden while reading a note on phone; the note has its own).
        if !phone_note {
            let title = match self.tab {
                Tab::Notes => self
                    .folder
                    .clone()
                    .unwrap_or_else(|| "MindVault".to_string()),
                Tab::Search => "Search".to_string(),
                Tab::Capture => "Capture".to_string(),
                Tab::Settings => "Settings".to_string(),
            };
            let mut bar = div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .px_2()
                .min_h(px(APP_BAR_HEIGHT));
            if self.tab == Tab::Notes {
                bar = bar.child(tap(
                    "Menu",
                    p,
                    self.drawer_open,
                    cx.listener(|this, _ev, _window, cx| {
                        this.drawer_open = !this.drawer_open;
                        cx.notify();
                    }),
                ));
            }
            bar = bar.child(
                div()
                    .flex_1()
                    .text_size(px(19.0))
                    .font_weight(FontWeight::BOLD)
                    .truncate()
                    .child(title),
            );
            if self.tab == Tab::Notes {
                bar = bar.child(tap(
                    "+ New",
                    p,
                    false,
                    cx.listener(|this, _ev, _window, cx| {
                        this.tab = Tab::Capture;
                        this.focus_field(Field::CaptureTitle);
                        cx.notify();
                    }),
                ));
            }
            root = root.child(bar);
        }

        // Search field.
        if self.tab == Tab::Search && !phone_note {
            let query = if self.search.text.is_empty() && self.focus != Some(Field::Search) {
                "Search titles and notes…".to_string()
            } else {
                self.search.with_caret()
            };
            root = root.child(
                div()
                    .mx_3()
                    .mb_2()
                    .min_h(px(MIN_TARGET))
                    .flex()
                    .items_center()
                    .rounded_lg()
                    .bg(rgb(p.surface))
                    .px_3()
                    .child(query)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev, _window, cx| {
                            this.focus_field(Field::Search);
                            cx.notify();
                        }),
                    ),
            );
        }

        // Body.
        let mut body = div().flex().flex_row().flex_1().min_h(px(0.0)).min_w_0().overflow_hidden();
        if self.drawer_open && self.tab == Tab::Notes && !phone_note {
            body = body.child(self.render_drawer(p, cx));
        }
        match self.tab {
            Tab::Notes | Tab::Search => {
                if mode == LayoutMode::TwoPane {
                    body = body.child(
                        div()
                            .flex()
                            .flex_col()
                            .w(px(LIST_PANE_WIDTH))
                            .border_r_1()
                            .border_color(rgb(p.border))
                            .child(self.render_note_list(p, cx)),
                    );
                    body = body.child(self.render_note(p, cx));
                } else if show_note {
                    body = body.child(self.render_note(p, cx));
                } else {
                    body = body.child(self.render_note_list(p, cx));
                }
            }
            Tab::Capture => body = body.child(self.render_capture(p, cx)),
            Tab::Settings => body = body.child(self.render_settings(p, cx)),
        }
        root = root.child(body);

        if !self.status.is_empty() {
            root = root.child(
                div()
                    .px_4()
                    .py_1()
                    .text_size(px(12.0))
                    .text_color(rgb(p.subtext))
                    .child(self.status.clone()),
            );
        }

        // Bottom nav, hidden while the keyboard is up (the keyboard inset
        // below takes its place so content is never covered).
        if keyboard <= 0.0 {
            let mut nav = div()
                .flex()
                .flex_row()
                .h(px(BOTTOM_NAV_HEIGHT))
                .bg(rgb(p.surface))
                .border_t_1()
                .border_color(rgb(p.border));
            for (tab, label) in [
                (Tab::Notes, "Notes"),
                (Tab::Search, "Search"),
                (Tab::Capture, "Capture"),
                (Tab::Settings, "Settings"),
            ] {
                let active = self.tab == tab;
                nav = nav.child(
                    div()
                        .flex_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .min_h(px(MIN_TARGET))
                        .text_size(px(14.0))
                        .font_weight(if active {
                            FontWeight::BOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(rgb(if active { p.accent } else { p.subtext }))
                        .child(label)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _ev, _window, cx| {
                                this.tab = tab;
                                this.menu_for = None;
                                if tab == Tab::Search {
                                    this.focus_field(Field::Search);
                                } else if tab == Tab::Capture {
                                    this.focus_field(Field::CaptureTitle);
                                } else {
                                    this.unfocus();
                                }
                                cx.notify();
                            }),
                        ),
                );
            }
            root = root.child(nav);
        }

        let obstruction = bottom_obstruction(safe.bottom, keyboard);
        if obstruction > 0.0 {
            root = root.child(div().w_full().h(px(obstruction)));
        }

        if let Some(menu) = self.render_menu(p, cx) {
            root = root.child(menu);
        }
        root
    }
}
