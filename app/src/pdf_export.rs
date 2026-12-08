use std::path::PathBuf;

use gpui::{AnyElement, Context, Entity, SharedString, Window, prelude::*, px};
use markdown2pdf::config::{load_config_strict_with_overrides, ConfigSource};
use markdown2pdf::fonts::FontConfig;
use theme::Theme;
use ui::input::{FieldEvent, TextField};
use ui::scroll;
use ui::stack;

use crate::app::NotesApp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PageSize {
    A4,
    Letter,
    A3,
    Legal,
}
impl PageSize {
    pub const ALL: [Self; 4] = [Self::A4, Self::Letter, Self::A3, Self::Legal];
    pub fn label(self) -> &'static str {
        match self { Self::A4 => "A4", Self::Letter => "Letter", Self::A3 => "A3", Self::Legal => "Legal" }
    }
    pub fn config_value(self) -> &'static str {
        match self { Self::A4 => "A4", Self::Letter => "Letter", Self::A3 => "A3", Self::Legal => "Legal" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Portrait,
    Landscape,
}
impl Orientation {
    pub const ALL: [Self; 2] = [Self::Portrait, Self::Landscape];
    pub fn label(self) -> &'static str {
        match self { Self::Portrait => "Portrait", Self::Landscape => "Landscape" }
    }
    pub fn config_value(self) -> &'static str {
        match self { Self::Portrait => "portrait", Self::Landscape => "landscape" }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
    Justify,
}
impl Align {
    pub const ALL: [Self; 4] = [Self::Left, Self::Center, Self::Right, Self::Justify];
    pub fn label(self) -> &'static str {
        match self { Self::Left => "Left", Self::Center => "Center", Self::Right => "Right", Self::Justify => "Justify" }
    }
    pub fn config_value(self) -> &'static str {
        match self { Self::Left => "left", Self::Center => "center", Self::Right => "right", Self::Justify => "justify" }
    }
}

const THEMES: &[&str] = &["default", "github", "academic", "minimal", "compact", "modern"];

pub struct PdfExportState {
    pub open: bool,
    pub theme: &'static str,
    pub page_size: PageSize,
    pub orientation: Orientation,
    pub align: Align,
    pub toc: bool,
    pub body_font: String,
    pub code_font: String,
    pub status: Option<String>,
    pub error: Option<String>,
    pub exporting: bool,
    pub font_filter: String,
    pub picking_body_font: bool,
    pub picking_code_font: bool,
    pub system_fonts: Vec<String>,
    pub title: Entity<TextField>,
    pub author: Entity<TextField>,
    pub subject: Entity<TextField>,
    pub font_size: Entity<TextField>,
    pub line_height: Entity<TextField>,
    pub margin_top: Entity<TextField>,
    pub margin_right: Entity<TextField>,
    pub margin_bottom: Entity<TextField>,
    pub margin_left: Entity<TextField>,
    pub font_filter_input: Entity<TextField>,
}

impl PdfExportState {
    pub fn new(cx: &mut Context<NotesApp>) -> Self {
        let make = |cx: &mut Context<NotesApp>, placeholder: &str, value: &str| {
            cx.new(|cx| {
                let mut f = TextField::new(cx).with_placeholder(placeholder);
                if !value.is_empty() {
                    f.set_content(value.to_string(), cx);
                }
                f
            })
        };

        let title = make(cx, "Document title (optional)", "");
        let author = make(cx, "Author (optional)", "");
        let subject = make(cx, "Subject (optional)", "");
        let font_size = make(cx, "11", "11");
        let line_height = make(cx, "1.5", "1.5");
        let margin_top = make(cx, "22.6", "22.6");
        let margin_right = make(cx, "22.6", "22.6");
        let margin_bottom = make(cx, "22.6", "22.6");
        let margin_left = make(cx, "22.6", "22.6");
        let font_filter_input = cx.new(|cx| TextField::new(cx).with_placeholder("Filter fonts..."));
        cx.subscribe(&font_filter_input, |this, _, event, cx| {
            if let FieldEvent::Changed(_) = event {
                this.pdf_export_state_mut().font_filter = this.pdf_export_state().font_filter_input.read(cx).content().to_string();
                cx.notify();
            }
        })
        .detach();

        let system_fonts = load_system_fonts();

        Self {
            open: false,
            theme: "default",
            page_size: PageSize::A4,
            orientation: Orientation::Portrait,
            align: Align::Left,
            toc: false,
            body_font: "Helvetica".to_string(),
            code_font: "Courier".to_string(),
            status: None,
            error: None,
            exporting: false,
            font_filter: String::new(),
            picking_body_font: false,
            picking_code_font: false,
            system_fonts,
            title,
            author,
            subject,
            font_size,
            line_height,
            margin_top,
            margin_right,
            margin_bottom,
            margin_left,
            font_filter_input,
        }
    }
}

fn load_system_fonts() -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let source = font_kit::source::SystemSource::new();
    if let Ok(families) = source.all_families() {
        names = families;
    }
    names.sort();
    names.dedup();
    if names.is_empty() {
        names = ["Helvetica", "Times", "Courier", "Georgia", "Arial"]
            .into_iter().map(|s| s.to_string()).collect();
    }
    names
}

fn field_value(field: &Entity<TextField>, cx: &Context<NotesApp>) -> String {
    field.read(cx).content().to_string()
}

fn parse_f32(value: &str, default: f32) -> f32 {
    value.trim().parse::<f32>().unwrap_or(default)
}

fn render_mermaid_for_pdf(markdown: &str) -> String {
    let mut out = String::new();
    let mut rest = markdown;
    let mut idx = 0usize;
    while let Some(start) = rest.find("```mermaid") {
        let (before, after_fence) = rest.split_at(start);
        out.push_str(before);
        let after = &after_fence["```mermaid".len()..];
        let Some(end) = after.find("```") else {
            out.push_str(after_fence);
            return out;
        };
        let code = &after[..end];
        let code = code.strip_prefix("\r\n").or_else(|| code.strip_prefix('\n')).unwrap_or(code);
        let code = code.trim_end_matches(['\r', '\n']);
        let rendered = mermaid::render(code, &mermaid::Options::default(), &mermaid::Metrics);
        if let Ok(drawing) = rendered {
            let tmp = std::env::temp_dir().join(format!("mindvault-mermaid-{}-{}.svg", std::process::id(), idx));
            if std::fs::write(&tmp, drawing.svg.as_bytes()).is_ok() {
                let path = tmp.to_string_lossy().replace('\\', "/");
                out.push_str("![Mermaid diagram](");
                out.push_str(&path);
                out.push_str(")\n\n");
                idx += 1;
            } else {
                out.push_str(&after_fence[..("```mermaid".len() + end + 3)]);
            }
        } else {
            out.push_str(&after_fence[..("```mermaid".len() + end + 3)]);
        }
        let mut tail = &after[end + 3..];
        if let Some(s) = tail.strip_prefix("\r\n") { tail = s; }
        else if let Some(s) = tail.strip_prefix('\n') { tail = s; }
        rest = tail;
    }
    out.push_str(rest);
    out
}

pub fn open_export_dialog(app: &mut NotesApp, _window: &mut Window, cx: &mut Context<NotesApp>) {
    let Some((note_title, markdown, note_path)) = app.active_note_export_info() else {
        app.pdf_export_state_mut().error = Some("No active note to export.".to_string());
        app.pdf_export_state_mut().open = true;
        cx.notify();
        return;
    };

    let mut default_name = if note_title.trim().is_empty() { "note".to_string() } else { note_title.clone() };
    default_name = sanitize_filename(&default_name);
    if default_name.to_lowercase().ends_with(".pdf") { default_name.truncate(default_name.len().saturating_sub(4)); }
    default_name.push_str(".pdf");
    let suggested_name = default_name.clone();

    let state = app.pdf_export_state();
    let theme = state.theme;
    let page_size = state.page_size;
    let orientation = state.orientation;
    let align = state.align;
    let toc = state.toc;
    let body_font = state.body_font.clone();
    let code_font = state.code_font.clone();
    let title = field_value(&state.title, cx);
    let author = field_value(&state.author, cx);
    let subject = field_value(&state.subject, cx);
    let font_size = parse_f32(&field_value(&state.font_size, cx), 11.0);
    let line_height = parse_f32(&field_value(&state.line_height, cx), 1.5);
    let mt = parse_f32(&field_value(&state.margin_top, cx), 22.6);
    let mr = parse_f32(&field_value(&state.margin_right, cx), 22.6);
    let mb = parse_f32(&field_value(&state.margin_bottom, cx), 22.6);
    let ml = parse_f32(&field_value(&state.margin_left, cx), 22.6);

    let (dir, suggested_name) = if let Some(p) = note_path.as_ref() {
        if let Some(parent) = p.parent() {
            (parent.to_path_buf(), suggested_name.clone())
        } else {
            (std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")), suggested_name.clone())
        }
    } else {
        (std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")), suggested_name.clone())
    };
    let receiver = cx.prompt_for_new_path(&dir, Some(&suggested_name));
    cx.spawn(async move |this, cx| {
        let Ok(Ok(Some(path))) = receiver.await else { return; };
        let mut path = path;
        if path.extension().is_none() {
            path.set_extension("pdf");
        }

        let toml = build_config_toml(
            theme,
            page_size,
            orientation,
            align,
            toc,
            &title,
            &author,
            &subject,
            font_size,
            line_height,
            mt, mr, mb, ml,
        );

        let result = (|| -> Result<(), String> {
            let markdown = render_mermaid_for_pdf(&markdown);
            let style = load_config_strict_with_overrides(ConfigSource::Default, Some(theme), Some(&toml))
                .map_err(|e| e.to_string())?;
            let fonts = FontConfig::new()
                .with_default_font(&body_font)
                .with_code_font(&code_font);
            let bytes = markdown2pdf::parse_into_bytes_with_style(markdown, style, Some(&fonts))
                .map_err(|e| e.to_string())?;
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            Ok(())
        })();

        this.update(cx, |this, cx| {
            let st = this.pdf_export_state_mut();
            st.exporting = false;
            match result {
                Ok(()) => {
                    st.error = None;
                    st.status = Some(format!("Exported PDF to {}", path.display()));
                    st.open = false;
                }
                Err(err) => {
                    st.status = None;
                    st.error = Some(err);
                }
            }
            cx.notify();
        }).ok();
    })
    .detach();
}

fn build_config_toml(
    _theme: &str,
    page_size: PageSize,
    orientation: Orientation,
    align: Align,
    toc: bool,
    title: &str,
    author: &str,
    subject: &str,
    font_size: f32,
    line_height: f32,
    mt: f32, mr: f32, mb: f32, ml: f32,
) -> String {
    let mut out = String::new();
    out.push_str("[page]\n");
    out.push_str(&format!("size = \"{}\"\n", page_size.config_value()));
    out.push_str(&format!("orientation = \"{}\"\n", orientation.config_value()));
    out.push_str(&format!("margins = {{ top = {:.2}, right = {:.2}, bottom = {:.2}, left = {:.2} }}\n", mt, mr, mb, ml));

    out.push_str("\n[defaults]\n");
    out.push_str(&format!("font_size_pt = {:.2}\n", font_size.clamp(6.0, 72.0)));
    out.push_str(&format!("line_height = {:.2}\n", line_height.clamp(0.8, 4.0)));

    out.push_str("\n[paragraph]\n");
    out.push_str(&format!("text_align = \"{}\"\n", align.config_value()));

    out.push_str("\n[toc]\n");
    out.push_str(&format!("enabled = {}\n", if toc { "true" } else { "false" }));
    out.push_str("max_depth = 3\n");

    if !title.trim().is_empty() || !author.trim().is_empty() || !subject.trim().is_empty() {
        out.push_str("\n[metadata]\n");
        if !title.trim().is_empty() { out.push_str(&format!("title = {:?}\n", title.trim())); }
        if !author.trim().is_empty() { out.push_str(&format!("author = {:?}\n", author.trim())); }
        if !subject.trim().is_empty() { out.push_str(&format!("subject = {:?}\n", subject.trim())); }
    }

    out
}

fn sanitize_filename(name: &str) -> String {
    let mut out: String = name.chars().map(|c| match c {
        '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
        c if c.is_control() => '_',
        c => c,
    }).collect();
    out = out.trim().trim_matches('.').to_string();
    if out.is_empty() { "note".to_string() } else { out }
}


fn chip(theme: &Theme, label: &str, active: bool) -> gpui::Div {
    let (bg, border, text) = if active {
        (theme.accent, theme.accent, gpui::white())
    } else {
        (theme.surface, theme.border, theme.text_muted)
    };
    gpui::div()
        .px(px(9.0)).py(px(4.0))
        .rounded(px(7.0))
        .bg(bg)
        .border_1().border_color(border)
        .text_size(px(11.0))
        .text_color(text)
        .cursor_pointer()
        .child(label.to_string())
}

fn section_title(theme: &Theme, title: &str) -> gpui::Div {
    gpui::div().text_size(px(11.0)).text_color(theme.text_muted).mt(px(2.0)).mb(px(2.0)).child(title.to_string())
}

fn labeled_row(label: &str, theme: &Theme, field: Entity<TextField>) -> AnyElement {
    stack::row()
        .items_center()
        .gap(px(8.0))
        .child(gpui::div().w(px(92.0)).text_size(px(11.0)).text_color(theme.text_muted).child(label.to_string()))
        .child(gpui::div().flex_1().min_w(px(0.0)).child(field))
        .into_any_element()
}

fn card_block(theme: &Theme, title: &str) -> gpui::Div {
    gpui::div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .p(px(12.0))
        .rounded(px(10.0))
        .bg(theme.surface)
        .border_1()
        .border_color(theme.border)
        .child(gpui::div().text_size(px(12.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text).child(title.to_string()))
}

pub fn render(app: &NotesApp, theme: &Theme, _window: &mut Window, cx: &mut Context<NotesApp>) -> AnyElement {
    let st = app.pdf_export_state();

    let mut left = stack::column().flex_1().min_w(px(0.0)).gap(px(10.0));

    let mut theme_block = card_block(theme, "Style");
    theme_block = theme_block.child(section_title(theme, "Theme"));
    let mut theme_row = gpui::div().flex().flex_wrap().gap(px(6.0));
    for name in THEMES {
        let name_static = *name;
        let active = st.theme == name_static;
        theme_row = theme_row.child(chip(theme, name, active).id(SharedString::from(format!("pdf-theme-{name}"))).on_click(cx.listener(move |this, _, _, cx| {
            this.pdf_export_state_mut().theme = name_static; cx.notify();
        })));
    }
    theme_block = theme_block.child(theme_row);
    theme_block = theme_block.child(section_title(theme, "Page"));
    let mut page_row = gpui::div().flex().flex_wrap().gap(px(6.0));
    for size in PageSize::ALL {
        let active = st.page_size == size;
        page_row = page_row.child(chip(theme, size.label(), active).id(SharedString::from(format!("pdf-size-{}", size.label()))).on_click(cx.listener(move |this, _, _, cx| {
            this.pdf_export_state_mut().page_size = size; cx.notify();
        })));
    }
    for ori in Orientation::ALL {
        let active = st.orientation == ori;
        page_row = page_row.child(chip(theme, ori.label(), active).id(SharedString::from(format!("pdf-ori-{}", ori.label()))).on_click(cx.listener(move |this, _, _, cx| {
            this.pdf_export_state_mut().orientation = ori; cx.notify();
        })));
    }
    theme_block = theme_block.child(page_row);
    theme_block = theme_block.child(section_title(theme, "Paragraph"));
    let mut align_row = gpui::div().flex().flex_wrap().gap(px(6.0));
    for a in Align::ALL {
        let active = st.align == a;
        align_row = align_row.child(chip(theme, a.label(), active).id(SharedString::from(format!("pdf-align-{}", a.label()))).on_click(cx.listener(move |this, _, _, cx| {
            this.pdf_export_state_mut().align = a; cx.notify();
        })));
    }
    theme_block = theme_block.child(align_row);
    left = left.child(theme_block);

    let mut font_block = card_block(theme, "Fonts");
    font_block = font_block.child(
        stack::row().gap(px(8.0)).items_center()
            .child(gpui::div().w(px(72.0)).text_size(px(11.0)).text_color(theme.text_muted).child("Body"))
            .child(
                gpui::div().id("pdf-body-font")
                    .flex_1().min_w(px(0.0))
                    .px(px(10.0)).py(px(6.0)).rounded(px(8.0))
                    .bg(theme.input_bg).border_1().border_color(theme.border)
                    .text_size(px(12.0)).text_color(theme.text).cursor_pointer()
                    .child(st.body_font.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let st = this.pdf_export_state_mut();
                        st.picking_body_font = !st.picking_body_font;
                        st.picking_code_font = false;
                        st.font_filter.clear();
                        st.font_filter_input.update(cx, |f, cx| f.set_content(String::new(), cx));
                        cx.notify();
                    }))
            )
    );
    font_block = font_block.child(
        stack::row().gap(px(8.0)).items_center()
            .child(gpui::div().w(px(72.0)).text_size(px(11.0)).text_color(theme.text_muted).child("Code"))
            .child(
                gpui::div().id("pdf-code-font")
                    .flex_1().min_w(px(0.0))
                    .px(px(10.0)).py(px(6.0)).rounded(px(8.0))
                    .bg(theme.input_bg).border_1().border_color(theme.border)
                    .text_size(px(12.0)).text_color(theme.text).cursor_pointer()
                    .child(st.code_font.clone())
                    .on_click(cx.listener(|this, _, _, cx| {
                        let st = this.pdf_export_state_mut();
                        st.picking_code_font = !st.picking_code_font;
                        st.picking_body_font = false;
                        st.font_filter.clear();
                        st.font_filter_input.update(cx, |f, cx| f.set_content(String::new(), cx));
                        cx.notify();
                    }))
            )
    );
    if st.picking_body_font || st.picking_code_font {
        let filter_value = field_value(&st.font_filter_input, cx);
        let fonts_filtered: Vec<String> = st.system_fonts.iter()
            .filter(|n| filter_value.is_empty() || n.to_lowercase().contains(&filter_value.to_lowercase()))
            .take(60)
            .cloned()
            .collect();
        let picking_body = st.picking_body_font;
        let mut list = stack::column().gap(px(2.0));
        for name in fonts_filtered {
            let name_for_click = name.clone();
            let name_for_preview = name.clone();
            let label = name.clone();
            list = list.child(
                gpui::div().id(SharedString::from(format!("pdf-font-{}-{}", if picking_body { "body" } else { "code" }, label)))
                    .px(px(8.0)).py(px(6.0)).rounded(px(6.0))
                    .hover(|s| s.bg(theme.element_hover))
                    .text_size(px(12.0)).text_color(theme.text)
                    .cursor_pointer()
                    .font_family(name_for_preview)
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let st = this.pdf_export_state_mut();
                        if picking_body { st.body_font = name_for_click.clone(); st.picking_body_font = false; }
                        else { st.code_font = name_for_click.clone(); st.picking_code_font = false; }
                        cx.notify();
                    }))
            );
        }
        font_block = font_block.child(
            stack::column().gap(px(6.0))
                .p(px(8.0)).rounded(px(8.0))
                .border_1().border_color(theme.border).bg(theme.surface_raised)
                .child(gpui::div().text_size(px(11.0)).text_color(theme.text_muted).child(if st.picking_body_font { "Select body font" } else { "Select code font" }))
                .child(st.font_filter_input.clone())
                .child(gpui::div().id("pdf-font-list").max_h(px(220.0)).overflow_y_scroll().child(list))
        );
    }
    left = left.child(font_block);

    let mut right = stack::column().flex_1().min_w(px(0.0)).gap(px(10.0));
    let mut meta = card_block(theme, "Metadata");
    meta = meta.child(labeled_row("Title", theme, st.title.clone()));
    meta = meta.child(labeled_row("Author", theme, st.author.clone()));
    meta = meta.child(labeled_row("Subject", theme, st.subject.clone()));
    right = right.child(meta);

    let mut layout = card_block(theme, "Layout");
    layout = layout.child(labeled_row("Font size", theme, st.font_size.clone()));
    layout = layout.child(labeled_row("Line height", theme, st.line_height.clone()));
    layout = layout.child(section_title(theme, "Margins (mm)"));
    layout = layout.child(labeled_row("Top", theme, st.margin_top.clone()));
    layout = layout.child(labeled_row("Right", theme, st.margin_right.clone()));
    layout = layout.child(labeled_row("Bottom", theme, st.margin_bottom.clone()));
    layout = layout.child(labeled_row("Left", theme, st.margin_left.clone()));
    let toc = st.toc;
    layout = layout.child(
        gpui::div().id("pdf-toc-toggle")
            .mt(px(4.0))
            .px(px(10.0)).py(px(7.0)).rounded(px(8.0))
            .bg(if toc { theme.element_hover } else { theme.surface })
            .border_1().border_color(if toc { theme.accent } else { theme.border })
            .text_size(px(12.0)).text_color(theme.text).cursor_pointer()
            .child(if toc { "Table of contents: On" } else { "Table of contents: Off" })
            .on_click(cx.listener(|this, _, _, cx| { let st = this.pdf_export_state_mut(); st.toc = !st.toc; cx.notify(); }))
    );
    right = right.child(layout);

    let mut footer = stack::row().gap(px(10.0)).items_center();
    if let Some(err) = &st.error {
        footer = footer.child(gpui::div().flex_1().min_w(px(0.0)).text_size(px(11.0)).text_color(theme.danger).child(err.clone()));
    } else if let Some(status) = &st.status {
        footer = footer.child(gpui::div().flex_1().min_w(px(0.0)).text_size(px(11.0)).text_color(theme.success).child(status.clone()));
    } else {
        footer = footer.child(gpui::div().flex_1().min_w(px(0.0)).text_size(px(11.0)).text_color(theme.text_muted).child("Choose options, then export the active note to PDF."));
    }
    footer = footer.child(
        gpui::div().id("pdf-export-cancel")
            .px(px(14.0)).py(px(8.0)).rounded(px(8.0))
            .bg(theme.surface).border_1().border_color(theme.border)
            .text_color(theme.text).cursor_pointer()
            .child("Cancel")
            .on_click(cx.listener(|this, _, _, cx| this.close_pdf_export(cx)))
    );
    footer = footer.child(
        gpui::div().id("pdf-export-run")
            .px(px(14.0)).py(px(8.0)).rounded(px(8.0))
            .bg(theme.accent).text_color(gpui::white()).cursor_pointer()
            .child(if st.exporting { "Exporting..." } else { "Export PDF" })
            .on_click(cx.listener(|this, _, window, cx| {
                if this.pdf_export_state().exporting { return; }
                this.pdf_export_state_mut().exporting = true;
                this.pdf_export_state_mut().error = None;
                this.pdf_export_state_mut().status = None;
                cx.notify();
                open_export_dialog(this, window, cx);
            }))
    );
    right = right.child(footer);

    let body = stack::row().gap(px(12.0)).items_start().child(left).child(right);

    let mut modal = stack::column().w_full().p(px(18.0)).gap(px(12.0));
    modal = modal.child(
        stack::row().items_center()
            .child(gpui::div().flex().flex_col().gap(px(2.0))
                .child(gpui::div().text_size(px(20.0)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(theme.text).child("Export to PDF"))
                .child(gpui::div().text_size(px(12.0)).text_color(theme.text_muted).child("Style and export the active note using markdown2pdf.")))
            .child(gpui::div().flex_1())
            .child(
                gpui::div().id("pdf-export-close")
                    .px(px(10.0)).py(px(5.0)).rounded(px(8.0))
                    .hover(|s| s.bg(theme.element_hover))
                    .cursor_pointer().text_color(theme.text_muted)
                    .child("Close")
                    .on_click(cx.listener(|this, _, _, cx| this.close_pdf_export(cx)))
            )
    );
    modal = modal.child(body);

    let card = gpui::div()
        .w(px(980.0)).max_w(px(980.0)).h(px(760.0)).max_h(px(760.0))
        .rounded(px(14.0)).border_1().border_color(theme.border)
        .overflow_hidden().bg(theme.surface_overlay)
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(scroll::pane("pdf-export-modal-scroll", scroll::Axes::Vertical).size_full().child(modal));

    gpui::div()
        .id("pdf-export-backdrop")
        .absolute().inset_0().flex().items_center().justify_center().p(px(24.0))
        .bg(theme.scrim())
        .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| this.close_pdf_export(cx)))
        .on_scroll(cx.listener(|_, _, _, cx| { cx.stop_propagation(); }))
        .child(card)
        .into_any_element()
}








