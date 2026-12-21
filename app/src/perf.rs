//! Performance overlay + leak-check support.
//!
//! The overlay is Bezel's `ui::stats` meter (FPS / CPU / GPU / MEM) in a
//! draggable `ui::floating` panel, shown only when the persisted
//! `show_stats` developer toggle is on (Settings → General, or the
//! "Toggle performance overlay" command). When it is off the meter is
//! not mounted at all, so it costs no frames: `Stats` only leases the
//! painter clock while it renders.
//!
//! This module also owns the RSS reader the leak-check harness
//! (`examples/leak_check.rs`) and the notes in `context/perf-notes.md`
//! are built on.

use gpui::{AnyElement, AppContext as _, Context, Entity, IntoElement as _, Window, point, px};
use motion::Painter;

use crate::app::NotesApp;

/// The overlay's live state: the meter entity plus its drag position.
/// Created once with the app; mounting is the toggle's business.
pub(crate) struct PerfOverlay {
    stats: Entity<ui::stats::Stats>,
    floating: ui::floating::Floating,
}

impl PerfOverlay {
    pub(crate) fn new(cx: &mut Context<NotesApp>) -> Self {
        Self {
            stats: cx.new(ui::stats::Stats::new),
            floating: ui::floating::Floating::new(Painter::of(cx)),
        }
    }

    /// The draggable meter, parked top-right until dragged. `home` is
    /// recomputed from the viewport every frame so a window resize
    /// never strands it off-screen (see `ui::floating::panel`).
    pub(crate) fn render(&self, window: &Window) -> AnyElement {
        let viewport = window.viewport_size();
        let home = point(
            (viewport.width - px(ui::stats::WIDTH + 16.0)).max(px(8.0)),
            px(48.0),
        );
        ui::floating::panel("perf-stats", &self.floating, home, self.stats.clone())
            .into_any_element()
    }
}

/// Resident set size of this process in bytes, from
/// `/proc/self/status` (`VmRSS`). `None` off Linux or when the field
/// is missing/unparseable — callers report that rather than guessing.
pub fn rss_bytes() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    parse_vmrss(&status)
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
    use super::{format_bytes, parse_vmrss};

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
}
