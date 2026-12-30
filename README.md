# Backstage2D

[![Linux](https://github.com/unFocus/Backstage2D/actions/workflows/ci.yml/badge.svg)](https://github.com/unFocus/Backstage2D/actions/workflows/ci.yml)
[![macOS](https://github.com/unFocus/Backstage2D/actions/workflows/macos.yml/badge.svg)](https://github.com/unFocus/Backstage2D/actions/workflows/macos.yml)
[![Windows](https://github.com/unFocus/Backstage2D/actions/workflows/windows.yml/badge.svg)](https://github.com/unFocus/Backstage2D/actions/workflows/windows.yml)

A mostly-2D game engine with a Flash-inspired editor, in Rust on wgpu
([vision](docs/vision.md)). It started as a Flash Pro–style animation tool
and keeps that model's strengths (a stage, reusable animated compositions,
entering one to edit it), modernized:
- Compositions with named, blendable animations.
- Time instead of frames.
- A pure evaluated scene instead of a mutable display list.
- A runtime world of instances named by generational handles.
- A crash-isolated stage process.
- Vector rendering with lyon on wgpu.

Status: pre-alpha. M0–M5 are done. Projects play live in the editor's stage
and in the standalone player. Every edit is an undoable command that survives
stage and editor crashes. The editor has a timeline, Layers, Properties, and
a Library, with editing on the stage itself (selection, marquee, move, scale
and rotate handles, grid snapping). Projects publish to movies that the
player opens. M6 (a playable brick breaker) is under way: the world, clocks,
a fixed `step`, the director, the engine API, and collision are built, and
text, audio, and the finished template come next. See the
[roadmap](docs/roadmap.md), and start with [`docs/`](docs/README.md). The original 2012 AS3 Backstage2D is preserved on
the [`archive`](https://github.com/unFocus/Backstage2D/tree/archive) branch.

## Layout

| Path | Purpose |
|---|---|
| `crates/backstage_core` | Document model (projects, compositions, animations), time, project files, `evaluate`, and the mixer. No GPU or GUI dependencies. |
| `crates/backstage_edit` | Editing a project: commands, undo, and what drags and drawing on the stage do. Only the editor uses it. |
| `crates/backstage_render` | Draws an evaluated scene with wgpu (lyon meshes, gradients, MSAA). |
| `crates/backstage_script` | The game-code language ([ADR 0009](docs/adr/0009-game-code.md)): so far, an early lint of the subset. |
| `crates/backstage_protocol` | Messages and shared-memory frames between stage and tools. |
| `crates/backstage_share` | Textures the stage draws into, for the editor to show without copying them (Linux so far). |
| `crates/backstage_show` | Shows those textures in GTK. |
| `crates/backstage_stage` | Editing engine process: renders the stage and streams frames. (runtime side) |
| `crates/backstage_player` | Standalone player: plays a published movie (or a project folder) in its own window (winit + wgpu). A library too: a game binary is `run_project(game, project)`. |
| `crates/backstage_tools` | Editor GUI (GTK 4 + Relm4). Starts and supervises the stage. (editor side) |
| `crates/backstage_uidriver` | Test-only: drives an app in a headless compositor with real input and takes screenshots. |
| `games/brick_breaker` | The brick breaker's art and tests, and the game as one program. Its code is in its project, `samples/brick_breaker.bs2d`. |
| `samples/` | Sample projects. `bounce.bs2d` is also the file-format snapshot. `brick_breaker.bs2d` is a whole game: a copy of it builds and publishes anywhere. |
| `scripts/check.sh` | Every check CI runs: fmt, clippy, tests, and headless smoke tests. |
| `docs/` | Vision, architecture, decision records, roadmap, dev setup, and testing. |


## Building

See [docs/dev-setup.md](docs/dev-setup.md) for the GTK 4 dev files. On
Windows 11 the player and `brick_breaker` build natively with the MSVC
toolchain (no GTK needed); the editor and stage are Linux and macOS only for
now. See [Windows 11](docs/dev-setup.md#windows-11-player-and-games).

```sh
export PKG_CONFIG=/home/linuxbrew/.linuxbrew/bin/pkgconf   # Homebrew GTK on Bazzite
cargo build --workspace
cargo run -p backstage_tools     # editor; starts backstage_stage itself
cargo run -p backstage_player -- samples/bounce.bs2m   # play a movie (or a project folder) in a window
cargo run -p brick_breaker                             # the brick breaker template
cargo run -p backstage_core --example scene_dump -- samples/bounce.bs2d 0.5s   # print a scene
scripts/check.sh                 # everything CI checks (see docs/testing.md)
```

Editor keys: **Ctrl+N** / **Ctrl+O** / **Ctrl+S** / **Ctrl+Shift+S** /
**Ctrl+W** / **Ctrl+Q** new, open, save, save as, close, and quit;
**Ctrl+Enter** plays the project in the player; **Shift+F12** publishes a
movie, or a game if the project has code; **Ctrl+Z** / **Ctrl+Shift+Z** undo and redo; **Enter** plays or pauses
the timeline; **Escape** cancels a drag or clears the selection; the
**arrow keys** nudge the selection (Shift for 10 px); **Ctrl+'** toggles grid
snapping; **F2** renames the selected layer. Double-click a composition in the
Library (or an instance in Layers) to edit it. See
[dev-setup.md](docs/dev-setup.md#editor-keys) for clicking on the stage.

Player keys: **F11** toggles fullscreen, **Ctrl+Q** quits (`--dev-keys` also
reserves **Space** to pause, **F** for fullscreen, and **Esc** to quit, which
otherwise pass through to the game). `--max-fps N` caps the frame rate (it
otherwise follows the display).

## License

Copyright (c) 2026 Kevin Newman.

Backstage2D uses a split license ([LICENSE](LICENSE),
[ADR 0014](docs/adr/0014-licensing-and-cla.md)):

- **Runtime, templates, samples, test tooling, scripts, and docs**
  (`backstage_core`, `backstage_edit`, `backstage_render`, `backstage_audio`,
  `backstage_player`, `backstage_web`, `backstage_script`,
  `backstage_protocol`, `backstage_uidriver`, `games/`, `samples/`):
  dual-licensed under **MIT OR Apache-2.0** ([LICENSE-MIT](LICENSE-MIT),
  [LICENSE-APACHE](LICENSE-APACHE)). No CLA required.
- **Visual editor** (`backstage_tools`, `backstage_stage`, `backstage_svg`,
  `backstage_share`, `backstage_show`):
  licensed under **GPL-3.0-only** ([LICENSE-GPL-3.0](LICENSE-GPL-3.0)).
  Contributions to these crates require signing [CLA.md](CLA.md) (checked
  automatically on PRs only when editor crates are modified).

**Your games and art are 100% yours.** Using the GPL-licensed editor does not
place your projects, `.bs2m` movies, assets, or compiled games under the GPL,
and there are no royalties. See [CONTRIBUTING.md](CONTRIBUTING.md) for
contribution details.
