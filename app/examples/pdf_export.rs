//! Headless PDF export: `cargo run -p markdown-editor --example pdf_export -- in.md out.pdf`
#![allow(clippy::expect_used, clippy::print_stdout, clippy::print_stderr)] // example binary

use markdown_editor::pdf_export::{PdfExportOptions, export_markdown_to_pdf};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(input), Some(output)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: pdf_export <input.md> <output.pdf>");
        std::process::exit(2);
    };
    let markdown = std::fs::read_to_string(input).expect("read input");
    let mut opts = PdfExportOptions::default();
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
