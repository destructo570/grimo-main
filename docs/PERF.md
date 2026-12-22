# Measured performance (phase 8, unit 2)

Measurement report for `grimo` on the rune stack, headless `Runtime` and `--snap`
CLI, against the running test containers from `scripts/start-test-db.sh`
(Postgres 17 on `localhost:5433`, database `grimo_test`). There is no
head-to-head benchmark against Beekeeper/DBeaver here; these are our own
numbers, labelled by build profile, sample count and what the clock actually
covers. Timings are wall clock on one Linux x86_64 machine, Rust 1.99.1, rune
git pin `ff611433f2dd67b660a38bca3655eb675038581e`.

No production behaviour was changed or optimized in this unit. The only code
change is three `#[ignore]`d measurement tests in `src/main.rs` and this report.

## Summary

| # | Measurement | Build | N | Median | Min | Max | What limits it |
|---|---|---|---|---|---|---|---|
| 1a | Startup, spawn to CLI exit, default `--snap --settle` | debug | 10 | 694.6 ms | 674.9 ms | 732.2 ms | Process spawn + loader, headless GPU init, fonts, first layout/frame, PNG write |
| 1b | Startup, spawn to CLI exit, default `--snap --settle` | release + `rune/tooling` CLI | 10 | 143.6 ms | 138.9 ms | 165.8 ms | Same, with much smaller binary and optimized first frame |
| 2a | Cold click Connect to observed Connected | release | 5 | 16.2 ms | 12.9 ms | 21.4 ms | Worker spawn + local Postgres handshake + 1 ms poll observation |
| 2b | Cold click Connect to first SELECT 1 result rendered (includes catalog load in worker) | release | 5 | 27.6 ms | 25.9 ms | 34.2 ms | Connect + queued catalog queries before execute + query + frames |
| 2c | Steady click Run to rendered, SELECT 1 | release | 5 | 3.12 ms | 2.81 ms | 4.48 ms | Headless Runtime frames around click + 0.43 ms worker execution |
| 2d | Steady click Run to rendered, 10k rows | release | 5 | 10.53 ms | 9.41 ms | 18.50 ms | Local Postgres exec/fetch (3.65 ms) + grid frame/layout |
| 3a | 100k-row worker execution (`client.query` only) | release | 5 | 99.45 ms | 90.28 ms | 140.08 ms | Server `generate_series` + wire fetch into `postgres::Row` |
| 3b | 100k-row `SqlValue` mapping (`rows_from_pg` probe) | release | 1 | 10.92 ms | 10.92 ms | 10.92 ms | Pure CPU mapping to `Vec<Vec<SqlValue>>` |
| 3c | 100k-row click Run to rendered | release | 5 | 136.36 ms | 123.00 ms | 180.01 ms | Execute + mapping + repeated-run click frames (re-rendering prior grid) |
| 3d | 100k-row result render frame | release | 5 | 4.90 ms | 4.76 ms | 5.09 ms | One headless frame with 100k-row result state |
| 3e | 100k-row worker execution (`client.query` only) | debug | 5 | 138.00 ms | 113.97 ms | 163.96 ms | Same as 3a; unoptimized worker-side overhead |
| 3f | 100k-row `SqlValue` mapping (`rows_from_pg` probe) | debug | 1 | 51.75 ms | 51.75 ms | 51.75 ms | Unoptimized pure CPU mapping |
| 3g | 100k-row click Run to rendered | debug | 5 | 326.86 ms | 280.34 ms | 358.64 ms | Mapping + click frames re-rendering prior grid + grid render frame |
| 3h | 100k-row result render frame | debug | 5 | 34.19 ms | 33.70 ms | 37.59 ms | Unoptimized headless frame with 100k-row result state |
| 4 | Catalog: observed Connected to `CatalogState::Loaded` | release | 5 | 6.20 ms | 2.25 ms | 12.66 ms | Three catalog SQL queries + worker event + 1 ms poll observation |
| 5 | Snapshot frame cost, see table below | release + `rune/tooling` CLI | 1 each | 32.5-35.8 ms p99 | | | Single first headless frame (layout/text/instance upload), not steady state |

## 1. Startup

Command: exact loop in [Reproduce](#reproduce); each run wraps
`./target/{debug,release}/rune-boilerplate --snap target/perf-startup-<build>.png --settle`
with `date +%s%N` before spawn and after process exit.

| Build | N | Median | Min | Max | Internal line (run 1) |
|---|---|---|---|---|---|
| debug | 10 | 694.6 ms | 674.9 ms | 732.2 ms | gpu init 39.0 ms, first frame 75.30 ms, 40 layout nodes, 113 glyphs |
| release + `rune/tooling` | 10 | 143.6 ms | 138.9 ms | 165.8 ms | gpu init 16.1 ms, first frame 19.97 ms, 40 layout nodes, 113 glyphs |

What the shell clock includes: process spawn, dynamic loading, CLI parse, font
scan/load, headless GPU initialization, first layout and first settled frame
(default disconnected state), PNG encode/write, and teardown. It excludes any
database connection or network wait: the app starts disconnected and does not
connect at startup. Most of the gap between the internal first-frame time
(75.3 / 20.0 ms) and the shell wall time (694.6 / 143.6 ms) is process startup
and PNG write/exit; the debug binary is ~1.0 GB of debug info versus ~76 MB
release, so loader/page-in cost is visible.

Method caveat: plain `cargo build --release` ignores Rune's CLI flags because
the upstream `rune` crate gates them on `debug_assertions` or the `tooling`
feature; plain release with `--snap` tries the native-window path and blocks
headless. Release startup/snapshot numbers therefore use
`cargo build --release --features rune/tooling` (same optimized profile plus
the upstream CLI feature; `Cargo.toml` untouched). Debug already has the CLI
via `debug_assertions`.

## 2. Query-to-render

Command:
`cargo test --release perf_query_to_render -- --ignored --nocapture`
(plain release test profile). The test drives the existing `click_key` helper
(alignment frame, pointer down/up, three trailing frames) and a wait loop
modelled on `wait_query_settled` that calls `rt.frame(1/60)` and sleeps 1 ms
between checks; it avoids cloning the result. `worker_execution_ms` is the
existing `QueryResult.execution_ms`, measured inside `exec.rs` around
`client.query` only.

| Metric | What the clock covers | N | Median | Min | Max | Build | Limits it |
|---|---|---|---|---|---|---|---|
| Cold click Connect -> observed Connected | `click_key("connect")` + poll observation | 5 | 16.2 ms | 12.9 ms | 21.4 ms | release | Worker thread spawn + TCP/Postgres auth/startup on localhost + click/poll overhead |
| Cold connected -> first SELECT 1 rendered | Observed Connected -> click Run -> Results state observed + one settle frame; catalog load is queued ahead of the query on the worker | 5 | 13.7 ms | 4.6 ms | 17.7 ms | release | Queued catalog SQL + query + Runtime frames |
| Cold click Connect -> first SELECT 1 rendered | Click Connect through first rendered results frame; SQL was pre-seeded in tab state (no typing cost) | 5 | 27.6 ms | 25.9 ms | 34.2 ms | release | Connect + catalog + query + frames |
| Cold worker execution, SELECT 1 | `client.query` only | 5 | 0.27 ms | 0.22 ms | 0.39 ms | release | Local Postgres round trip |
| Steady click Run -> rendered, SELECT 1 | `click_key("run-query")` through Results state + one settle frame; after catalog loaded, editor text set before timing | 5 | 3.12 ms | 2.81 ms | 4.48 ms | release | Headless Runtime frame/click cost dominates (see 2.18 ms click helper below) |
| -- click helper alone | Alignment frame + pointer dispatch + 3 trailing frames | 5 | 2.18 ms | 1.50 ms | 3.47 ms | release | Four ~0.6 ms headless frames; in some runs the query already finished inside these trailing frames |
| -- worker execution | `client.query` only | 5 | 0.43 ms | 0.32 ms | 0.66 ms | release | Local Postgres round trip |
| Steady click Run -> rendered, 10k rows | Same as SELECT 1; `generate_series(1,10000)`, 2 columns | 5 | 10.53 ms | 9.41 ms | 18.50 ms | release | Postgres exec/fetch (3.65 ms median) + grid frame build (1.04 ms) + click frames (2.56 ms) |
| -- worker execution, 10k rows | `client.query` only | 5 | 3.65 ms | 3.27 ms | 6.94 ms | release | Server row generation + wire fetch |

What limits it: at this scale the clock is mostly headless Runtime frame
overhead around the click and the local Postgres round trip, not rendering
cost. Observation resolution is one 1 ms sleep plus one frame per poll; state
timestamps are when the test observed the state, so they can include up to
that observation delay. `click_key`'s trailing frames are included in
click-to-render; `state_ms == click_helper_ms` on runs that completed inside
those frames, so `worker_execution_ms` is reported separately rather than
being inferred from the wall time.

## 3. Large results (100k rows x 2 columns)

SQL:
`SELECT g AS id, md5(g::text) AS payload FROM generate_series(1, 100000) AS g`.

Commands:
`cargo test --release perf_large_result -- --ignored --nocapture` and
`cargo test perf_large_result -- --ignored --nocapture`.

| Metric | What the clock covers | Build | N | Median | Min | Max |
|---|---|---|---|---|---|---|
| Worker execution | `QueryResult.execution_ms` inside `exec.rs`, around `client.query` only (prepares excluded; mapping excluded) | release | 5 | 99.45 ms | 90.28 ms | 140.08 ms |
| Worker execution | same | debug | 5 | 138.00 ms | 113.97 ms | 163.96 ms |
| `SqlValue` mapping probe | `model::rows_from_pg` on 100k `postgres::Row`s fetched on a separate direct client in the same test | release | 1 | 10.92 ms | 10.92 ms | 10.92 ms |
| `SqlValue` mapping probe | same | debug | 1 | 51.75 ms | 51.75 ms | 51.75 ms |
| Combined worker-path estimate | worker execution median + mapping probe | release | 5 + 1 | 110.36 ms | -- | -- |
| Combined worker-path estimate | worker execution median + mapping probe | debug | 5 + 1 | 189.74 ms | -- | -- |
| Click Run to Results state observed | includes click helper frames (on repeat runs they re-render the previous 100k grid) + prepare + execute + mapping + worker event + poll | release | 5 | 131.27 ms | 118.10 ms | 175.25 ms |
| Click Run to rendered | state above + one settle frame | release | 5 | 136.36 ms | 123.00 ms | 180.01 ms |
| Click Run to Results state observed | same | debug | 5 | 292.67 ms | 245.48 ms | 321.06 ms |
| Click Run to rendered | same | debug | 5 | 326.86 ms | 280.34 ms | 358.64 ms |
| Click helper alone | alignment + dispatch + 3 trailing frames; repeated runs render prior 100k grid | release | 5 | 14.76 ms | 2.35 ms | 17.03 ms |
| Click helper alone | same | debug | 5 | 85.81 ms | 46.30 ms | 93.04 ms |
| Result render frame | one frame after Results observed that mounts `results-table-1` | release | 5 | 4.90 ms | 4.76 ms | 5.09 ms |
| Result render frame | same | debug | 5 | 34.19 ms | 33.70 ms | 37.59 ms |
| Non-execute state overhead (state - execution, per run) | prepare + mapping + click frames + poll/event overhead | release | 5 | 32.21 ms | 26.92 ms | 35.17 ms |
| Non-execute state overhead | same | debug | 5 | 132.37 ms | 131.51 ms | 183.06 ms |

RSS measured from `/proc/self/status` `VmRSS` around the Run click
(approximate, includes both worker rows and mapped result state; allocator
retention affects later runs):

| Build | Before run 1 | After run 1 (delta) | After run 2 (delta) | Steady RSS after runs |
|---|---|---|---|---|
| release | 43.5 MB | 74.6 MB (+31.1 MB) | 98.1 MB (+23.4 MB) | ~96 MB |
| debug | 108.9 MB | 140.2 MB (+31.3 MB) | 163.7 MB (+23.5 MB) | ~162 MB |

What limits it: the worker query plus wire fetch is the largest share
(99.5 ms of 131.3 ms click-to-state in release; 138.0 of 292.7 ms in debug),
then `SqlValue` mapping (10.9 ms release / 51.7 ms debug), then the click
helper's repeated frames (re-rendering the previous 100k grid, 14.8 ms release
/ 85.8 ms debug), then the result frame (4.9 ms release / 34.2 ms debug).
Nothing is pathological: combined worker-path estimate is ~110 ms release and
~190 ms debug (well under the 2 s threshold), peak first-run RSS growth is
~31 MB, and repeated runs stay flat. No optimization was made.

## 4. Catalog latency

Command: `cargo test --release perf_catalog_latency -- --ignored --nocapture`
(plain release test profile, live DB, N=5 fresh runtimes). `Connected` and
`Loaded` timestamps are observed by the same 1 ms-sleep + one-frame poll loop;
each iteration uses a fresh `State::default()` and clicks Connect.

| Metric | What the clock covers | N | Median | Min | Max | Build | Limits it |
|---|---|---|---|---|---|---|---|
| Click Connect -> observed Connected | includes click helper frames + connection | 5 | 19.6 ms | 14.0 ms | 27.9 ms | release | Worker spawn + local Postgres connect + click frames |
| Observed Connected -> observed `CatalogState::Loaded` | starts when the test observes Connected, ends when it observes Loaded; includes three catalog SQL queries worker round trip and poll observation | 5 | 6.20 ms | 2.25 ms | 12.66 ms | release | Three catalog queries (`relations`, `columns`, `foreign_keys`) over localhost + worker event + 1 ms poll |

The catalog is small (test DB plus seeded test tables); the cost is dominated
by round-trip latency and query planning, not UI layout (the tree is built
when `Loaded` is observed). Observation granularity is ~1 ms plus one frame.

## 5. Snapshot frame cost (release + `rune/tooling` CLI)

Command per scene:
`./target/release/rune-boilerplate --snap target/perf-scene-<scene>.png --scene <scene> --settle`,
one run each (N=1 per scene), harvesting the `rune:` output lines. All reported
`frame cpu p99` values are the single captured first frame (the CLI prints
`1 frames`, so p99 equals that frame's CPU time; "over budget 0 of 0 frames
after the first" because no subsequent frames exist).

| Scene | frame cpu p99 | Layout nodes | Glyphs | gpu init | Instances | Limits it |
|---|---|---|---|---|---|---|
| erd | 35.802 ms | 128 | 274 | 13.4 ms | 1199 | Single first headless frame: layout + text shaping + GPU instance upload; largest node count |
| editing | 33.546 ms | 176 | 312 | 13.0 ms | 435 | Same; more nodes/glyphs, fewer instances |
| browsing | 32.499 ms | 170 | 278 | 14.2 ms | 392 | Same; lowest first-frame CPU of the four |
| export-dialog | 33.568 ms | 196 | 361 | 17.9 ms | 502 | Same; more nodes/glyphs and layer/dialog overlay |

All four are above the 16.67 ms 60 fps budget on this single first frame, which
includes one-time headless setup; the runtime reports zero at-rest frames
(the window draws none), so these numbers are not steady-state per-frame cost
and no steady-state frame cost was measured here. Not treated as pathological
or optimized in this unit.

## Method notes and caveats

- **Release CLI needs `rune/tooling` for `--snap`/`--tree`.** Plain
  `cargo build --release` produces a binary where Rune's CLI flags are not
  compiled in; invoking `--snap` tries the native window path and blocks in
  this headless environment. Release startup and snapshot numbers are from
  `cargo build --release --features rune/tooling` and labelled accordingly.
  Release Runtime perf tests ran with the normal release test profile (no
  extra feature) and worked headless.
- **Poll observation quantum.** Perf wait loops call `rt.frame(1/60)` and
  sleep 1 ms per check; state-change timestamps are when the test observed the
  state, so add up to one sleep+frame of observation delay. `click_key`
  measures include one alignment frame, pointer dispatch and three trailing
  frames; the helper time is reported separately.
- **What `execution_ms` measures.** In `src/exec.rs`, `execution_ms` clocks
  `client.query` only: statement `prepare` and `rows_from_pg` mapping happen
  outside it. Mapping was measured with a single-sample probe calling the same
  `model::rows_from_pg` on a separate direct client; it is labelled N=1 and
  approximate, not a second worker run.
- **Memory** numbers are process `VmRSS` deltas from `/proc/self/status`
  around the UI Run click, not heap profiler attribution; allocator retention
  shows up in later runs (steady RSS after warm-up is reported).
- **No head-to-head benchmark.** Scope is measuring our app's own latency and
  frame cost on local Postgres 17 test containers.

## Reproduce

Run from the repo root with the test containers running
(`sh scripts/start-test-db.sh`). Exact commands used:

```sh
# 0. dependencies (already built in this run; start containers first)
sh scripts/start-test-db.sh
cargo build
cargo build --release

# 1-4. release Runtime perf tests (plain release profile)
cargo test --release --no-run
cargo test --release perf_query_to_render -- --ignored --nocapture
cargo test --release perf_catalog_latency -- --ignored --nocapture
cargo test --release perf_large_result -- --ignored --nocapture

# 3 debug split for 100k rows
cargo test perf_large_result -- --ignored --nocapture

# 1/5. release CLI needs the upstream tooling feature for --snap in release
cargo build --release --features rune/tooling

# 1. startup, debug (repeat same loop with ./target/release for release)
for run in $(seq 1 10); do
  start=$(date +%s%N)
  ./target/debug/rune-boilerplate --snap target/perf-startup-debug.png --settle \
    >/tmp/opencode/snap-startup-debug-$run.log 2>&1
  end=$(date +%s%N)
  echo "STARTUP_NS debug $run $((end - start))"
done

# 1. startup, release (after the feature build above)
for run in $(seq 1 10); do
  start=$(date +%s%N)
  ./target/release/rune-boilerplate --snap target/perf-startup-release.png --settle \
    >/tmp/opencode/snap-startup-release-$run.log 2>&1
  end=$(date +%s%N)
  echo "STARTUP_NS release $run $((end - start))"
done

# 5. scene snapshot frame cost, release
for scene in erd editing browsing export-dialog; do
  ./target/release/rune-boilerplate --snap target/perf-scene-$scene.png \
    --scene "$scene" --settle
done

# Verification block (must run in this order)
cargo test
cargo build
./target/debug/rune-boilerplate --snap target/snap.png --settle
./target/debug/rune-boilerplate --snap target/snap.png --scene on --settle
./target/debug/rune-boilerplate --tree target/tree.json --settle
/home/vishal-kashi/.cargo/bin/rune check --pins-only
```

Convert `STARTUP_NS` samples to milliseconds by dividing by `1e6`; medians in
this report are the average of the two middle samples when N is even.