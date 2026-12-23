# MindVault vs Obsidian — comparison protocol

No comparison number is published until it is produced by this
protocol. The harness refuses to tabulate mismatched runs
(`script/stress.py compare` banners them NOT PUBLISHABLE), but it
cannot stop a human from measuring unfairly — this page is the
fairness contract. Roadmap items "Instant everything" and
"Battery/memory footprint" stay open until a run under this protocol
exists on real hardware.

## Ground rules

1. **Same machine, same session.** Both apps on the same computer,
   plugged into power, same display/resolution/scaling, no other
   heavy load. Record host label (`laptop`), OS, CPU, RAM, GPU.
   VM/lavapipe numbers are regression guards and are never compared
   against Obsidian.
2. **Release vs release.** MindVault = the shipped release build
   (fat LTO, stripped; the installer artifact, not a dev build).
   Obsidian = the current public installer build. Record both
   versions. `compare` rejects a non-release MindVault record.
3. **Same vault, byte-identical, fresh copy per app.** Generate the
   seeded 10k vault (`script/stress.py gen --level L2`), then copy
   it twice. Each app opens its own copy so its index/cache
   (`.mindvault/`, `.obsidian/`) never pollutes the other's copy.
   The vault hash in both JSON records must match the generated
   manifest hash (content excluding `.mindvault/`/`.obsidian/`).
4. **Default configuration.** Fresh profile/config for both, default
   theme, no community plugins/extensions, no sync, no custom CSS.
   If a feature needs a plugin in one app and is built into the
   other, that is reported as a feature note, not hidden by
   installing plugins for the benchmark.
5. **Repetitions, median + p95.** Every timed surface: ≥5 reps,
   report median and p95, state the rep count. First-ever launch
   (index creation, font cache, Gatekeeper/SmartScreen) is reported
   separately as "first run", never mixed into cold-start reps and
   never silently dropped.
6. **Cold vs warm, defined.** *Cold start* = process not running,
   OS file cache as-is (do not purge caches for one app only),
   launch → vault interactive (file tree painted and a note can be
   opened/edited). *Warm* = app already running with the vault
   indexed. Search/graph numbers state which one they are.
7. **Idle means parked.** After opening the vault and letting
   indexing finish, leave the app untouched and unfocused-but-visible
   for 60 s; report mean CPU (% of one core) and RSS at the end of
   the window. Minimised/background idle may be reported as a second
   row, labelled as such.
8. **Install size** = bytes on disk of the installed app (all
   shipped binaries + bundled assets), plus the download size of
   the installer artifact. State the package format (tar.gz/.deb/
   AppImage/…) for both.

## Surfaces (same queries, same order)

| surface | MindVault | Obsidian |
|---|---|---|
| cold start to interactive | launch release GUI on the vault copy; time to editable note | same |
| 10k vault open | vault switch/open → file tree + index ready | same |
| search | queries `vault`, `quixotic zephyr`, `tag:stress`, `'needle phrase'`; warm, time to results painted | same queries in core Search; warm |
| graph | global graph open → layout settled | core Graph view, global, same |
| idle RSS/CPU | 60 s parked after settle (rule 7) | same |
| install/download size | shipped binaries + installer artifact | installed app + installer |

Search timing by stopwatch/screen recording is acceptable if the
method is stated; frame-counting a recording is better. Do not
compare MindVault's cold-CLI search (process start + index build
per invocation) against Obsidian's warm in-app search — the
footprint record labels its CLI proxies, and the laptop run must
replace them with the GUI surfaces above before publishing.

## Recording a run

```sh
# MindVault side (laptop, release binaries, real GPU):
cargo build --release -p markdown-editor \
  --bin markdown-editor --bin mindvault --bin mindvault-mcp \
  --example shot --example leak_check
# (--quick is for smoke runs only, not a publishable record)
python3 script/stress.py footprint --level L2 \
  --profile release --label laptop --vk-icd system \
  --out /tmp/mv-footprint
#   -> /tmp/mv-footprint/footprint.json + footprint.md
#   (--profile release fails loudly if the shipped binaries found
#    are not release-profile; --vk-icd system uses the real GPU
#    driver instead of lavapipe software Vulkan.)

# Obsidian side: fill the template by hand from the measurements
# above, keeping vault.hash / vault.notes / host_label identical:
python3 script/stress.py compare --template > /tmp/obsidian.json
#   ... measure Obsidian, fill metrics + version + method ...

python3 script/stress.py compare \
  --mindvault /tmp/mv-footprint/footprint.json \
  --obsidian /tmp/obsidian.json --out /tmp/mv-footprint
#   -> comparison.md; exit 1 + NOT PUBLISHABLE banner if the vault
#      hash/notes/host differ or MindVault was not release.
```

Publish only a `comparison.md` with no NOT PUBLISHABLE banner,
together with both JSON records, both app versions, and the host
description. Unmeasured rows stay "— (not measured)"; never
estimate a competitor number.

## Known asymmetries to state, not exploit

- Obsidian is Electron; MindVault is a native GPUI app. That is the
  point of the footprint comparison, but say it plainly rather than
  implying an apples-to-apples renderer test.
- Index warm-up differs: both apps index on first open. First-run
  cost is reported separately (rule 5); steady-state reps start
  from an already-indexed copy for both.
- Feature sets differ (built-in Dataview-style bases/canvas/kanban
  vs core/plugin split). Footprint rows measure the default
  configuration (rule 4); feature parity is the roadmap's job, not
  something to equalise by disabling MindVault features.
