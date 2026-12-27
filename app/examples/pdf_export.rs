//! Headless PDF export: `cargo run -p markdown-editor --example pdf_export -- in.md out.pdf`
#![allow(clippy::expect_used, clippy::print_stdout, clippy::print_stderr)] // example binary

use markdown_editor::pdf_export::{
    Align, Orientation, PageSize, PdfExportOptions, export_markdown_to_pdf,
};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(input), Some(output)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: pdf_export <input.md> <output.pdf>");
        std::process::exit(2);
    };
    let markdown = std::fs::read_to_string(input).expect("read input");
    let mut opts = PdfExportOptions::default();
    // Env overrides for parameter audits / font comparisons.
    let env = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    if let Some(v) = env("PDF_THEME") {
        opts.theme = Box::leak(v.into_boxed_str());
    }
    if let Some(v) = env("PDF_PAGE") {
        opts.page_size = match v.as_str() {
            "Letter" => PageSize::Letter,
            "A3" => PageSize::A3,
            "Legal" => PageSize::Legal,
            _ => PageSize::A4,
        };
    }
    if env("PDF_ORIENTATION").as_deref() == Some("landscape") {
        opts.orientation = Orientation::Landscape;
    }
    if let Some(v) = env("PDF_ALIGN") {
        opts.align = match v.as_str() {
            "center" => Align::Center,
            "right" => Align::Right,
            "justify" => Align::Justify,
            _ => Align::Left,
        };
    }
    opts.toc = env("PDF_TOC").as_deref() == Some("1");
    if let Some(v) = env("PDF_BODY_FONT") {
        opts.body_font = v;
    }
    if let Some(v) = env("PDF_CODE_FONT") {
        opts.code_font = v;
    }
    if let Some(v) = env("PDF_TITLE") {
        opts.title = v;
    }
    if let Some(v) = env("PDF_AUTHOR") {
        opts.author = v;
    }
    if let Some(v) = env("PDF_SUBJECT") {
        opts.subject = v;
    }
    if let Some(v) = env("PDF_FONT_SIZE").and_then(|v| v.parse().ok()) {
        opts.font_size = v;
    }
    if let Some(v) = env("PDF_LINE_HEIGHT").and_then(|v| v.parse().ok()) {
        opts.line_height = v;
    }
    if let Some(v) = env("PDF_MARGINS") {
        let m: Vec<f32> = v.split(',').filter_map(|s| s.parse().ok()).collect();
        if m.len() == 4 {
            opts.margins_mm = (m[0], m[1], m[2], m[3]);
        }
    }
    // FLORILEGIUM=<pipe-encoded settings> (pdf_florilegium::encode).
    if let Some(v) = env("FLORILEGIUM") {
        opts.florilegium = markdown_editor::pdf_florilegium::FlorilegiumSettings::decode(&v);
    }
    // WATERMARK / PAGE_NUMBERS / BACKGROUND = pipe-encoded settings
    // (pdf_watermark::encode), for headless proofs.
    if let Some(v) = env("WATERMARK") {
        opts.watermark = markdown_editor::pdf_watermark::WatermarkSettings::decode(&v);
    }
    if let Some(v) = env("PAGE_NUMBERS") {
        opts.page_numbers = markdown_editor::pdf_watermark::PageNumberSettings::decode(&v);
    }
    if let Some(v) = env("BACKGROUND") {
        opts.background = markdown_editor::pdf_watermark::BackgroundSettings::decode(&v);
    }
    // PDF_PASSWORD / PDF_OWNER_PASSWORD: AES-256 lock for proofs.
    if env("PDF_PASSWORD").is_some() || env("PDF_OWNER_PASSWORD").is_some() {
        opts.security = Some(markdown_editor::pdf_security::PdfSecurity {
            enabled: true,
            user_password: env("PDF_PASSWORD").unwrap_or_default(),
            owner_password: env("PDF_OWNER_PASSWORD").unwrap_or_default(),
            allow_print: env("PDF_ALLOW_PRINT").as_deref() != Some("0"),
            allow_copy: env("PDF_ALLOW_COPY").as_deref() != Some("0"),
            allow_edit: env("PDF_ALLOW_EDIT").as_deref() != Some("0"),
        });
    }
    opts.base_dir = std::path::Path::new(input)
        .parent()
        .map(|p| p.to_path_buf());
    match export_markdown_to_pdf(&markdown, &opts) {
        Ok(bytes) => {
            std::fs::write(output, &bytes).expect("write output");
            println!("wrote {} ({} bytes)", output, bytes.len());
        }
        Err(e) => {
            eprintln!("export failed: {e}");
            std::process::exit(1);
        }
    }
}
