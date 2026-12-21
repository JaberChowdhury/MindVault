//! Headless leak-check harness: open/close notes and tabs in a loop and
//! watch RSS (plus the app's own retained-source accounting).
//!
//! ```ignore
//! cargo run -p markdown-editor --example leak_check
//! cargo run -p markdown-editor --example leak_check -- --notes 60 --rounds 6 --kb 64
//! ```
//!
//! It seeds a throwaway vault (notes with frontmatter, tags and links)
//! and a throwaway `$HOME` (so the real global state / last vault are
//! never touched), re-execs itself as the child that mounts the real
//! `NotesApp` headlessly, then per round: opens every note as a tab,
//! draws a frame, closes every tab, draws again, and prints RSS +
//! retained bytes. A leak shows up as round-over-round growth after
//! the close phase; allocator retention shows up as a one-off step.
//! Nothing here is shipped with the binary.

#![allow(clippy::expect_used, clippy::print_stdout, clippy::print_stderr)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AppContext as _, Entity, HeadlessAppContext, px, size};
use markdown_editor::app::NotesApp;
use markdown_editor::perf::{format_bytes, rss_bytes};
use theme::appearance::AppearanceMode;

struct Args {
    notes: usize,
    rounds: usize,
    kb: usize,
}

fn parse_args() -> Args {
    let mut args = Args {
        notes: 40,
        rounds: 5,
        kb: 64,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let value = it.next().unwrap_or_default();
        match flag.as_str() {
            "--notes" => args.notes = value.parse().unwrap_or(args.notes),
            "--rounds" => args.rounds = value.parse().unwrap_or(args.rounds),
            "--kb" => args.kb = value.parse().unwrap_or(args.kb),
            other => eprintln!("ignoring unknown argument {other}"),
        }
    }
    args
}

fn note_body(index: usize, kb: usize, notes: usize) -> String {
    let mut body = format!(
        "---\ntags: [perf, group{}]\n---\n# Note {index}\n\nLinks [[Note {}]] #perf/group{}\n\n",
        index % 5,
        (index + 1) % notes.max(1),
        index % 5
    );
    let line = "The quick brown fox jumps over the lazy dog while the vault index watches. ";
    while body.len() < kb * 1024 {
        body.push_str(line);
        body.push_str(&format!("({index})\n\n"));
    }
    body
}

fn seed(root: &std::path::Path, args: &Args) -> (PathBuf, PathBuf) {
    let home = root.join("home");
    let vault = root.join("vault");
    std::fs::create_dir_all(home.join(".config/mindvault")).expect("home dirs");
    std::fs::create_dir_all(vault.join("folder")).expect("vault dirs");
    for i in 0..args.notes {
        let dir = if i % 4 == 0 {
            vault.join("folder")
        } else {
            vault.clone()
        };
        std::fs::write(
            dir.join(format!("Note {i}.md")),
            note_body(i, args.kb, args.notes),
        )
        .expect("seed note");
    }
    // Point the child's global state at the seeded vault.
    let state = format!(
        "{{\"vault_path\": {:?}, \"recent_vaults\": [{:?}]}}",
        vault.to_string_lossy(),
        vault.to_string_lossy()
    );
    std::fs::write(home.join(".config/mindvault/state.json"), state).expect("seed state");
    (home, vault)
}

fn report(phase: &str, round: usize, app: &Entity<NotesApp>, cx: &mut HeadlessAppContext) {
    let counts = cx.update(|cx| app.read(cx).leak_check_counts(cx));
    let rss = rss_bytes().map_or_else(|| "n/a".to_string(), format_bytes);
    println!(
        "round {round} {phase:<12} rss {rss:>10}  notes {} open {} tabs {} \
         retained-source {} history {} attachment-targets {}",
        counts.notes,
        counts.open,
        counts.tabs,
        format_bytes(counts.retained_source_bytes as u64),
        counts.history,
        counts.attachment_targets,
    );
}

fn child(args: &Args) {
    let mut cx = HeadlessAppContext::with_platform(
        gpui_platform::current_text_system(),
        Arc::new(()),
        || gpui_platform::current_headless_renderer(),
    );
    cx.update(|cx| {
        if let Err(err) = ui::init(AppearanceMode::Dark, cx) {
            eprintln!("FONT REGISTRATION FAILED: {err:?}");
        }
        editor::init(cx);
        NotesApp::init(cx);
    });

    let slot: Rc<RefCell<Option<Entity<NotesApp>>>> = Rc::new(RefCell::new(None));
    let slot_in = slot.clone();
    let window = cx
        .open_window(size(px(1480.0), px(980.0)), move |_, cx| {
            let view = cx.new(NotesApp::new);
            *slot_in.borrow_mut() = Some(view.clone());
            view
        })
        .expect("opening the headless window");
    let app = slot.borrow().clone().expect("app entity");
    let handle = window.into();
    let draw = |cx: &mut HeadlessAppContext| {
        cx.run_until_parked();
        cx.update_window(handle, |_, window, cx| {
            let _ = window.draw(cx);
        })
        .expect("drawing a frame");
        cx.run_until_parked();
    };

    draw(&mut cx);
    report("baseline", 0, &app, &mut cx);
    for round in 1..=args.rounds {
        cx.update(|cx| app.update(cx, |this, cx| this.leak_check_open_all(cx)));
        draw(&mut cx);
        report("open-all", round, &app, &mut cx);
        cx.update(|cx| app.update(cx, |this, cx| this.leak_check_close_all(cx)));
        draw(&mut cx);
        report("close-all", round, &app, &mut cx);
    }
    // One more open/close of a single note, the everyday path.
    cx.update(|cx| app.update(cx, |this, cx| this.leak_check_open_all(cx)));
    draw(&mut cx);
    report("reopen-all", args.rounds + 1, &app, &mut cx);
}

fn main() {
    let args = parse_args();
    if std::env::var_os("MINDVAULT_LEAK_CHILD").is_some() {
        child(&args);
        return;
    }
    let root = std::env::temp_dir().join(format!("mindvault-leak-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp root");
    let (home, _vault) = seed(&root, &args);
    println!(
        "leak_check: {} notes x ~{} KiB, {} rounds, vault {}",
        args.notes,
        args.kb,
        args.rounds,
        root.display()
    );
    let exe = std::env::current_exe().expect("current exe");
    let status = std::process::Command::new(exe)
        .args(std::env::args().skip(1))
        .env("HOME", &home)
        // The child is a built binary, but keep toolchain homes real:
        // a fake HOME must never make rustup/cargo reinstall into /tmp.
        .env(
            "RUSTUP_HOME",
            std::env::var_os("RUSTUP_HOME").unwrap_or_else(|| {
                std::env::home_dir()
                    .map(|h| h.join(".rustup").into_os_string())
                    .unwrap_or_default()
            }),
        )
        .env(
            "CARGO_HOME",
            std::env::var_os("CARGO_HOME").unwrap_or_else(|| {
                std::env::home_dir()
                    .map(|h| h.join(".cargo").into_os_string())
                    .unwrap_or_default()
            }),
        )
        .env("MINDVAULT_LEAK_CHILD", "1")
        .status()
        .expect("spawn child");
    let _ = std::fs::remove_dir_all(&root);
    std::process::exit(status.code().unwrap_or(1));
}
