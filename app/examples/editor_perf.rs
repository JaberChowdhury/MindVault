//! Unit-level editor/render timings over seeded fixtures (Wave 6.5).
//!
//! ```ignore
//! cargo run -p markdown-editor --example editor_perf
//! ```
//!
//! The shot example measures whole-process wall/RSS (startup, index,
//! first paint); this measures the pieces a frame or an open pays for
//! in isolation: parse, serialize (commit/autosave), fence syntax
//! highlighting, and the per-frame hashing/line-counting the renderer
//! does over a fence. Fixtures are generated in memory, deterministic,
//! and match the shapes in `context/scenario-audit.md` (1MB/10k-line
//! note, 5MB/50k-line, 100x20 table, 5k-line fence, 500 wikilinks,
//! 100 embeds). Best of N runs; debug numbers are inflated, compare
//! deltas, not absolutes.

#![allow(clippy::print_stdout)] // example binary: the timings are the output

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Instant;

fn best(label: &str, runs: usize, mut f: impl FnMut() -> usize) {
    let mut best = f64::INFINITY;
    let mut out = 0usize;
    for _ in 0..runs {
        let start = Instant::now();
        out = f();
        best = best.min(start.elapsed().as_secs_f64() * 1000.0);
    }
    println!("{label:<44} {best:>9.2} ms  (result {out})");
}

fn big(paragraphs: usize) -> String {
    let line = "The quick brown fox jumps over the lazy dog while the vault \
                index watches every keystroke and link. ";
    let mut out = String::from("# Big note\n");
    for i in 0..paragraphs {
        if i % 500 == 0 && i > 0 {
            out.push_str(&format!("\n## Section {i}\n"));
        }
        out.push_str(&format!("\nParagraph {i}: {line}\n"));
    }
    out
}

fn table() -> String {
    let mut out = String::from("# Table 100x20\n\n|");
    for c in 0..20 {
        out.push_str(&format!(" Col {c} |"));
    }
    out.push_str("\n|");
    for _ in 0..20 {
        out.push_str(" --- |");
    }
    out.push('\n');
    for r in 0..100 {
        out.push('|');
        for c in 0..20 {
            out.push_str(&format!(" r{r}c{c} value |"));
        }
        out.push('\n');
    }
    out
}

fn fence(lines: usize) -> String {
    let mut out = String::from("# Fence\n\n```rust\n");
    for i in 0..lines {
        out.push_str(&format!(
            "fn item_{i}(value: usize) -> usize {{ value + {i} }} // comment {i}\n"
        ));
    }
    out.push_str("```\n\nAfter.\n");
    out
}

fn links() -> String {
    let mut out = String::from("# Links\n\n");
    for i in 0..500 {
        out.push_str(&format!(
            "Link {i}: [[target-{}]] and some prose around it here.\n",
            i % 20
        ));
    }
    out
}

fn embeds() -> String {
    let mut out = String::from("# Embeds\n\n");
    for i in 0..50 {
        out.push_str(&format!("![[embed-target-{}]]\n\n", i % 10));
    }
    for i in 0..50 {
        out.push_str(&format!("![[missing-{i}]]\n\n"));
    }
    out
}

fn main() {
    syntax::grammars::install();
    let fixtures: Vec<(&str, String)> = vec![
        ("big1 (10k paragraphs)", big(10_000)),
        ("big5 (50k paragraphs)", big(50_000)),
        ("table 100x20", table()),
        ("fence 5k lines", fence(5_000)),
        ("links 500", links()),
        ("embeds 100", embeds()),
    ];
    for (name, source) in &fixtures {
        println!("== {name}: {} bytes", source.len());
        best(&format!("{name} parse"), 5, || {
            markdown::parse(source).blocks.len()
        });
        let doc = markdown::parse(source);
        println!("   blocks: {}", doc.blocks.len());
        best(&format!("{name} serialize"), 5, || {
            markdown::serialize(&doc).len()
        });
        // What render_with does per frame over every block, in miniature:
        // hash each block (the layouts cache normally ptr-hits, so this
        // is the cold/edit frame) and count fence lines for the guess.
        best(&format!("{name} hash all blocks"), 5, || {
            let mut total = 0u64;
            for block in &doc.blocks {
                let mut hasher = DefaultHasher::new();
                block.hash(&mut hasher);
                total ^= hasher.finish();
            }
            total as usize
        });
    }

    // The fence alone: highlighting is cached across frames in the
    // renderer, but the cache key hashes the whole code every frame,
    // and the height guess counts its lines every frame.
    let code: String = (0..5_000)
        .map(|i| format!("fn item_{i}(value: usize) -> usize {{ value + {i} }} // c{i}\n"))
        .collect();
    println!("== fence code alone: {} bytes", code.len());
    best("fence highlight (tree-sitter, cold-ish)", 3, || {
        syntax::highlight(&code, "rust").map_or(0, |spans| spans.len())
    });
    best("fence hash whole code (per frame)", 20, || {
        let mut hasher = DefaultHasher::new();
        (Some("rust"), code.as_str(), 1u64).hash(&mut hasher);
        hasher.finish() as usize
    });
    best("fence lines().count() (per frame guess)", 20, || {
        code.lines().count()
    });
    best("fence matches newline count", 20, || {
        code.matches('\n').count()
    });
    let small: String = (0..200)
        .map(|i| format!("fn item_{i}(value: usize) -> usize {{ value + {i} }}\n"))
        .collect();
    best("fence 200 lines highlight", 5, || {
        syntax::highlight(&small, "rust").map_or(0, |spans| spans.len())
    });
}
