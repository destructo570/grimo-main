# AGENTS.md — rune-boilerplate

Rune desktop app boilerplate: `rune`, `rune-kit`, and `rune-theme-opencode`, all pinned to git rev `ff611433`. Rust 1.99.1 via `rust-toolchain.toml`. UI is built from `rune-kit` components on the OpenCode theme. See `ARCHITECTURE.md` for the dependency stack, the which-file-do-I-touch table, and the view pattern.

## Verification (run before every commit)

Every command below has been run and works. Run them in order:

```sh
cargo test                                                       # headless interaction tests, no window
cargo build
./target/debug/rune-boilerplate --snap target/snap.png --settle                # default state
./target/debug/rune-boilerplate --snap target/snap.png --scene on --settle     # named scene
./target/debug/rune-boilerplate --tree target/tree.json --settle               # roles + labels
rune check --pins-only                                           # after any dependency change
```

Done means: tests pass, both snapshots render, and the tree shows every focusable element with both a role and an accessible name.

## Upstream boundary

`rune`, `rune-kit`, and `rune-theme-opencode` are git pins — no local copies exist to edit. A framework or component bug is filed on `anomalyco/rune`, never patched here. App code never hardcodes what a token or kit builder already provides.

## Model orchestration

- **Plan on `opencode-go/glm-5.3`.** The main session plans every change before any code is written: what to build, which files it touches (see `ARCHITECTURE.md` §2), the exact APIs and builders to use, and the done criterion from the Verification block below.
- **Implement on subagents pinned to `opencode/deepseek-v4.1-flash-free`, and nothing else.** Every unit of implementation work goes to a subagent dispatched with that model. Each dispatch is self-contained and detailed — a subagent session starts fresh, with none of this session's context — and carries: the plan, the files to touch, the exact builder and API names with signatures, the repo conventions that apply, and the done criterion. That model's context window is ~200K, so size every unit to fit it: one file or one cohesive function cluster per dispatch, only the excerpts the unit needs (never whole unrelated files or the full plan), and larger changes split across sequential dispatches that each build on the last one's commit.
- **Review and test on `opencode-go/glm-5.3` again.** When the subagents finish, the main session reviews the generated diff against the plan and the conventions above, runs the full Verification block, and commits only after it passes.

## Conventions (judgment calls — the conversion queue)

- Build standard controls from `rune-kit` components; use raw `el()`/`col()` only for custom pieces.
- Give every interactive element a `.key("...")` and an accessible name (`.label(..)` or `.help(..)`).
- Add a scene to `AppSpec::scenes` for every user-visible state worth screenshotting.
- Conversion queue: empty. The accessible-target audit landed as `accessibility_audit_passes_in_every_scene` (runs inside `cargo test`, all scenes, WCAG 2.2 AA rules via `Runtime::a11y_audit`).

## Corrections become checks

When the same review correction repeats, convert it into a lint rule, test, API constraint, or architecture change first. Add prose here only when no check can express it. The Conventions list above is the conversion queue: entries leave it as checks land.
