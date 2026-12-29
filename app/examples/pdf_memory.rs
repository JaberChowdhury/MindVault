//! Memory around a PDF export: before / after export (bytes held) /
//! after drop / after `release_export_memory`, for two consecutive
//! exports (the second must not re-grow to a new peak). Reports RSS
//! (Linux VmRSS, Windows WorkingSetSize) and, on Windows, committed
//! bytes (PagefileUsage) — working set can be trimmed without
//! releasing commit, so both numbers matter there.
//!
//! `cargo run -p markdown-editor --example pdf_memory -- in.md`
//! `PDF_MEMORY_ASSERT=1` turns it into a CI gate: exit 1 unless the
//! final RSS is within `PDF_MEMORY_SLACK_MIB` (default 96) of the
//! pre-export baseline. Machine-readable `key=value` lines are
//! printed alongside the human ones for workflow log parsing.
#![allow(clippy::expect_used, clippy::print_stdout, clippy::print_stderr)] // example binary

use markdown_editor::pdf_export::{
    PdfExportOptions, export_markdown_to_pdf, release_export_memory,
};
use markdown_editor::perf::{commit_bytes, rss_bytes};

fn mib(bytes: Option<u64>) -> Option<u64> {
    bytes.map(|b| b / 1_048_576)
}

fn report(label: &str) -> (Option<u64>, Option<u64>) {
    let (rss, commit) = (mib(rss_bytes()), mib(commit_bytes()));
    println!(
        "{label}: rss={} commit={}",
        rss.map_or("unavailable".into(), |v| format!("{v} MiB")),
        commit.map_or("n/a".into(), |v| format!("{v} MiB")),
    );
    (rss, commit)
}

fn main() {
    let input = std::env::args().nth(1).expect("usage: pdf_memory <in.md>");
    let markdown = std::fs::read_to_string(&input).expect("read input");
    let mut opts = PdfExportOptions::default();
    if let Ok(v) = std::env::var("FLORILEGIUM") {
        opts.florilegium = markdown_editor::pdf_florilegium::FlorilegiumSettings::decode(&v);
    }

    let (baseline, baseline_commit) = report("before");
    let mut peak = baseline;
    let mut after_release = baseline;
    let mut after_commit = baseline_commit;
    for round in 1..=2 {
        let bytes = export_markdown_to_pdf(&markdown, &opts).expect("export");
        println!("export {round}: pdf {} KiB", bytes.len() / 1024);
        let (held, _) = report(&format!("export {round} after (bytes held)"));
        peak = peak.max(held);
        drop(bytes);
        report(&format!("export {round} after drop"));
        release_export_memory("pdf_memory example");
        // Give the OS a beat to settle working-set accounting.
        std::thread::sleep(std::time::Duration::from_millis(500));
        let (rss, commit) = report(&format!("export {round} after release_export_memory"));
        after_release = rss;
        after_commit = commit;
    }

    println!(
        "pdf_memory baseline_mib={} peak_mib={} after_mib={} baseline_commit_mib={} after_commit_mib={}",
        baseline.map_or(-1, |v| v as i64),
        peak.map_or(-1, |v| v as i64),
        after_release.map_or(-1, |v| v as i64),
        baseline_commit.map_or(-1, |v| v as i64),
        after_commit.map_or(-1, |v| v as i64),
    );

    if std::env::var_os("PDF_MEMORY_ASSERT").is_some() {
        let slack: u64 = std::env::var("PDF_MEMORY_SLACK_MIB")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(96);
        match (baseline, after_release) {
            (Some(base), Some(after)) if after <= base + slack => {
                println!(
                    "pdf_memory assert: PASS (after {after} <= baseline {base} + {slack} MiB)"
                );
            }
            (Some(base), Some(after)) => {
                eprintln!(
                    "pdf_memory assert: FAIL (after {after} MiB > baseline {base} + {slack} MiB; peak {:?})",
                    peak
                );
                std::process::exit(1);
            }
            _ => {
                eprintln!("pdf_memory assert: FAIL (RSS unavailable on this platform)");
                std::process::exit(1);
            }
        }
    }
}
