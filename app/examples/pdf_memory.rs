//! RSS around a PDF export: before / peak-ish (right after, bytes
//! still held) / after drop / after `release_export_memory`.
//! `cargo run -p markdown-editor --example pdf_memory -- in.md`
#![allow(clippy::expect_used, clippy::print_stdout)] // example binary

use markdown_editor::pdf_export::{
    PdfExportOptions, export_markdown_to_pdf, release_export_memory,
};
use markdown_editor::perf::rss_bytes;

fn mib(label: &str) {
    match rss_bytes() {
        Some(b) => println!("{label}: {} MiB", b / 1_048_576),
        None => println!("{label}: RSS unavailable"),
    }
}

fn main() {
    let input = std::env::args().nth(1).expect("usage: pdf_memory <in.md>");
    let markdown = std::fs::read_to_string(&input).expect("read input");
    let mut opts = PdfExportOptions::default();
    if let Ok(v) = std::env::var("FLORILEGIUM") {
        opts.florilegium = markdown_editor::pdf_florilegium::FlorilegiumSettings::decode(&v);
    }
    mib("before");
    let bytes = export_markdown_to_pdf(&markdown, &opts).expect("export");
    println!("pdf: {} KiB", bytes.len() / 1024);
    mib("after export (bytes held)");
    drop(bytes);
    mib("after drop");
    release_export_memory("pdf_memory example");
    mib("after release_export_memory");
}
