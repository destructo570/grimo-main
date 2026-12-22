# Architecture

`rune-boilerplate` is one Rust binary crate on pinned git dependencies from `anomalyco/rune`. Everything below the app is upstream: a git pin has no local copy to edit, so a framework or component bug is filed on `anomalyco/rune`, never patched here.

## 1. Dependency stack (top = this repo)

| Layer | What | Source |
|---|---|---|
| App | `State`, `AppSpec`, scenes, tests, view | `src/main.rs`, `src/view.rs` — this repo |
| Design system | ~70 themable components, facade over `rune-kit-core` | `rune-kit` (git pin) |
| Theme | OpenCode light/dark tokens, fonts, icons, mapped to a `Kit` | `rune-theme-opencode` (git pin) |
| Framework | views, layout, springs, GPU renderer, text, headless CLI | `rune` (git pin) |
| Foundation | `rune-core`, `rune-motion`, `rune-gpu`, `rune-text`, … | pulled in by `rune` |

All three pins live in `Cargo.toml` on one URL and one rev (`ff611433`). Bump them together, regenerate `Cargo.lock`, then `rune check --pins-only`.

## 2. Which file do I touch?

| Adding or changing… | Touch |
|---|---|
| UI: widgets, layout, app chrome | `src/view.rs` — kit builders reading tokens from `k`; raw `el()`/`col()` only for custom pieces |
| App state, scenes, window size, entry point | `src/main.rs` |
| Headless interaction test | `#[cfg(test)] mod tests` in `src/main.rs` (`Runtime::new` → `frame` → `pointer_down`/`pointer_up` → assert) |
| Dev-loop patch paths, bin name | `rune.toml` |
| Dependency revs | `Cargo.toml` |
| Toolchain | `rust-toolchain.toml` |
| Component behaviour, theme tokens, renderer | upstream — issue on `anomalyco/rune`, never a local patch |

## 3. The view pattern

`view(s: &State, cx: &mut Cx<State>) -> El`:

- `let k = rune_theme_opencode::kit(cx.system_dark());` — components read semantic tokens from the `Kit` (`Palette`, `Elevation`, `Type`, `Radius`, `Motion`, `Glyphs`, `Metrics`). No hardcoded hex colors in app code.
- Non-overlay builders end in `.build(&k)` and return an element. Overlay builders (Select, Menu, Popover, …) take `.build(k, &mut layer)` and the view returns `rune_kit::root(body, layer)` so overlays mount above the body.
- Every interactive element gets `.key("...")` — headless `--tree` and `Runtime::find` address elements by key. Icon-only controls also need `.label(..)` or `.help(..)`.
- Every user-visible state worth screenshotting gets a scene in `AppSpec::scenes`.

## 4. Verification model

No display server needed. Debug builds embed Rune's headless CLI:

| Check | Command |
|---|---|
| Interaction | `cargo test` |
| Visual | `./target/debug/rune-boilerplate --snap out.png [--scene <id>] [--settle]` |
| Structure and a11y | `./target/debug/rune-boilerplate --tree tree.json` — roles, labels, rects |
| Scripted input | `--script file.json` — timestamped tap/type/key steps on a virtual clock |
| Pins | `rune check --pins-only` |

Done means: tests pass, the snapshot renders, and the tree shows a role and an accessible name on every focusable element.

## 5. Conventions (review-enforced)

- Any behaviour with modes or phases becomes an explicit state machine: one `enum State` whose variants carry only valid data, one `step(&mut State, Event) -> Effects`. Never state encoded in combinations of `bool`s and flags.
- Comments only where code cannot say it; prefer a check, a token, or an API that makes the comment unnecessary.
