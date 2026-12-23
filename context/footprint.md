# Battery / memory footprint — measured, not claimed

Wave 14, updated Wave 15 (harness + protocol; laptop run pending).
Roadmap item: "measure and publish; native app should idle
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
- **Wave 15 harness**: `script/stress.py footprint --profile
  release --label laptop --vk-icd system` records all shipped
  binaries (GUI/CLI/MCP + gzip proxy — GUI size was previously
  unmeasured), cold-start min/median, shot wall-minus-settle, idle
  RSS start/peak/end parsed from `leak_check` (previously only the
  raw line was kept), host/load/rev/renderer labels and warnings;
  a release run fails if shipped binaries are not release-profile.
  `script/stress.py compare` + `docs/obsidian-comparison.md` define
  the same-vault/same-machine Obsidian protocol and refuse
  mismatched or debug comparisons. Unit tests:
  `script/test_stress.py`.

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

Wave 15, VM (4 vCPUs, load 6.10 at start from sibling workers),
**debug build**, lavapipe, `f93065d`,
`script/stress.py footprint --level L2 --quick --profile debug
--label VM` (all L2 budgets pass):

| measure | value |
|---|---|
| parked idle CPU (5 s) | 0.00% of one core |
| idle/soak RSS (40 notes) | 229.0 start / 237.7 peak / 237.7 end MiB, GROWING |
| leak close-all RSS (3 rounds) | 243.4→243.5 MiB, slope +0.1 |
| GUI shot peak RSS, 10k (main / graph) | 435.1 / 530.8 MiB |
| cold CLI start min/median; scan+index; cold search p50/p95 | 0.006/0.007 s; 1.457 s; 6.286/10.415 s |
| shipped binaries GUI/CLI/MCP (debug) | 437.1 / 140.3 / 72.6 MiB (649.9 total; 135.0 MiB gzip) |
| persisted search index (10k) | 10.0 MiB |

vs Wave 13/14: idle CPU still 0, but RSS is up (shot main 435 vs
400 MiB at Wave 13 L2, graph 531 vs 495, soak end 237.7 vs
212–228) and the soak verdict is GROWING again (peak == end, flat
close-all slope, contended sampling). Not proof of a leak and not
proof of absence — re-check on a quiet machine in release. The
release build was deliberately not run on the shared VM (fat LTO
would monopolise the flock); the harness now fails a
`--profile release` run whose shipped binaries are not
release-profile, so the laptop run cannot silently measure debug.

## Verdict on "tens of MB"

Not yet. Idle CPU is genuinely ~0 (battery-friendly wakeup
behaviour), but idle RSS in the measured profile is **212–238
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

## v0.0.4 update (Wave 15/16, laptop release)

Release build on real hardware (MD's laptop, L1 2,032-note vault):
idle RSS **112–117 MiB**, idle CPU 0%, shot peak 154 MiB, graph
182 MiB, cold search p95 0.106 s, scan+index 0.037 s. Shipped
binaries GUI 113.6 / CLI 19.0 / MCP 3.1 MiB. Wave 16 bundle work
cut total installed size 142.3 MB → 129.0 MB (**-9.3%**, measured
on the laptop; see `context/wave16-bundle.md`) and added memory
caps/interning so large-vault growth is bounded
(`context/wave16-memory.md`). Still not "tens of MiB" at idle, so
the roadmap item stays open honestly; the measurement half is done
in both VM-debug and laptop-release profiles.
