//! Headless sample export: `cargo run -p markdown-editor --example
//! export_sample -- <note.md> <out.html>` writes the single-file HTML
//! export (embedded images, inline mermaid SVG) for inspection.

#![allow(clippy::expect_used, clippy::print_stdout)]

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let note = PathBuf::from(args.next().expect("note path"));
    let out = PathBuf::from(args.next().expect("output path"));
    let source = std::fs::read_to_string(&note).expect("read note");
    let title = note
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "note".to_string());
    let opts = markdown_editor::export::HtmlOptions {
        base_dir: note.parent().map(PathBuf::from),
        vault_root: note.parent().map(PathBuf::from),
        ..markdown_editor::export::HtmlOptions::default()
    };
    let html = markdown_editor::export::note_to_html_document(&title, &source, &opts, None);
    std::fs::write(&out, &html).expect("write html");
    println!("wrote {} ({} bytes)", out.display(), html.len());
}
