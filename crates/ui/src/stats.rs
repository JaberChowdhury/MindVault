//! [`Stats`] — the meter: how many frames this window is drawing, and what the
//! process, the GPU and memory cost, while you watch it.
//!
//! A window at rest reads `0`. The count comes from this view's own renders,
//! which is the same number: gpui re-renders every uncached view once per
//! window draw. The one render it does not count is the one its own tick
//! provoked, and [`Painter::woken`] is what says which that was — the clock
//! knows, so nothing here has to infer it from a stopwatch. Those two draws a
//! second are the meter's own cost, and the CPU figure includes them.
//!
//! Placement is the caller's, as it is for [`crate::control_bar`]:
//!
//! ```ignore
//! let meter = cx.new(Stats::new);
//! div().relative().size_full()
//!     .child(page)
//!     .child(div().absolute().top(px(16.0)).right(px(16.0)).child(meter.clone()))
//! ```
//!
//! [`crate::floating::panel`] is what makes one draggable.

use std::time::Duration;

use gpui::{
    Context, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window, div, px,
};
use motion::Painter;
use theme::{Glass, SurfaceStyle, TextStyle, Theme, Typeset};
use web_time::Instant;

use crate::{popover, surface};

/// How often the meter refreshes once nothing else is drawing, and so the span
/// each reading is measured over.
const TICK: Duration = Duration::from_millis(500);

/// How long the claim on the clock outlives the render that took it.
const LEASE: Duration = Duration::from_secs(1);

/// The box's width. Public because a host placing the meter by its trailing
/// edge has to know how wide it is.
pub const WIDTH: f32 = 148.0;

/// Width of the value column, so a digit arriving or leaving never reflows the
/// row it is in.
const VALUE_WIDTH: f32 = 64.0;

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

/// The frame and CPU meter. One per window — two mounted meters each count the
/// other's frames, and neither reads zero again.
pub struct Stats {
    painter: Painter,
    /// Draws this bucket that the meter did not ask for.
    frames: u32,
    /// Last non-meter render, for the frame interval.
    last_frame: Option<Instant>,
    frame_times: FrameTimes,
    since: Instant,
    /// Process CPU time at [`Self::since`].
    cpu_since: Option<Duration>,
    /// GPU time spent on this window's frames at [`Self::since`].
    gpu_since: Option<Duration>,
    /// Held between recomputes, so the digits stand still long enough to read.
    reading: Reading,
}

#[derive(Clone, Copy, Default)]
struct Reading {
    fps: f32,
    /// Frame-interval p50/p95/p99 in ms over the rolling window.
    frame_ms: Option<(f32, f32, f32)>,
    /// Percent of one core, the figure Activity Monitor prints.
    cpu: Option<f32>,
    /// Percent of wall time the GPU was busy on this window's frames. `None`
    /// off Metal, where nothing measures it.
    gpu: Option<f32>,
    /// This process's resident bytes — a level rather than a rate, so it is
    /// sampled at the tick instead of differenced across one. `None` where the
    /// platform hands out no process figure, a browser tab included.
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
            // Sample memory up front so the first frame already shows
            // a real figure instead of a dash until the first tick.
            reading: Reading {
                mem: memory(),
                ..Reading::default()
            },
        }
    }
}

impl Render for Stats {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        if !self.painter.woken(cx) {
            self.frames += 1;
            if let Some(last) = self.last_frame {
                self.frame_times
                    .push(now.duration_since(last).as_secs_f32() * 1000.0);
            }
            self.last_frame = Some(now);
        }

        let elapsed = now.duration_since(self.since);
        if elapsed >= TICK {
            let share = |then: Duration, now: Duration| {
                now.saturating_sub(then).as_secs_f32() / elapsed.as_secs_f32() * 100.0
            };
            let (cpu, gpu) = (cpu_time(), window.gpu_time());
            self.reading = Reading {
                fps: self.frames as f32 / elapsed.as_secs_f32(),
                frame_ms: match (
                    self.frame_times.percentile(0.50),
                    self.frame_times.percentile(0.95),
                    self.frame_times.percentile(0.99),
                ) {
                    (Some(p50), Some(p95), Some(p99)) => Some((p50, p95, p99)),
                    _ => None,
                },
                cpu: self.cpu_since.zip(cpu).map(|(then, cpu)| share(then, cpu)),
                gpu: self.gpu_since.zip(gpu).map(|(then, gpu)| share(then, gpu)),
                mem: memory(),
            };
            self.frames = 0;
            self.since = now;
            self.cpu_since = cpu;
            self.gpu_since = gpu;
        }

        self.painter.lease(1.0 / TICK.as_secs_f32(), LEASE, cx);

        let reading = self.reading;
        surface::of(
            "stats",
            SurfaceStyle::Glass(Glass::Regular),
            move |theme, _, _| {
                popover::popover_card(theme)
                    .w(px(WIDTH))
                    .p(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(row(theme, "FPS", format!("{:.0}", reading.fps)))
                    .child(row(
                        theme,
                        "P50/P95",
                        reading.frame_ms.map_or_else(
                            || "—".to_string(),
                            |(p50, p95, _)| format!("{p50:.1}/{p95:.1}"),
                        ),
                    ))
                    .child(row(
                        theme,
                        "P99",
                        reading
                            .frame_ms
                            .map_or_else(|| "—".to_string(), |(_, _, p99)| format!("{p99:.1} ms")),
                    ))
                    .child(row(
                        theme,
                        "CPU",
                        reading
                            .cpu
                            .map_or_else(|| "—".to_string(), |cpu| format!("{cpu:.1}%")),
                    ))
                    .child(row(
                        theme,
                        "GPU",
                        reading
                            .gpu
                            .map_or_else(|| "—".to_string(), |gpu| format!("{gpu:.1}%")),
                    ))
                    .child(row(
                        theme,
                        "MEM",
                        reading.mem.map_or_else(
                            || "—".to_string(),
                            // Whole megabytes: a fourth digit and a decimal together
                            // outgrow the value column, and this number moves in
                            // megabytes anyway.
                            |mem| format!("{:.0} MB", mem as f32 / 1e6),
                        ),
                    ))
            },
        )
    }
}

fn row(theme: &Theme, label: &'static str, value: String) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .text_style(TextStyle::Subheadline)
                .text_color(theme.text_faint)
                .child(label),
        )
        .child(
            div()
                .w(px(VALUE_WIDTH))
                .text_right()
                .font_family(theme.font_mono.clone())
                .text_style(TextStyle::Body)
                .text_color(theme.text)
                .child(SharedString::from(value)),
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

#[cfg(test)]
mod tests {
    use super::FrameTimes;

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
