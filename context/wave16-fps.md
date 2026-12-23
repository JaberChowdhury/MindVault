# Wave 16 — FPS 100+ (Zed 120 reference)

Frame budget at 120Hz: **8.3ms** presented-frame interval. That is
the whole frame — event, render-tree build, layout, paint, GPU
submit — not just our CPU work. At 60Hz the budget is 16.7ms, so
everything that was "fine" can be exactly 2x too slow and only show
up on a 120Hz panel.

## Where the cap actually was

GPUI itself is **not** capped at 60:

- Wayland: `wl_surface.frame` callback drives presentation
  (vsync), `PresentMode::Mailbox`.
- X11: a refresh timer at the RandR mode's refresh rate
  (`mode_refresh_rate`), falling back to 60Hz only when RandR
  reports nothing. It is queried once, not on screen change.
- `gpui::Animation` has no default `max_fps`; `with_animation`
  elements request animation frames at the display rate.

The caps were ours, in the leased-animation clock's callers:

| Path | Before | After |
|---|---|---|
| Hover fades (`motion::HOVER_FPS`) | 60fps lease | 120 (`motion::DISPLAY_FPS`) |
| Floating-panel drag (`ui::floating::DRAG_FPS`) | 60fps lease | 120 |
| Graph settle loop timer | 16ms (~62Hz ceiling, less after frame cost) | 8.33ms, half the sim ticks per frame |
| Graph reveal/timelapse timer | 16ms, +0.018/step | 8.33ms, +0.009/step (same ~0.93s) |
| Terminal output poll | flat 40ms = 25fps ceiling | 8.33ms while output flows, 40ms idle |
| Tab-slide / docking drag leases | already 120 | — |
| Spinner/pulse loaders (`PULSE_FPS`) | 30, deliberate | kept: measured 36% of a core at 120Hz for one spinner (window redraw cost, M-series); chunky cell waves gain nothing |
| Caret blink | 500ms | kept (that's the blink, not a frame cap) |

A 120fps lease on a 60Hz panel coalesces to 60 presented frames —
the lease is a ceiling, not a spin — so claiming the display rate
unconditionally is safe. There is no display-refresh query in the
app today; GPUI doesn't expose one to views. If a 240Hz panel ever
matters, `DISPLAY_FPS` is the one constant to raise (the lease
clamp already allows 240).

## Instrumentation

`ui::stats` (the perf overlay) now shows frame-interval
**p50/p95 and p99** beside FPS/CPU/GPU/MEM: a rolling 240-interval
window (2s at 120Hz), idle gaps >100ms excluded so they don't
swamp the percentiles. FPS alone hides jank; p50 8.3 / p95 25ms
is a broken-feeling 120Hz that averages fine. Note the interval
includes vsync wait — it measures presented cadence, which is
what MD feels; CPU% beside it says how much headroom the build
has. Compose note: the dev-overlay branch's sparklines can plot
`FrameTimes` samples later; the percentile core is pure and
unit-tested here.

## Bottlenecks, ranked

1. **Whole-window re-render per notify.** `NotesApp` is one
   entity; hover/keystroke/scroll re-renders the full tree
   (explorer + editor + panels). Virtualisation bounds the row
   count (explorer `uniform_list`, editor variable-height list,
   bases/inspector/git lists), but every paint still pays the
   O(vault)/O(blocks) pre-passes. Mitigations landed this wave:
   explorer shared-title/folder-note sets cached by tree
   fingerprint (was 2 lowercase allocations per note per frame);
   graph colour groups cached by (generation, group-by) (was a
   key String per node + O(nodes x groups) twice per frame);
   editor gaps fused to one pass. Structural fix (split entities
   per pane) is post-1.0 architecture, not a wave tweak.
2. **Graph sim on the UI thread.** Barnes-Hut O(n log n), capped
   at 500 drawn nodes. Per tick it allocated a fresh quadtree,
   a `Vec` stack **per node** in `accel`, and a fresh
   `HashMap<(i32,i32), Vec<usize>>` collision grid. Scratch
   buffers are now reused across ticks (see numbers below), and
   the per-frame chunk halved with the 120Hz timer, so sim cost
   per presented frame halved at equal ticks/sec. Off-thread sim
   was judged not feasible cleanly this wave: positions are read
   by paint/hit-test/drag every frame, and the measured tick
   fits the budget at the cap.
3. **Graph label shaping per frame.** `shape_text` per labelled
   node per frame; GPUI's line-layout cache is frame-to-frame
   (previous/current), so steady labels hit it. Zoom-fade alpha
   is in the run colour, not the layout key. Acceptable.
4. **Editor per-frame O(blocks) passes** (gaps, runs, hidden,
   folded roots, keys, guesses): six small passes/allocations.
   Only visible blocks build elements (variable list). At 50k
   blocks this is the editor's frame floor; fusing more passes
   is possible but each is a few hundred KB of writes — measure
   on the laptop before micro-fusing further.
5. **Mermaid**: already right — content-hash key (code, size,
   colours, families, font generation), background render,
   raster cached per device scale. No change.
6. **Idle wake-ups**: single-instance poll 200ms (no notify
   unless a request lands), stats lease 2/s only while the
   overlay is mounted, caret blink 500ms while focused,
   watcher debounced, autosave/git/sync/update on
   minute-to-hour timers. Nothing polls per frame at idle.
   Terminal poll is now adaptive (above).

## Measured numbers

Headless lavapipe numbers are **not** representative of presented
FPS (software Vulkan, no vsync, no compositor) and are not quoted
as such. CPU-side frame-build costs, release profile, VM
(4 vCPU, contended by parallel workers — treat as upper bounds):

Graph sim tick (Barnes-Hut + springs + collision), median of
7 full settles, `Simulation`/`QuadTree` extracted verbatim from
`app/src/graph.rs` and built `rustc -O opt-level=3` (the fat-LTO
release app build OOMs this 8GB VM; the in-tree ignored bench
`graph_step_bench` reproduces it where release builds fit).
VM contended by parallel workers, so p95 at 2,000 is noise;
medians were stable across repeats:

| nodes | before ms/tick | after ms/tick | sim ms/frame before | sim ms/frame after |
|---|---|---|---|---|
| 233 (MD's vault) | 0.294 | 0.184 (-37%) | 20 ticks x 0.294 = 5.9 @60Hz | 10 x 0.184 = **1.8** @120Hz |
| 500 (drawn cap) | 0.834 | 0.575 (-31%) | 12 x 0.834 = 10.0 @60Hz | 6 x 0.575 = **3.5** @120Hz |
| 2,000 (uncapped stress) | 4.42 | 4.17 (-6%) | — (never drawn; cap is 500) | — |

Before, the 500-node settle alone spent ~10ms of CPU per frame —
over the whole 120Hz budget before paint. After: 3.5ms, leaving
~4.8ms for render/layout/paint/submit. At MD's 233 nodes the sim
is 1.8ms/frame while settling, zero once settled (the loop
stops; idle graph draws nothing).

Pacing ceilings, before -> after: hover fade 60->120fps lease,
floating drag 60->120, graph settle/reveal ~62->120Hz,
terminal output 25->120fps while flowing. Presented FPS on a
real 120Hz panel is the laptop measurement still owed (below);
nothing in the app now caps below the display rate except the
deliberate 30fps spinner lease.

## What blocks true 120

- Nothing in GPUI's presentation path on Wayland/X11 (above).
- Our render-tree build must fit 8.3ms with layout+paint+submit.
  On MD's laptop this needs one real measurement: perf overlay
  on, 120Hz panel, scroll the explorer / type in a big note /
  open the graph, read p50/p95. That measurement was **not**
  done from the VM (no GUI launch on MD's session).
- X11 refresh rate is sampled once at window creation; moving
  the window to a faster monitor won't raise it (GPUI-side).
