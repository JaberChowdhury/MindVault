//! [`Stats`] — the developer meter: frames this window is drawing, frame
//! time, and what the process, the GPU and memory cost, while you watch.
//!
//! A window at rest reads `0` fps (honest idle, no busy loop): the count
//! comes from this view's own renders minus the ones its own 2 Hz tick
//! provoked ([`Painter::woken`] says which). Unmounted it costs nothing.
//! Click toggles the expanded card (renderer, 1% low, uptime, copy
//! diagnostics); every row carries a 60 s sparkline (120 samples at 2 Hz).
//!
//! GPU: Metal via `window.gpu_time()` where GPUI measures it; on Linux the
//! DRM fdinfo engine counters (`/proc/self/fdinfo`, `drm-engine-*` ns) are
//! differenced when a DRM fd is open. Elsewhere GPU reads `—`, never a
//! fabricated number, and the expanded card names the renderer/driver it
//! could identify.
//!
//! Placement is the caller's (MindVault parks it bottom-right, above the
//! status bar):
//!
//! ```ignore
//! let meter = cx.new(Stats::new);
//! div().relative().size_full().child(page)
//!     .child(div().absolute().bottom(px(theme::layout::space_40())).right(px(theme::layout::space_12())).child(meter))
//! ```

use std::collections::VecDeque;
use std::time::Duration;

use gpui::{
    ClipboardItem, Context, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use motion::Painter;
use theme::{Glass, SurfaceStyle, TextStyle, Theme, Typeset};
use web_time::Instant;

use crate::{popover, surface};

/// Refresh / sampling period: 2 Hz.
const TICK: Duration = Duration::from_millis(500);
/// How long the claim on the clock outlives the render that took it.
const LEASE: Duration = Duration::from_secs(1);
/// 60 s of history at 2 Hz.
const HISTORY: usize = 120;

/// Collapsed card width. Public for hosts placing by trailing edge.
pub const WIDTH: f32 = 236.0;
/// Expanded card width.
pub const WIDTH_EXPANDED: f32 = 264.0;
/// Width of the value column, so a digit arriving or leaving never
/// reflows the row it is in.
const VALUE_WIDTH: f32 = 96.0;
const SPARK_W: f32 = 46.0;
const SPARK_H: f32 = 14.0;

/// Rolling frame-interval percentiles: the last [`FrameTimes::CAP`]
/// intervals between presented frames, idle gaps excluded. FPS alone
/// hides jank — a 120Hz panel drawing at p50 8.3ms / p95 25ms feels
/// broken while averaging a healthy-looking number. Pure, so the
/// percentile math is unit-tested without a window.
#[derive(Default)]
pub struct FrameTimes {
    /// Milliseconds, oldest first; a plain Vec trimmed from the front
    /// (CAP is small, and this runs once per presented frame).
    samples: Vec<f32>,
}

impl FrameTimes {
    /// Two seconds at 120Hz.
    pub const CAP: usize = 240;
    /// Intervals past this are idle time between interactions, not
    /// frame cost — recording them would swamp the percentiles.
    pub const IDLE_GAP_MS: f32 = 100.0;

    pub fn push(&mut self, interval_ms: f32) {
        if !interval_ms.is_finite() || interval_ms <= 0.0 || interval_ms > Self::IDLE_GAP_MS {
            return;
        }
        if self.samples.len() >= Self::CAP {
            self.samples.remove(0);
        }
        self.samples.push(interval_ms);
    }

    /// Nearest-rank percentile (`q` in 0..=1), `None` before the
    /// first frame pair.
    pub fn percentile(&self, q: f32) -> Option<f32> {
        if self.samples.is_empty() {
            return None;
        }
        let mut sorted = self.samples.clone();
        sorted.sort_by(f32::total_cmp);
        let rank = (q.clamp(0.0, 1.0) * sorted.len() as f32).ceil() as usize;
        Some(sorted[rank.saturating_sub(1).min(sorted.len() - 1)])
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }
}

/// The developer meter. One per window — two mounted meters each count
/// the other's frames, and neither reads zero again.
pub struct Stats {
    painter: Painter,
    frames: u32,
    /// Last non-meter render, for the frame interval.
    last_frame: Option<Instant>,
    frame_times: FrameTimes,
    since: Instant,
    cpu_since: Option<Duration>,
    gpu_since: Option<Duration>,
    reading: Reading,
    history: VecDeque<Reading>,
    /// Inter-frame gaps (ms) in the current bucket, for frame time.
    gaps: Vec<f32>,
    expanded: bool,
    copied: bool,
    started: Instant,
    renderer: Option<String>,
}

#[derive(Clone, Copy, Default)]
struct Reading {
    fps: f32,
    /// Mean inter-frame gap this bucket; `None` when idle (<2 frames).
    frame_ms: Option<f32>,
    /// Frame-interval p50/p95/p99 in ms over the rolling window.
    frame_pct: Option<(f32, f32, f32)>,
    /// 1% low fps (from the p99 gap); `None` when idle.
    low_fps: Option<f32>,
    /// Percent of one core, the figure Activity Monitor prints.
    cpu: Option<f32>,
    /// Percent of wall time the GPU was busy for this process/window.
    gpu: Option<f32>,
    /// Resident bytes, sampled at the tick.
    mem: Option<u64>,
}

impl Stats {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            painter: Painter::of(cx),
            frames: 0,
            last_frame: None,
            frame_times: FrameTimes::default(),
            since: Instant::now(),
            cpu_since: cpu_time(),
            gpu_since: None,
            reading: Reading {
                mem: memory(),
                ..Reading::default()
            },
            history: VecDeque::new(),
            gaps: Vec::new(),
            expanded: false,
            copied: false,
            started: Instant::now(),
            renderer: renderer_name(),
        }
    }

    /// Screenshot seed: plausible history + reading so the sparkline and
    /// expanded rows photograph as they look in use. Never persisted.
    pub fn seed_demo(&mut self, expanded: bool) {
        self.expanded = expanded;
        self.history.clear();
        for i in 0..HISTORY {
            let t = i as f32 / HISTORY as f32;
            let wave = (t * 9.0).sin() * 0.5 + (t * 23.0).cos() * 0.3;
            self.history.push_back(Reading {
                fps: 58.0 + wave * 6.0,
                frame_ms: Some(16.7 - wave),
                frame_pct: Some((15.9 - wave, 19.4 - wave, 21.3 - wave)),
                low_fps: Some(47.0 + wave * 4.0),
                cpu: Some(12.0 + wave * 7.0),
                gpu: Some(21.0 + wave * 9.0),
                mem: Some((148.0 + t * 18.0 + wave * 2.0) as u64 * 1024 * 1024),
            });
        }
        if let Some(last) = self.history.back() {
            self.reading = *last;
        }
        if self.renderer.is_none() {
            self.renderer = Some("GPUI (wgpu)".to_string());
        }
    }

    fn diagnostics_text(&self) -> String {
        let r = self.reading;
        format!(
            "MindVault developer overlay\nfps: {:.0} (frame {}, p50/p95/p99 {}, 1% low {})\ncpu: {}\ngpu: {} ({})\nmem: {}\nuptime: {}\nsamples: {} (60s @ 2Hz)",
            r.fps,
            fmt_ms(r.frame_ms),
            r.frame_pct.map_or_else(
                || "—".into(),
                |(p50, p95, p99)| format!("{p50:.1}/{p95:.1}/{p99:.1} ms")
            ),
            r.low_fps
                .map_or_else(|| "—".into(), |v| format!("{v:.0} fps")),
            fmt_pct(r.cpu),
            fmt_pct(r.gpu),
            self.renderer.as_deref().unwrap_or("renderer unknown"),
            fmt_mem(r.mem),
            fmt_uptime(self.started.elapsed()),
            self.history.len(),
        )
    }
}

fn fmt_pct(v: Option<f32>) -> String {
    v.map_or_else(|| "—".to_string(), |v| format!("{v:.1}%"))
}
fn fmt_ms(v: Option<f32>) -> String {
    v.map_or_else(|| "—".to_string(), |v| format!("{v:.1} ms"))
}
fn fmt_mem(v: Option<u64>) -> String {
    v.map_or_else(
        || "—".to_string(),
        |mem| format!("{:.0} MiB", mem as f32 / 1_048_576.0),
    )
}
fn fmt_uptime(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// Mean + p99 of inter-frame gaps. `None` under two gaps (idle).
fn gap_stats(gaps: &[f32]) -> (Option<f32>, Option<f32>) {
    if gaps.len() < 2 {
        return (None, None);
    }
    let mean = gaps.iter().sum::<f32>() / gaps.len() as f32;
    let mut sorted = gaps.to_vec();
    sorted.sort_by(f32::total_cmp);
    // Worst-1% boundary: the smallest gap in the slowest 1% of frames.
    let worst = ((sorted.len() as f32 * 0.01).ceil() as usize).max(1);
    let idx = sorted.len() - worst.min(sorted.len());
    let p99 = sorted[idx];
    (Some(mean), (p99 > 0.0).then(|| 1000.0 / p99))
}

impl Render for Stats {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        if !self.painter.woken(cx) {
            self.frames += 1;
            if let Some(last) = self.last_frame {
                let gap = now.duration_since(last).as_secs_f32() * 1000.0;
                // Gaps over a second are idle time, not frame time.
                if gap < 1000.0 && self.gaps.len() < 4096 {
                    self.gaps.push(gap);
                }
                self.frame_times.push(gap);
            }
            self.last_frame = Some(now);
        }

        let elapsed = now.duration_since(self.since);
        if elapsed >= TICK {
            let share = |then: Duration, now: Duration| {
                now.saturating_sub(then).as_secs_f32() / elapsed.as_secs_f32() * 100.0
            };
            let cpu = cpu_time();
            // Metal first (GPUI-measured); Linux DRM fdinfo otherwise.
            let gpu = window.gpu_time().or_else(gpu_time);
            let (frame_ms, low_fps) = gap_stats(&self.gaps);
            self.reading = Reading {
                fps: self.frames as f32 / elapsed.as_secs_f32(),
                frame_ms,
                frame_pct: match (
                    self.frame_times.percentile(0.50),
                    self.frame_times.percentile(0.95),
                    self.frame_times.percentile(0.99),
                ) {
                    (Some(p50), Some(p95), Some(p99)) => Some((p50, p95, p99)),
                    _ => None,
                },
                low_fps,
                cpu: self.cpu_since.zip(cpu).map(|(then, cpu)| share(then, cpu)),
                gpu: self.gpu_since.zip(gpu).map(|(then, gpu)| share(then, gpu)),
                mem: memory(),
            };
            if self.renderer.is_none() {
                self.renderer = renderer_name();
            }
            self.history.push_back(self.reading);
            while self.history.len() > HISTORY {
                self.history.pop_front();
            }
            self.frames = 0;
            self.gaps.clear();
            self.since = now;
            self.cpu_since = cpu;
            self.gpu_since = gpu;
        }

        self.painter.lease(1.0 / TICK.as_secs_f32(), LEASE, cx);

        let reading = self.reading;
        let history: Vec<Reading> = self.history.iter().copied().collect();
        let expanded = self.expanded;
        let copied = self.copied;
        let renderer = self.renderer.clone();
        let uptime = fmt_uptime(self.started.elapsed());
        let diag = self.diagnostics_text();
        let entity = cx.entity();
        let copy_entity = entity.clone();
        let card = surface::of(
            "stats",
            SurfaceStyle::Glass(Glass::Regular),
            move |theme, _, _| {
                let fps_color = if reading.fps >= 50.0 || reading.fps == 0.0 {
                    theme.success
                } else if reading.fps >= 30.0 {
                    theme.warning
                } else {
                    theme.danger
                };
                let mut card = popover::popover_card(theme)
                    .id("dev-overlay")
                    .occlude()
                    .cursor_pointer()
                    .w(px(if expanded { WIDTH_EXPANDED } else { WIDTH }))
                    .p(px(theme::layout::space_10()))
                    .flex()
                    .flex_col()
                    .gap(px(theme::layout::space_3()))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .text_color(theme.text_faint)
                                    .child("DEVELOPER"),
                            )
                            .child(
                                div()
                                    .text_style(TextStyle::Caption)
                                    .text_color(theme.text_faint)
                                    .child(if expanded { "▾" } else { "▸" }),
                            ),
                    )
                    .child(metric_row(
                        theme,
                        "FPS",
                        format!("{:.0} · {}", reading.fps, fmt_ms(reading.frame_ms)),
                        fps_color,
                        &history,
                        |r| Some(r.fps),
                        60.0,
                    ))
                    .child(metric_row(
                        theme,
                        "P50/P95",
                        reading.frame_pct.map_or_else(
                            || "—".to_string(),
                            |(p50, p95, _)| format!("{p50:.1}/{p95:.1}"),
                        ),
                        theme.accent,
                        &history,
                        |r| r.frame_pct.map(|(_, p95, _)| p95),
                        33.3,
                    ))
                    .child(metric_row(
                        theme,
                        "P99",
                        reading
                            .frame_pct
                            .map_or_else(|| "—".to_string(), |(_, _, p99)| format!("{p99:.1} ms")),
                        theme.warning,
                        &history,
                        |r| r.frame_pct.map(|(_, _, p99)| p99),
                        33.3,
                    ))
                    .child(metric_row(
                        theme,
                        "CPU",
                        fmt_pct(reading.cpu),
                        theme.accent,
                        &history,
                        |r| r.cpu,
                        100.0,
                    ))
                    .child(metric_row(
                        theme,
                        "GPU",
                        fmt_pct(reading.gpu),
                        theme.busy,
                        &history,
                        |r| r.gpu,
                        100.0,
                    ))
                    .child(metric_row(
                        theme,
                        "MEM",
                        fmt_mem(reading.mem),
                        theme.warning,
                        &history,
                        |r| r.mem.map(|m| m as f32 / 1_048_576.0),
                        history
                            .iter()
                            .filter_map(|r| r.mem)
                            .max()
                            .map_or(256.0, |m| (m as f32 / 1_048_576.0) * 1.15),
                    ));
                if expanded {
                    card = card
                        .child(divider(theme))
                        .child(detail_row(
                            theme,
                            "1% low",
                            reading
                                .low_fps
                                .map_or_else(|| "—".into(), |v| format!("{v:.0} fps")),
                        ))
                        .child(detail_row(
                            theme,
                            "Renderer",
                            renderer.clone().unwrap_or_else(|| "unknown".to_string()),
                        ))
                        .child(detail_row(theme, "Uptime", uptime.clone()))
                        .child(detail_row(
                            theme,
                            "History",
                            format!("{} samples · 60 s", history.len()),
                        ))
                        .child(
                            div()
                                .id("dev-overlay-copy")
                                .occlude()
                                .cursor_pointer()
                                .mt(px(theme::layout::space_4()))
                                .px(px(theme::layout::space_8()))
                                .py(px(theme::layout::space_5()))
                                .rounded(px(Theme::control_radius()))
                                .bg(theme.element_hover)
                                .text_style(TextStyle::Caption)
                                .text_color(theme.text)
                                .child(if copied {
                                    "Copied ✓"
                                } else {
                                    "Copy diagnostics"
                                })
                                .on_mouse_down(gpui::MouseButton::Left, move |_, _, app| {
                                    app.write_to_clipboard(ClipboardItem::new_string(diag.clone()));
                                    copy_entity.update(app, |this, cx| {
                                        this.copied = true;
                                        cx.notify();
                                    });
                                    app.stop_propagation();
                                }),
                        );
                }
                card
            },
        );
        div()
            .id("dev-overlay-wrap")
            .occlude()
            .cursor_pointer()
            .child(card)
            .on_click(move |_, _, app| {
                entity.update(app, |this, cx| {
                    this.expanded = !this.expanded;
                    this.copied = false;
                    cx.notify();
                });
            })
    }
}

fn divider(theme: &Theme) -> impl IntoElement {
    div()
        .h(px(theme::layout::HEIGHT_1))
        .my(px(theme::layout::space_3()))
        .bg(theme.border_faint)
}

fn detail_row(theme: &Theme, label: &'static str, value: String) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(theme::layout::space_10()))
        .child(
            div()
                .text_style(TextStyle::Caption)
                .text_color(theme.text_faint)
                .child(label),
        )
        .child(
            div()
                .truncate()
                .text_right()
                .font_family(theme.font_mono.clone())
                .text_style(TextStyle::Caption)
                .text_color(theme.text_muted)
                .child(SharedString::from(value)),
        )
}

/// One metric: label, value, 60 s sparkline bars (last 30 samples drawn,
/// each bar = 2 s, so the card stays compact).
fn metric_row(
    theme: &Theme,
    label: &'static str,
    value: String,
    color: gpui::Hsla,
    history: &[Reading],
    pick: impl Fn(&Reading) -> Option<f32>,
    scale_max: f32,
) -> impl IntoElement {
    let bars: Vec<f32> = history
        .iter()
        .rev()
        .take(30)
        .map(|r| pick(r).unwrap_or(0.0))
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let max = scale_max.max(1.0);
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(theme::layout::space_8()))
        .child(
            div()
                .w(px(theme::layout::WIDTH_46))
                .text_style(TextStyle::Subheadline)
                .text_color(theme.text_faint)
                .child(label),
        )
        .child(
            div()
                .w(px(VALUE_WIDTH))
                .flex_none()
                .whitespace_nowrap()
                .text_right()
                .font_family(theme.font_mono.clone())
                .text_style(TextStyle::Body)
                .text_color(theme.text)
                .child(SharedString::from(value)),
        )
        .child(
            div()
                .w(px(SPARK_W))
                .h(px(SPARK_H))
                .flex()
                .flex_row()
                .items_end()
                .gap(px(theme::layout::space_1()))
                .children(bars.into_iter().map(move |v| {
                    let h = (v / max).clamp(0.04, 1.0) * SPARK_H;
                    div()
                        .flex_1()
                        .h(px(h))
                        .rounded(px(theme::layout::RADIUS_1))
                        .bg(color.opacity(0.75))
                })),
        )
}

/// Process CPU time — user plus system, every thread. `None` where the platform
/// has no such call.
#[cfg(unix)]
fn cpu_time() -> Option<Duration> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: getrusage fills the struct it is handed, and only on success.
    let usage = unsafe {
        if libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) != 0 {
            return None;
        }
        usage.assume_init()
    };
    let spent = |time: libc::timeval| {
        Duration::from_secs(time.tv_sec as u64) + Duration::from_micros(time.tv_usec as u64)
    };
    Some(spent(usage.ru_utime) + spent(usage.ru_stime))
}

/// The same two figures, from the kernel's own counters. `FILETIME` counts
/// 100-nanosecond ticks, and the two the process has not used are zero rather
/// than absent.
#[cfg(target_os = "windows")]
fn cpu_time() -> Option<Duration> {
    use windows_sys::Win32::{Foundation::FILETIME, System::Threading};

    let zero = || FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut created, mut exited, mut kernel, mut user) = (zero(), zero(), zero(), zero());
    // SAFETY: the four are written only on success, and the pseudo handle
    // `GetCurrentProcess` returns needs no close.
    let read = unsafe {
        Threading::GetProcessTimes(
            Threading::GetCurrentProcess(),
            &mut created,
            &mut exited,
            &mut kernel,
            &mut user,
        )
    };
    if read == 0 {
        return None;
    }
    let ticks = |time: FILETIME| ((time.dwHighDateTime as u64) << 32) | time.dwLowDateTime as u64;
    Some(Duration::from_nanos((ticks(kernel) + ticks(user)) * 100))
}

#[cfg(not(any(unix, target_os = "windows")))]
fn cpu_time() -> Option<Duration> {
    None
}

/// Resident bytes — the figure Activity Monitor prints in its Memory column.
///
/// libc deprecated its Mach bindings in favour of the `mach2` crate; the symbol
/// is a stable part of the platform ABI, and a whole dependency on a published
/// crate is a lot to carry for one port name.
#[cfg(target_os = "macos")]
#[allow(deprecated)]
fn memory() -> Option<u64> {
    let mut info = std::mem::MaybeUninit::<libc::mach_task_basic_info>::uninit();
    let mut count = libc::MACH_TASK_BASIC_INFO_COUNT;
    // SAFETY: task_info fills the struct it is handed, and only on success.
    let info = unsafe {
        if libc::task_info(
            libc::mach_task_self(),
            libc::MACH_TASK_BASIC_INFO,
            info.as_mut_ptr().cast(),
            &mut count,
        ) != libc::KERN_SUCCESS
        {
            return None;
        }
        info.assume_init()
    };
    Some(info.resident_size)
}

/// The working set — what Task Manager prints in its Memory column, and the
/// closest Windows has to a resident size.
#[cfg(target_os = "windows")]
fn memory() -> Option<u64> {
    use windows_sys::Win32::System::{ProcessStatus, Threading};

    let mut counters = unsafe { std::mem::zeroed::<ProcessStatus::PROCESS_MEMORY_COUNTERS>() };
    counters.cb = size_of::<ProcessStatus::PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the struct is filled only on success, and says its own size.
    let read = unsafe {
        ProcessStatus::GetProcessMemoryInfo(
            Threading::GetCurrentProcess(),
            &mut counters,
            counters.cb,
        )
    };
    (read != 0).then_some(counters.WorkingSetSize as u64)
}

/// Resident set size from `/proc/self/status` (`VmRSS`, in KiB) —
/// the figure `top` prints in its RES column. MindVault local patch:
/// upstream has no Linux arm, so the meter read a dash there.
#[cfg(target_os = "linux")]
fn memory() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status.lines().find_map(|line| {
        let kib: u64 = line
            .strip_prefix("VmRSS:")?
            .trim()
            .strip_suffix("kB")?
            .trim()
            .parse()
            .ok()?;
        kib.checked_mul(1024)
    })
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn memory() -> Option<u64> {
    None
}

/// GPU busy time for this process. Linux: DRM fdinfo engine counters.
/// Other platforms: `None` here — Metal is read via `window.gpu_time()`
/// in render, and Windows has no per-process GPU time without PDH.
#[cfg(target_os = "linux")]
fn gpu_time() -> Option<Duration> {
    let mut total_ns: u64 = 0;
    let mut found = false;
    for entry in std::fs::read_dir("/proc/self/fdinfo").ok()?.flatten() {
        let Ok(body) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        if let Some(ns) = parse_fdinfo_gpu_ns(&body) {
            total_ns = total_ns.saturating_add(ns);
            found = true;
        }
    }
    found.then(|| Duration::from_nanos(total_ns))
}

#[cfg(not(target_os = "linux"))]
fn gpu_time() -> Option<Duration> {
    None
}

/// Sum `drm-engine-<name>: <ns> ns` lines from one fdinfo body. Returns
/// `None` when the fd is not a DRM client (no `drm-driver:` line).
fn parse_fdinfo_gpu_ns(body: &str) -> Option<u64> {
    if !body.lines().any(|l| l.starts_with("drm-driver:")) {
        return None;
    }
    let mut total: u64 = 0;
    for line in body.lines() {
        let Some(rest) = line.strip_prefix("drm-engine-") else {
            continue;
        };
        let Some((_, value)) = rest.split_once(':') else {
            continue;
        };
        if let Some(ns) = value
            .trim()
            .strip_suffix("ns")
            .and_then(|v| v.trim().parse::<u64>().ok())
        {
            total = total.saturating_add(ns);
        }
    }
    Some(total)
}

/// Renderer/driver label for the expanded card, best effort and honest:
/// Linux DRM driver from fdinfo, else the platform renderer family.
fn renderer_name() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = std::fs::read_dir("/proc/self/fdinfo") {
            for entry in entries.flatten() {
                let Ok(body) = std::fs::read_to_string(entry.path()) else {
                    continue;
                };
                for line in body.lines() {
                    if let Some(driver) = line.strip_prefix("drm-driver:") {
                        let driver = driver.trim();
                        if !driver.is_empty() {
                            return Some(format!("{driver} (DRM/Vulkan)"));
                        }
                    }
                }
            }
        }
        Some("GPUI (wgpu/Vulkan)".to_string())
    }
    #[cfg(target_os = "macos")]
    {
        Some("GPUI (Metal)".to_string())
    }
    #[cfg(target_os = "windows")]
    {
        Some("GPUI (DirectX)".to_string())
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{FrameTimes, fmt_mem, fmt_pct, fmt_uptime, gap_stats, parse_fdinfo_gpu_ns};
    use std::time::Duration;

    #[test]
    fn fdinfo_sums_engines_only_for_drm_fds() {
        let body = "pos:\t0\ndrm-driver:\ti915\ndrm-engine-render:\t1000 ns\ndrm-engine-copy:\t250 ns\ndrm-total-memory:\t4096 KiB\n";
        assert_eq!(parse_fdinfo_gpu_ns(body), Some(1250));
        assert_eq!(parse_fdinfo_gpu_ns("pos:\t0\nflags:\t02\n"), None);
        assert_eq!(parse_fdinfo_gpu_ns("drm-driver:\tamdgpu\n"), Some(0));
    }

    #[test]
    fn gap_stats_idle_and_busy() {
        assert_eq!(gap_stats(&[]), (None, None));
        assert_eq!(gap_stats(&[16.7]), (None, None));
        let (mean, low) = gap_stats(&[16.7; 100]);
        assert!((mean.unwrap_or(0.0) - 16.7).abs() < 0.01);
        assert!((low.unwrap_or(0.0) - 59.9).abs() < 0.5);
        // One 100 ms hitch in 100 frames: 1% low drops to ~10 fps.
        let mut gaps = vec![16.7; 99];
        gaps.push(100.0);
        let (_, low) = gap_stats(&gaps);
        assert!((low.unwrap_or(0.0) - 10.0).abs() < 0.5);
    }

    #[test]
    fn formatting_is_honest_about_missing() {
        assert_eq!(fmt_pct(None), "—");
        assert_eq!(fmt_pct(Some(12.34)), "12.3%");
        assert_eq!(fmt_mem(None), "—");
        assert_eq!(fmt_mem(Some(150 * 1024 * 1024)), "150 MiB");
        assert_eq!(fmt_uptime(Duration::from_secs(45)), "45s");
        assert_eq!(fmt_uptime(Duration::from_secs(125)), "2m 05s");
        assert_eq!(fmt_uptime(Duration::from_secs(3725)), "1h 02m");
    }

    #[test]
    fn percentiles_are_nearest_rank() {
        let mut times = FrameTimes::default();
        assert_eq!(times.percentile(0.5), None);
        for ms in 1..=100 {
            times.push(ms as f32);
        }
        assert_eq!(times.percentile(0.50), Some(50.0));
        assert_eq!(times.percentile(0.95), Some(95.0));
        assert_eq!(times.percentile(0.99), Some(99.0));
        assert_eq!(times.percentile(1.0), Some(100.0));
    }

    #[test]
    fn idle_gaps_and_junk_are_not_frame_cost() {
        let mut times = FrameTimes::default();
        times.push(8.3);
        times.push(5_000.0); // idle between interactions
        times.push(0.0);
        times.push(f32::NAN);
        assert_eq!(times.len(), 1);
        assert_eq!(times.percentile(0.99), Some(8.3));
    }

    #[test]
    fn window_is_bounded_and_rolls() {
        let mut times = FrameTimes::default();
        for _ in 0..FrameTimes::CAP {
            times.push(16.7);
        }
        for _ in 0..FrameTimes::CAP {
            times.push(8.3);
        }
        assert_eq!(times.len(), FrameTimes::CAP);
        assert_eq!(times.percentile(0.50), Some(8.3));
    }
}
