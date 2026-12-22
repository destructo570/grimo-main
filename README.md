# rune-boilerplate

A [Rune](https://github.com/anomalyco/rune) desktop app boilerplate, scaffolded with `rune new` and mirroring the framework's [`examples/hello`](https://github.com/anomalyco/rune/tree/dev/examples/hello): one piece of state, a view of it, and a spring-animated switch.

## Prerequisites

- Rust 1.99.1 — pinned by `rust-toolchain.toml` (rustup installs it automatically)
- Linux: `libxkbcommon0`, `libwayland-client0`, Mesa Vulkan drivers (headless `--snap` runs need no display server)

## Develop

```sh
rune dev      # hot-patching dev loop (function-body edits patch live)
rune bundle   # distributable desktop package
```

Edit `src/view.rs` to see live updates. Struct/state or signature changes automatically trigger a rebuild and relaunch.

## Verify

```sh
rune check                                  # Rune pin + cargo check
cargo test                                  # headless spring test
cargo run -- --snap preview.png --scene on  # render headlessly, no window
```

## Headless tooling

Debug builds include Rune's headless CLI — render, inspect, and drive the app without a display:

```sh
./target/debug/rune-boilerplate --snap out.png --scene on --settle   # settled PNG
./target/debug/rune-boilerplate --tree tree.json                     # element + a11y tree
./target/debug/rune-boilerplate --list-scenes
```

## Design system

UI is built from [`rune-kit`](https://github.com/anomalyco/rune/tree/dev/crates/rune-kit) — ~70 themable components (Button, Switch, Select, Dialog, Table, Tree, Markdown, DiffView, app shell…) — on the OpenCode theme: `rune_theme_opencode::kit(dark)` returns the token `Kit` every component reads. Try every component live at [anoma.ly/rune/components](https://anoma.ly/rune/components/).

## Layout

- `src/main.rs` — app entry: `State`, `AppSpec`, scenes, headless test
- `src/view.rs` — the view function, built from kit components (live-patchable under `rune dev`)
- `rune.toml` — `rune dev` patch paths and bin
- `Cargo.toml` — `rune` + `rune-kit` + `rune-theme-opencode` pinned by git rev; `hot` feature for `rune dev`

## Rune pin

Pinned to Rune `dev` revision `ff611433f2dd` (`dev` is never rewritten). This rev needs no `[patch.crates-io]` entries. To bump: update the `rune` rev (and any patch entries a newer rev requires, keeping the same URL and rev), then run `rune check --pins-only`.
