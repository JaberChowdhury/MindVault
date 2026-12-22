# Battery / memory footprint — measured, not claimed

Wave 14. Roadmap item: "measure and publish; native app should idle
in tens of MB, not hundreds." This file is the measurement record;
the user-facing summary lives in `docs/benchmarks.md`. Numbers are
labelled by host and profile and are only as good as the harness
that produced them (`script/stress.py`, `leak_check` example).

## How idle is measured

- **Parked idle CPU/RSS**: `leak_check` mounts the real app
  headlessly (lavapipe software Vulkan), runs open/edit/search/graph
  cycles, then sleeps parked for 5 s sampling `/proc/self/stat`
  (CPU) and RSS. This is a battery *proxy*: a parked app burning
  ~0% CPU wakes the CPU ~never; it is not a watt measurement and
  says nothing about GPU/compositor cost on a real desktop, where
  rendering is hardware-accelerated instead of lavapipe.
- **Shot peak RSS**: `script/stress.py run/perf` polls VmHWM of the
  headless `shot` process (main/graph views, seeded tabs, stats
  overlay). Peak during load, not idle.
- **CLI RSS / binary / index size**: stress harness footprint step.
  Debug binaries carry line tables and no LTO; release is
  `lto=fat, codegen-units=1, strip=symbols` (workspace Cargo.toml),
  so debug sizes are an upper bound, never the shipped size.

## Results

Wave 14, VM (4 vCPUs, load ~6–10 from sibling workers), **debug
build**, lavapipe, binaries from `a4428bb`,
`script/stress.py run --level L0/L1 --quick --idle`:

| measure | L0 (100 notes) | L1 (2,032 notes) |
|---|---|---|
| parked idle CPU (5 s) | 0.00% of one core | 0.00% of one core |
| idle RSS (leak_check soak, 40 notes) | 227.3 start / 227.7 peak / 211.8 end MiB, PLATEAU | 220.2 start / 228.0 peak / 228.0 end MiB, flagged GROWING* |
| leak close-all RSS (3 rounds) | 227.0 MiB flat, slope 0.0 | 240.1→240.2 MiB, slope +0.1 |
| GUI shot peak RSS (main / graph) | 367 MiB / — | 380 MiB / 451 MiB |
| CLI peak RSS | 19–25 MiB | 25–60 MiB |
| CLI binary (debug) | 139.0 MiB | 139.0 MiB |
| persisted search index | 0.09 MiB | 1.87 MiB |

* The L1 idle soak's fitted slope (+2.7 MiB/min over 15 samples)
tripped leak_check's GROWING verdict (exit 1) even though peak ==
end RSS and the separate close-all slope was +0.1 MiB; the L0 soak
plateaued. Under load ~6–10 the soak's wall-clock sampling is
distorted, so treat GROWING as "re-check on a quiet machine", not
proof of a leak — and not proof of absence either.

Release profile: **not measured this run.** A fat-LTO release
build was not run on the contended VM; debug sizes/RSS are an
upper bound, and the shipped-binary/idle numbers must come from a
release build (laptop or CI artifact) before any footprint claim
is made to users.

## Verdict on "tens of MB"

Not yet. Idle CPU is genuinely ~0 (battery-friendly wakeup
behaviour), but idle RSS in the measured profile is **212–228
MiB — hundreds, not tens**. Caveats that inflate it: debug build
(line tables, unoptimised code, larger allocations), lavapipe
software Vulkan (renderer buffers a hardware GPU would hold in
VRAM), and the soak harness itself. Caveats that do not explain
it away: Wave 13 measured the same ~226 MiB, shot peak RSS is
stable wave over wave, and the CLI — same index code, no GUI —
peaks at 19–60 MiB, so the bulk is GUI/renderer/assets, not the
vault index. Until a release build on real hardware idles in the
tens of MiB, the roadmap item stays open; what is done is the
measurement + publication half.

## What would move it

- Release-profile idle RSS on a real desktop (hardware Vulkan/Metal)
  is the number users feel; VM+lavapipe+debug is the regression
  guard, not the headline.
- If idle RSS stays in the hundreds in release: profile where it
  goes (renderer allocations vs index vs note bodies) before
  optimising blind. The persisted search index at 10k notes is
  ~10 MiB on disk (Wave 13); in-memory structures are the suspect,
  not the vault files.
