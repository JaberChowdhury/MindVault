//! Headless leak-check harness: open/close notes and tabs in a loop and
//! watch RSS (plus the app's own retained-source accounting).
//!
//! ```ignore
//! cargo run -p markdown-editor --example leak_check
//! cargo run -p markdown-editor --example leak_check -- --notes 60 --rounds 6 --kb 64
//! # Soak (Wave 6.5 L5): rotating open/edit/search/graph/tab cycles
//! # until either budget is hit, sampling RSS/fd/retained/undo/snapshots:
//! cargo run -p markdown-editor --example leak_check -- --soak-minutes 10 --cycles 200
//! ```
//!
//! It seeds a throwaway vault (notes with frontmatter, tags and links)
//! and a throwaway `$HOME` (so the real global state / last vault are
//! never touched), re-execs itself as the child that mounts the real
//! `NotesApp` headlessly, then per round: opens every note as a tab,
//! draws a frame, closes every tab, draws again, and prints RSS +
//! retained bytes. A leak shows up as round-over-round growth after
//! the close phase; allocator retention shows up as a one-off step.
//!
//! Soak mode instead runs `NotesApp::leak_check_cycle` (open a rotating
//! window, toggle-edit the active note, search, close oldest tabs,
//! graph every tenth cycle) with a draw per cycle, sampling RSS, open
//! fd count (`/proc/self/fd`), retained source, undo depth and the
//! snapshot-store size. It ends with a least-squares RSS slope
//! (warm-up quarter excluded) and a plateau verdict, plus an idle-CPU
//! sample (process CPU over a parked 5 s). Exit code is non-zero when
//! RSS does not plateau or fds grow by more than 8, so CI can gate.
//! Nothing here is shipped with the binary.

#![allow(clippy::expect_used, clippy::print_stdout, clippy::print_stderr)]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Entity, HeadlessAppContext, px, size};
use markdown_editor::app::NotesApp;
use markdown_editor::perf::{dir_size_bytes, fd_count, format_bytes, rss_bytes, slope_verdict};
use theme::appearance::AppearanceMode;

struct Args {
    notes: usize,
    rounds: usize,
    kb: usize,
    soak_minutes: Option<f64>,
    cycles: Option<usize>,
}

fn parse_args() -> Args {
    let mut args = Args {
        notes: 40,
        rounds: 5,
        kb: 64,
        soak_minutes: None,
        cycles: None,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let value = it.next().unwrap_or_default();
        match flag.as_str() {
            "--notes" => args.notes = value.parse().unwrap_or(args.notes),
            "--rounds" => args.rounds = value.parse().unwrap_or(args.rounds),
            "--kb" => args.kb = value.parse().unwrap_or(args.kb),
            "--soak-minutes" => args.soak_minutes = value.parse().ok(),
            "--cycles" => args.cycles = value.parse().ok(),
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
         retained-source {} history {} attachment-targets {} undo {} disk-hashes {} icons {}",
        counts.notes,
        counts.open,
        counts.tabs,
        format_bytes(counts.retained_source_bytes as u64),
        counts.history,
        counts.attachment_targets,
        counts.undo_depth,
        counts.disk_hashes,
        counts.icon_cache,
    );
}

/// Process CPU time (user+system) in seconds from `/proc/self/stat`
/// fields 14/15, assuming the usual 100 ticks/s (`USER_HZ` on Linux
/// x86_64/aarch64). `None` when unreadable/unparseable.
fn cpu_seconds() -> Option<f64> {
    let stat = std::fs::read_to_string("/proc/self/stat").ok()?;
    // comm (field 2) may contain spaces/parens; fields after the last
    // ')' start at field 3.
    let rest = stat.rsplit_once(')')?.1;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let utime: f64 = fields.get(11)?.parse().ok()?; // field 14
    let stime: f64 = fields.get(12)?.parse().ok()?; // field 15
    Some((utime + stime) / 100.0)
}

struct Sample {
    elapsed: Duration,
    rss: u64,
    fds: usize,
    retained: usize,
    undo: usize,
    snapshots: u64,
}

fn soak(
    args: &Args,
    app: &Entity<NotesApp>,
    cx: &mut HeadlessAppContext,
    draw: &dyn Fn(&mut HeadlessAppContext),
) -> i32 {
    let vault = std::env::var_os("MINDVAULT_LEAK_VAULT").map(PathBuf::from);
    let snapshot_dir = vault
        .as_ref()
        .map(|vault| vault.join(".mindvault/snapshots"));
    let deadline = args
        .soak_minutes
        .map(|minutes| Instant::now() + Duration::from_secs_f64((minutes * 60.0).max(0.0)));
    let max_cycles = args.cycles.unwrap_or(usize::MAX);
    println!(
        "soak: {} notes x ~{} KiB, budget {} min / {} cycles (whichever first)",
        args.notes,
        args.kb,
        args.soak_minutes
            .map_or_else(|| "-".to_string(), |m| m.to_string()),
        args.cycles
            .map_or_else(|| "-".to_string(), |c| c.to_string()),
    );

    let start = Instant::now();
    let mut samples: Vec<Sample> = Vec::new();
    let mut cycle = 0usize;
    loop {
        if cycle >= max_cycles {
            break;
        }
        if cycle > 0 && deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            break;
        }
        cx.update(|cx| app.update(cx, |this, cx| this.leak_check_cycle(cycle, cx)));
        draw(cx);
        cycle += 1;
        let counts = cx.update(|cx| app.read(cx).leak_check_counts(cx));
        let sample = Sample {
            elapsed: start.elapsed(),
            rss: rss_bytes().unwrap_or(0),
            fds: fd_count().unwrap_or(0),
            retained: counts.retained_source_bytes,
            undo: counts.undo_depth,
            snapshots: snapshot_dir.as_deref().map_or(0, dir_size_bytes),
        };
        if cycle == 1 || cycle.is_multiple_of(10) {
            println!(
                "cycle {cycle:>5} t {:>6.1}s rss {:>10} fds {:>3} open {} tabs {} \
                 retained {} undo {} history {} targets {} disk-hashes {} snapshots {}",
                sample.elapsed.as_secs_f64(),
                format_bytes(sample.rss),
                sample.fds,
                counts.open,
                counts.tabs,
                format_bytes(sample.retained as u64),
                sample.undo,
                counts.history,
                counts.attachment_targets,
                counts.disk_hashes,
                format_bytes(sample.snapshots),
            );
        }
        samples.push(sample);
    }

    // Idle CPU: parked, no draws. Watcher/index/background threads
    // still run — that is what is being measured.
    let idle_secs = 5.0;
    let cpu_before = cpu_seconds();
    std::thread::sleep(Duration::from_secs_f64(idle_secs));
    cx.run_until_parked();
    let idle_cpu_pct = match (cpu_before, cpu_seconds()) {
        (Some(before), Some(after)) => Some((after - before) / idle_secs * 100.0),
        _ => None,
    };

    let rss_series: Vec<u64> = samples.iter().map(|s| s.rss).collect();
    let first = samples.first();
    let last = samples.last();
    let peak = rss_series.iter().copied().max().unwrap_or(0);
    // Plateau budget: 256 KiB/min of RSS growth, converted to a
    // per-sample budget at the observed cycle rate.
    let elapsed_min = last.map_or(0.0, |s| s.elapsed.as_secs_f64() / 60.0);
    let per_sample_budget = if samples.len() > 1 && elapsed_min > 0.0 {
        256.0 * 1024.0 * elapsed_min / samples.len() as f64
    } else {
        64.0 * 1024.0
    };
    let verdict = slope_verdict(&rss_series, per_sample_budget);
    let slope_per_min = if elapsed_min > 0.0 {
        verdict.slope_bytes_per_sample * samples.len() as f64 / elapsed_min
    } else {
        0.0
    };
    let fd_delta = match (first, last) {
        (Some(first), Some(last)) => last.fds as i64 - first.fds as i64,
        _ => 0,
    };
    println!(
        "soak done: {cycle} cycles in {:.1}s ({:.2} cycles/s)",
        start.elapsed().as_secs_f64(),
        cycle as f64 / start.elapsed().as_secs_f64().max(0.001),
    );
    println!(
        "rss start {} peak {} end {}  slope {:+.1} KiB/min over {} fitted samples  {}",
        format_bytes(first.map_or(0, |s| s.rss)),
        format_bytes(peak),
        format_bytes(last.map_or(0, |s| s.rss)),
        slope_per_min / 1024.0,
        verdict.fitted_samples,
        if verdict.plateau {
            "PLATEAU"
        } else {
            "GROWING (no plateau)"
        },
    );
    println!(
        "fds start {} end {} delta {:+}  retained end {}  undo end {}  snapshots start {} end {}",
        first.map_or(0, |s| s.fds),
        last.map_or(0, |s| s.fds),
        fd_delta,
        format_bytes(last.map_or(0, |s| s.retained) as u64),
        last.map_or(0, |s| s.undo),
        format_bytes(first.map_or(0, |s| s.snapshots)),
        format_bytes(last.map_or(0, |s| s.snapshots)),
    );
    match idle_cpu_pct {
        Some(pct) => println!("idle cpu {pct:.2}% of one core over {idle_secs:.0}s parked"),
        None => println!("idle cpu n/a (no /proc/self/stat)"),
    }
    if verdict.plateau && fd_delta <= 8 {
        0
    } else {
        1
    }
}

fn child(args: &Args) -> i32 {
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
    if args.soak_minutes.is_some() || args.cycles.is_some() {
        return soak(args, &app, &mut cx, &draw);
    }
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
    0
}

fn main() {
    let args = parse_args();
    if std::env::var_os("MINDVAULT_LEAK_CHILD").is_some() {
        std::process::exit(child(&args));
    }
    let root = std::env::temp_dir().join(format!("mindvault-leak-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp root");
    let (home, vault) = seed(&root, &args);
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
        .env("MINDVAULT_LEAK_VAULT", &vault)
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
