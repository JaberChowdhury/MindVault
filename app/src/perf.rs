//! Developer mode performance overlay + leak-check support.
//!
//! The overlay is Bezel's `ui::stats` meter (FPS + frame ms / CPU / GPU /
//! memory, 60 s sparklines, click to expand) parked bottom-right above
//! the status bar (clear of the update pill), shown only while the
//! persisted developer-mode toggle is on (Settings \u{2192} General \u{2192}
//! Developer, or the "Toggle developer mode" command). Off = not
//! mounted = zero cost; on = 2 Hz sampling, honest 0 fps at idle.
//!
//! This module also owns the RSS reader the leak-check harness
//! (`examples/leak_check.rs`) and `context/perf-notes.md` build on.

use gpui::{
    AnyElement, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _,
    Styled as _, Window, div, px,
};

use crate::app::NotesApp;

/// The overlay's live state. Created once with the app; mounting is
/// the toggle's business.
pub(crate) struct PerfOverlay {
    stats: Entity<ui::stats::Stats>,
}

impl PerfOverlay {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        Self {
            stats: cx.new(ui::stats::Stats::new),
        }
    }

    /// Screenshot seed (SHOT_STATS): demo history, optionally expanded.
    pub(crate) fn seed_demo(&self, expanded: bool, cx: &mut Context<NotesApp>) {
        self.stats.update(cx, |stats, _| stats.seed_demo(expanded));
    }

    /// Bottom-right, above the status bar / update pill. Width is the
    /// card's own (collapsed/expanded), so anchoring by the trailing
    /// edge keeps it in the corner in both states.
    pub(crate) fn render(&self, _window: &Window) -> AnyElement {
        div()
            .absolute()
            .bottom(px(theme::layout::space_40()))
            .right(px(theme::layout::space_12()))
            .child(self.stats.clone())
            .into_any_element()
    }
}

/// Resident set size of this process in bytes: `VmRSS` from
/// `/proc/self/status` on Linux, `WorkingSetSize` from
/// `K32GetProcessMemoryInfo` on Windows. `None` elsewhere or when
/// unreadable — callers report that rather than guessing.
#[cfg(target_os = "windows")]
pub fn rss_bytes() -> Option<u64> {
    windows_memory().map(|(working_set, _commit)| working_set)
}

#[cfg(not(target_os = "windows"))]
pub fn rss_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_vmrss(&status)
}

/// Committed private bytes (Windows `PagefileUsage`); `None` off
/// Windows. Working set can be trimmed to standby without releasing
/// commit, so PDF-export memory checks report both.
#[cfg(target_os = "windows")]
pub fn commit_bytes() -> Option<u64> {
    windows_memory().map(|(_working_set, commit)| commit)
}

#[cfg(not(target_os = "windows"))]
pub fn commit_bytes() -> Option<u64> {
    None
}

/// `(WorkingSetSize, PagefileUsage)` via kernel32's
/// `K32GetProcessMemoryInfo` (no extra dependency; psapi counters
/// re-exported from kernel32 since Windows 7).
#[cfg(target_os = "windows")]
#[allow(
    unsafe_code,
    reason = "GetProcessMemoryInfo FFI, no safe wrapper in std"
)]
fn windows_memory() -> Option<(u64, u64)> {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(
            process: isize,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
    let mut counters = ProcessMemoryCounters {
        cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
        page_fault_count: 0,
        peak_working_set_size: 0,
        working_set_size: 0,
        quota_peak_paged_pool_usage: 0,
        quota_paged_pool_usage: 0,
        quota_peak_non_paged_pool_usage: 0,
        quota_non_paged_pool_usage: 0,
        pagefile_usage: 0,
        peak_pagefile_usage: 0,
    };
    // SAFETY: counters is a live, correctly-sized out-param; the
    // pseudo-handle from GetCurrentProcess needs no closing.
    let ok = unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut counters,
            std::mem::size_of::<ProcessMemoryCounters>() as u32,
        )
    };
    (ok != 0).then_some((
        counters.working_set_size as u64,
        counters.pagefile_usage as u64,
    ))
}

/// Parse the `VmRSS:` line (`VmRSS:\t  12345 kB`) out of a
/// `/proc/self/status` body. Split out so it is unit-testable without
/// a live process.
pub(crate) fn parse_vmrss(status: &str) -> Option<u64> {
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmRSS:") {
            let kib: u64 = rest.trim().strip_suffix("kB")?.trim().parse().ok()?;
            return kib.checked_mul(1024);
        }
    }
    None
}

/// Human-readable byte count for harness/overlay-adjacent reporting.
pub fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::{dir_size_bytes, format_bytes, parse_vmrss, slope_verdict};

    #[test]
    fn vmrss_parses_kib() {
        assert_eq!(
            parse_vmrss("Name:\tx\nVmRSS:\t  2048 kB\n"),
            Some(2048 * 1024)
        );
        assert_eq!(parse_vmrss("Name:\tx\n"), None);
        assert_eq!(parse_vmrss("VmRSS: nope kB\n"), None);
    }

    #[test]
    fn bytes_format() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2.0 KiB");
        assert_eq!(format_bytes(3 * 1024 * 1024), "3.0 MiB");
    }

    #[test]
    fn slope_flat_is_plateau_growth_is_not() {
        let flat = vec![100u64 << 20; 40];
        let verdict = slope_verdict(&flat, 64.0 * 1024.0);
        assert!(verdict.plateau);
        assert!(verdict.slope_bytes_per_sample.abs() < 1.0);

        // +1 MiB per sample: a leak, not a plateau.
        let growing: Vec<u64> = (0..40).map(|i| (100 + i) << 20).collect();
        let verdict = slope_verdict(&growing, 64.0 * 1024.0);
        assert!(!verdict.plateau);
        assert!(verdict.slope_bytes_per_sample > 900_000.0);

        // Warm-up step then flat: plateau (allocator retention).
        let mut stepped = vec![100u64 << 20; 5];
        stepped.extend(vec![130u64 << 20; 35]);
        assert!(slope_verdict(&stepped, 64.0 * 1024.0).plateau);

        // Shrinking in allocator steps is a plateau, not growth.
        let mut shrinking = vec![200u64 << 20; 20];
        shrinking.extend(vec![100u64 << 20; 20]);
        assert!(slope_verdict(&shrinking, 64.0 * 1024.0).plateau);

        // Too few samples to judge: no false alarm.
        assert!(slope_verdict(&[1, 2], 1.0).plateau);
        assert!(slope_verdict(&[], 1.0).plateau);
    }

    #[test]
    fn dir_size_sums_recursively_and_tolerates_missing() {
        let dir = std::env::temp_dir().join(format!("mindvault-perf-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/b")).expect("dirs");
        std::fs::write(dir.join("a/one"), vec![0u8; 100]).expect("write");
        std::fs::write(dir.join("a/b/two"), vec![0u8; 23]).expect("write");
        assert_eq!(dir_size_bytes(&dir), 123);
        assert_eq!(dir_size_bytes(&dir.join("nope")), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Snapshot of the app state the leak-check harness watches. Counts,
/// not estimates: retained source is the exact bytes of note bodies +
/// frontmatter held for notes that are not open.
#[derive(Clone, Copy, Debug, Default)]
pub struct LeakCheckCounts {
    pub notes: usize,
    pub open: usize,
    pub tabs: usize,
    pub retained_source_bytes: usize,
    pub history: usize,
    pub attachment_targets: usize,
    /// Undo+redo steps summed over every open document.
    pub undo_depth: usize,
    /// Paths with a remembered on-disk hash (conflict detection).
    pub disk_hashes: usize,
    /// Distinct icon names resolved so far (iconize cache).
    pub icon_cache: usize,
}

/// Open file descriptors of this process (`/proc/self/fd` entries).
/// `None` off Linux. A soak that leaks watcher/terminal/file handles
/// shows up here even when RSS plateaus.
pub fn fd_count() -> Option<usize> {
    let entries = std::fs::read_dir("/proc/self/fd").ok()?;
    Some(entries.count())
}

/// Total bytes of regular files under `dir`, recursively. Missing or
/// unreadable entries count as zero — this is harness accounting for
/// the snapshot store, not a filesystem audit. Symlinks are not
/// followed (a snapshot dir should not contain any).
pub fn dir_size_bytes(dir: &std::path::Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(path) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(entry.path());
            } else if kind.is_file()
                && let Ok(meta) = entry.metadata()
            {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// Least-squares slope of `samples` (bytes) per sample index, plus a
/// plateau verdict. The first quarter of samples is warm-up (allocator
/// step, index build) and excluded from the fit when there are enough
/// samples to spare. Plateau = |slope| under `plateau_bytes_per_sample`
/// AND the last sample within that budget of the post-warm-up median,
/// so a slow sawtooth that ends high still fails.
#[derive(Clone, Copy, Debug)]
pub struct SlopeVerdict {
    pub slope_bytes_per_sample: f64,
    pub plateau: bool,
    pub fitted_samples: usize,
}

pub fn slope_verdict(samples: &[u64], plateau_bytes_per_sample: f64) -> SlopeVerdict {
    let skip = if samples.len() >= 8 {
        samples.len() / 4
    } else {
        0
    };
    let fitted = &samples[skip..];
    if fitted.len() < 2 {
        return SlopeVerdict {
            slope_bytes_per_sample: 0.0,
            plateau: true,
            fitted_samples: fitted.len(),
        };
    }
    let n = fitted.len() as f64;
    let mean_x = (n - 1.0) / 2.0;
    let mean_y = fitted.iter().map(|&v| v as f64).sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for (i, &v) in fitted.iter().enumerate() {
        let dx = i as f64 - mean_x;
        num += dx * (v as f64 - mean_y);
        den += dx * dx;
    }
    let slope = if den > 0.0 { num / den } else { 0.0 };
    let mut sorted: Vec<u64> = fitted.to_vec();
    sorted.sort_unstable();
    let median = sorted[sorted.len() / 2] as f64;
    let last = *fitted.last().unwrap_or(&0) as f64;
    // End-vs-median budget scales with the fitted span: a slope at
    // the plateau limit over the whole run is the most drift allowed.
    let drift_budget = plateau_bytes_per_sample * n;
    SlopeVerdict {
        slope_bytes_per_sample: slope,
        // Only growth fails: a shrinking RSS (allocator returning
        // arenas in steps, as the Wave 6.5 soak showed: 207 -> 103
        // MiB) is the opposite of a leak.
        plateau: slope <= plateau_bytes_per_sample && (last - median) <= drift_budget,
        fitted_samples: fitted.len(),
    }
}
