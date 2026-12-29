# Backstage2D — working notes for coding agents

A mostly-2D game engine with a Flash-inspired editor, in Rust (it started
as a Flash Pro–style animation tool; see `docs/vision.md`). Read
`docs/roadmap.md` for where things stand, `docs/specs/` for what a
capability should do, and the ADRs in `docs/adr/` before
changing anything architectural.
- ADR 0001: GTK 4 + Relm4.
- ADR 0002: the stage and tools process split.
- ADR 0003: the document model, the evaluated scene, and time.
- ADR 0004: edit commands, the document log, and document authority.
- ADR 0005: edit state (selection, playhead) lives in the editor; the
  stage mirrors it.
- ADR 0006: on-stage drags are stage gestures. They preview on a copy, and
  the stage commits one command. Animated properties get keys at the
  playhead, and so do edits in Properties. The Points tool's drags work the same way; the points selected
  are stage state (its 2026-12-22 addendum).
- ADR 0007: published movies (`.bs2m`) are deflated RON in a versioned
  container, without editor-only data. Revisit before shipping output.
- ADR 0008: a 2D game engine: compositions are templates; a world of
  instances named by generational handles; `step` on a fixed tick,
  `evaluate` pure; a director of scenes; controllers; code parity; named
  clocks; four genre templates.
- ADR 0009: game code is Rust compiled by rustc. Our template games keep to
  a value-semantics subset (borrows only as parameters, no lifetimes,
  handles for sharing); people's projects are regular Rust, with no subset
  imposed. Whether to interpret it in development is undecided. A project
  with code is a Rust project: `Cargo.toml` in its folder, code in `src/`.
  Play builds and runs it, asking once per folder (its 2026-12-27 addendum).
- ADR 0010 (proposed): render policies (live vector, cached, baked, bitmap),
  render layers, named channels and channel layers, materials, lighting and a
  final remapping pass, and text.
- ADR 0011 (proposed): art with relief: draw flat, sculpt depth as a height
  field, paint materials; no 3D models. Its editing
  decisions (2026-12-10 and 2026-12-18: separate shapes combined on request,
  paths in groups as storage, channel layers) steer the editor work.
- ADR 0012: audio. WAV, Opus, and Vorbis files; synths (sound as math)
  baked at load; sequences whose tempo follows a clock. Sounds are named
  project data; `step` emits one-shots as events, and music is world state.
  Our own mixer on cpal, in the player only.
- ADR 0013 (proposed): the authoring graph is compiled at publish into a
  runtime graph: identity opt-in, static subtrees fold, features expand.
  Games never get renderer APIs for performance.
- ADR 0014: split licensing (`MIT OR Apache-2.0` for runtime crates, games,
  samples, and test tooling; `GPL-3.0-only` for editor crates
  `backstage_tools`, `backstage_stage`, `backstage_svg`) and a path-scoped
  inbound CLA (Harmony's HA-CLA-I, verbatim) for editor contributions only.

## Environment
- **Dev host:** Bazzite (immutable Fedora 45), KDE on Wayland, AMD RX 6800.
  macOS (Apple Silicon / Metal) is also supported via Homebrew (`gtk4`,
  `pkgconf`; no `alsa-lib` needed, since cpal uses Core Audio).
  The runtime crates also target **WebGPU** (`rustup target add
  wasm32-unknown-unknown`; `scripts/check.sh` lints it when installed, CI
  always).
  **Windows 11** builds the whole workspace with MSVC; only the editor needs
  GTK (built with `gvsbuild`). See `docs/dev-setup.md#windows-11`.
  `scripts/check.sh` is Bash-only.
- **Audio build deps:** `alsa-lib` on Linux (headers for cpal; the binary
  loads the system's libasound). Ogg, Opus, and Vorbis decoding is safe, pure Rust
  (Symphonia's crates and `symphonia-opus`), so no `cmake` or C `libopus` is needed.
- **Installing system libraries:** use **Homebrew or ujust**, never
  distrobox, toolbox, or `rpm-ostree`. Check what's available with
  `brew info` / `ujust --list` rather than assuming.
- **Building the GTK crate:** export
  `PKG_CONFIG=/home/linuxbrew/.linuxbrew/bin/pkgconf` first (the system
  pkg-config can't see brew's GTK). `scripts/check.sh` does this for you.
- GTK is built against brew's headers but runs on the system's library (both
  4.24 now; either can move first).
  Keep gtk4-rs's `v4_14` feature; don't raise it without revisiting
  `docs/dev-setup.md`.
- **Keeping system packages & CI in sync:** when adding or bumping a crate that
  needs system libraries or external tools, or moving to a new Fedora release,
  update all matching places in the same PR (`dependency_boundaries.rs` checks
  the Fedora release, `gvsbuild` version, `wasm-bindgen` CLI version, and the
  `wasm32` crate list automatically):
  - **Linux CI packages & Fedora release:** `.github/ci-container/install.sh`
    and `.github/ci-container/Dockerfile` (`ci.yml` hash-tags and rebuilds the
    GHCR image automatically when either file or `rust-toolchain.toml` changes,
    and derives its `rust-cache` key from `FROM fedora:<N>`).
  - **Local dev setup:** `docs/dev-setup.md` (Homebrew formulas on Linux/macOS,
    `gvsbuild` version on Windows, `wasm-bindgen-cli` version) and `AGENTS.md`.
  - **macOS & Windows CI / bundling:** `.github/workflows/macos.yml`,
    `.github/workflows/windows.yml` (`gvsbuild==...` and `GTK_CACHE_KEY`), and
    `scripts/bundle-windows.ps1`.

## Commands
```sh
scripts/check.sh                                   # everything CI runs; must pass before committing
scripts/check.sh lint|test|smoke                   # one part of it (CI runs the three in parallel)
scripts/check.sh random                            # the random tests with many more cases (about 10 minutes; CI runs it weekly)
scripts/kani.sh [--install]                        # prove the time and rate maths for every input (about a minute; CI runs it weekly; needs Kani)
scripts/fuzz.sh [target] [seconds]                 # fuzz the loaders (about 30 minutes; CI runs it weekly; needs cargo-fuzz)
cargo run -p backstage_tools [-- project.bs2d]     # editor (builds, then starts, backstage_stage and backstage_player)
cargo run -p backstage_player -- samples/bounce.bs2m      # a movie, or a project folder
cargo run -p backstage_player -- samples/scenes.bs2d --input-log   # the director: Enter or click starts; back after 10 s
cargo run -p backstage_player -- samples/lit.bs2d          # lighting: glowing balls, relief, bloom, glass panes (also opens in the editor)
cargo run -p backstage_player -- samples/remade.bs2d       # the game's paddle and stone brick, remade in the editor
scripts/build-web.sh player [out-dir] [--movie samples/bounce.bs2m]  # generic .bs2m WebGPU web player bundle
scripts/build-web.sh game brick_breaker [out-dir]                    # static WebGPU web bundle for a Rust game crate
powershell -ExecutionPolicy Bypass -File scripts/bundle-windows.ps1  # Windows x64 editor + stage + player bundle (target/windows/editor)
(cd samples/brick_breaker.bs2d && cargo run)              # the brick breaker as a project with code (its own workspace; also Play in the editor)
cargo run -p brick_breaker                                # the M6 template game (arrows or pointer; Enter/Up launches)
BACKSTAGE_BLESS=1 cargo test -p brick_breaker checked_in  # rewrite samples/brick_breaker.bs2d from its code
cargo run -p brick_breaker -- --record out.ron             # record play as an input log (also --replay in.ron)
cargo run -p brick_breaker --example autopilot -- clear games/brick_breaker/tests/replays/clear.ron   # or lose
BACKSTAGE_BLESS=1 cargo test -p brick_breaker --test replay --test replay_frames   # re-bless replay expectations and frames (look first)
cargo run -p backstage_core --example scene_dump -- samples/bounce.bs2d 0.5s [--crossfade squash@1s/0.2s]
BACKSTAGE_BLESS=1 cargo test -p backstage_render --test golden        # re-bless golden images
BACKSTAGE_BLESS=1 cargo test -p backstage_svg --test render brick_golden   # re-bless the SVG import golden (BACKSTAGE_SVG_KEEP=1 keeps ours and resvg's images)
BACKSTAGE_BLESS=1 cargo test -p backstage_core sample_matches        # re-bless the sample projects and movie
BACKSTAGE_BLESS=1 cargo test -p backstage_audio --test golden         # re-bless golden audio (listen first)
OPUS_TESTVECTORS_DIR=<unpacked RFC 8251 vectors> cargo test -p backstage_audio --lib rfc8251 -- --ignored   # Opus conformance (CI runs it)
cargo test -p backstage_stage --test stage_protocol -- --ignored --nocapture latency
cargo run --release -p backstage_core --example world_bench -- 500   # evaluate over ~1,500 world instances
cargo run --release -p backstage_render --example lit_vectors    # ADR 0010's experiment; also --shot out.png, --bench N
cargo run --release -p backstage_render --example lit_vectors -- --scene character    # with a matching normal map; also --export-normals out.png, --normals in.png
# lit_vectors keys: I stats overlay (FPS, CPU/GPU ms per pass, memory), P vsync; --low-power picks the integrated GPU
```
- `BACKSTAGE_WGPU_FALLBACK=1` forces the software renderer (lavapipe on Linux,
  DX12 WARP on Windows); macOS ignores it because Metal has no software
  adapter. `BACKSTAGE_AUDIO=off`
  keeps the player silent; `scripts/check.sh` and the smoke tests set it.
- **Editor behaviour and keys** (File menu, shortcuts, clicking on the
  stage, the player's keys): `docs/dev-setup.md`. Panels:
  `docs/specs/editor-panels.md`. The stage protocol (`Transport`,
  `Selection`, `Tool`, `Points`, `Paint`, `DrawMode`, `Pen`, `Zoom`, `Pointer`, `DoubleClick`, `Menu`, `Picked`, `Enter`, `Framing`, `Cursor`, `Notice`, `Sync`, gesture commits):
  ADRs 0002, 0005, and 0006.

## Architecture rules (enforced by `dependency_boundaries.rs`)
- `backstage_core` is pure data and logic. No GPU, GUI, windowing, or lyon.
- `backstage_edit` (commands, undo, on-stage edits) is as pure, and only the
  editor links it (protocol, stage, tools): never core, the player, the
  renderer, or a game, except as a dev-dependency for tests.
- The tools crate (GTK) never links wgpu, lyon, the renderer, or the script
  crate. It talks to the stage only through `backstage_protocol`.
- Runtime crates (core, edit, protocol, render, script, stage, player) never
  depend on the tools crate, GTK, or Relm4.
- Only the editor links `backstage_svg` (SVG import, on usvg); runtime
  crates never do.
- Nothing depends on `backstage_uidriver`, the test-only input and
  screenshot tool. Tests start it as a binary.
- Only `backstage_protocol` and `backstage_uidriver` may use `unsafe`. Every
  other crate, games included, has `#![forbid(unsafe_code)]` in its `lib.rs`
  and `main.rs`; a new crate needs it too.
- The renderer draws `evaluate`'s `Scene`. It never samples animations
  itself.
- Platforms are Wayland, macOS, Windows 11, and WebGPU (`wasm32-unknown-unknown`,
  player/runtime only — no WebGL2 fallback). No X11 (winit is built
  Wayland-only). No GPL or AGPL dependencies in any crate, the GPL editor
  included: the editor's CLA lets it be licensed commercially too (ADR 0014),
  which one GPL dependency would rule out. LGPL and MPL are fine (statically
  linked LGPL code must stay relinkable by users).
- **Linux and macOS conventions are canonical; Windows adapts at its
  edges.** Anything written to disk or the wire (project files, movies,
  asset paths, logs) uses the Linux/macOS form: `/` separators, LF line
  endings. Windows code converts on the way in and out, so a project saved
  on Windows is byte-for-byte what Linux would save. Supporting Windows is
  the Windows port's job: don't complicate Linux or macOS code for it.
- **Split licensing (ADR 0014):** runtime crates, template games, samples,
  and `backstage_uidriver` are `MIT OR Apache-2.0`; editor crates
  (`backstage_tools`, `backstage_stage`, `backstage_svg`) are `GPL-3.0-only`
  (with [CLA.md](CLA.md) for editor contributions). Every crate still has
  `publish = false` for now. `dependency_boundaries.rs` verifies each
  crate's license, that no permissive crate depends on a GPL crate, that no
  crate depends on a third-party GPL crate, and that `LICENSE` and the CLA
  workflow name the same editor crates. A new editor crate goes in all of
  them.

## Game runtime conventions (ADRs 0008, 0009)
What the runtime does is in the specs: [game runtime](docs/specs/game-runtime.md)
(the world, clocks, input, `Game` and `Cx`, the camera, replays),
[audio](docs/specs/audio.md), [compositions and animation](docs/specs/compositions-and-animation.md),
[materials and lighting](docs/specs/materials-and-lighting.md), and
[publishing](docs/specs/publishing.md). The rules:
- **Code parity:** anything the editor can author must be reachable through
  the engine API. Spawning is not special: loading a scene spawns its
  authored tree the same way game code does.
- **Game code holds handles, never references.** In game code, `&`/`&mut`
  appear only as function parameters; no lifetimes, `Rc`, `RefCell`, or
  `unsafe`.
- **Determinism:** same project, inputs, and tick give the same world.
  `step` mutates the world; `evaluate` stays pure. Lighting and sound never
  change `step`.
- **Clocks accumulate in `step`** (`World::advance`). Instances, mixer
  layers, and fades read their clock, never global time. Rates are exact
  rationals (`Rate`) in integer flicks. Code that moves things on a clock
  moves them by `cx.clock_dt(name)`, not `cx.dt()`.
- **The world moves in whole ticks** of `settings.tick_rate`. The player's
  `Ticker` turns real time into ticks (at most 8 a frame) and draws
  `world.looking_ahead(..)` between them. Never advance a live world by
  frame time.
- **Input is one `InputFrame` per tick**, read through the project's named
  actions.
- **Collision** (`backstage_core::collide`): resolve motion by sweeping,
  moving to the hit, and sweeping the rest, a bounded number of times a
  tick, never by substeps. Keep it to `+ - * /` and `sqrt`.
- **Games live in `games/`**, one crate each: a library (code and a project
  built in code) plus a binary calling `backstage_player::run_project`
  (`run_web` on `wasm32`). Nothing depends on a game. Their tests run
  `backstage_script::subset` over `src/`, so game code keeps to the subset.
  The brick breaker's code is in `samples/brick_breaker.bs2d/src/`, the only
  copy, since that's a complete project that builds from a copy anywhere: it
  depends on nothing else here, and is a workspace of its own, and names
  the engine by GitHub's `main` (`.cargo/config.toml` patches in this
  checkout's). `games/brick_breaker` draws its
  art and holds its tests.
- `games/starter` isn't a template: it's the code File → Add Game Code copies
  into a project (`backstage_tools/src/starter.rs`), kept as a crate so it's
  compiled and tested. Everything in its `src/` ends up in people's games, and
  `guide.md` as their `AGENTS.md`: a new or changed `Cx` method goes in it
  (`tests/guide.rs` checks, and holds its examples).
- Templates are original games in each genre (our own names, art, and
  levels), not copies of existing games.

## Model conventions (ADR 0003)
- **Time is `Time` in flicks, never frames.** A 2 s tween takes 2 s at any
  frame rate. Snapping grids are editing aids only.
- **Files are canonical RON:**
  - time strings like `"0.5s"` or `"1/60s"`
  - colors like `"#rrggbb"`
  - angles in degrees; y is down
  - IDs like `node_0000002x12401`

  A format change shows up as a diff of `samples/bounce.bs2d/`. Bump
  `FORMAT_VERSION` (now 2) if old files would break, and keep the old
  format loading: `samples/compat/` holds format 1 files that must still
  load as today's sample.
- **There is no `Project.root`** (ADR 0008): `project.director` is a
  `Graph<Scene>`, and `project.home()` (the start scene's composition) is
  what the editor opens.
- **Movies** (`backstage_core::movie`, ADR 0007): changes show up in the
  movie snapshot. Bump `MOVIE_VERSION` (now 2) if old readers would break;
  old movies must keep loading (`samples/bounce.bs2m`, and the version 1
  container in `samples/compat/bounce-movie-v1.bs2m`).
- **Asset files** (fonts, bitmaps, sounds) travel beside the project as
  `AssetFiles` (bytes by `AssetId`), never inside `Project`: in project
  folders (`load_asset_files`/`save_asset_files`, relative paths inside the
  folder), after the payload in movies, in `ToStage::Load`, in the
  renderer's `Frame.assets`, and in the editor's `WorkingCopy`.
- Protocol changes show up in the insta wire snapshot. Bump
  `PROTOCOL_VERSION` (now 27) with them.
- Core types never go through postcard directly: they skip default fields,
  which postcard can't read back. In protocol messages, document data uses
  `#[serde(with = "ron_text")]` or a `Snapshot` (the project's files).
- `evaluate` must stay pure and deterministic. An empty `World` is valid:
  an `Instance` node with no live instance bound plays its defaults, so the
  editor passes a root-only world (`At::state`) and never rebuilds one.
- Runtime identity is a `world::Handle` (generational); `DrawItem.top` is
  the evaluated composition's node an item sits under (what picking uses).

## Editing conventions (ADR 0004)
- **Every edit is an `Entry`** (`Do(Command)`, `Undo`, `Redo`) that the
  stage commits. The editor never changes its `WorkingCopy` directly; it
  submits and applies only `Committed` entries.
- **Asset bytes never go in commands** (ADR 0004, section 6). `AddAsset`
  declares one; its bytes go first with `WorkingCopy::put_assets` (kept
  for recovery, then `ToStage::PutAssets`). An asset ID always names the
  same bytes.
- **Commands never generate IDs.** The caller picks them, so replay is
  deterministic.
- **A new command needs:** an exact inverse (the round-trip tests compare
  whole projects), lookups before any change, and a case in the
  random-edit proptest picker (`backstage_edit/src/test_util.rs`).

## Editor panels (M3; roles in `docs/specs/editor-panels.md`)
- The timeline holds the outliner (`layers.rs`, a child component of
  `timeline.rs`); there's no Layers panel. The Library lists production
  items (compositions, materials, bitmaps, fonts, sounds), and Imports
  (`imports.rs`) the files behind them. Put new UI in one of these roles
  before adding a panel.
- Each panel is a relm4 component in `backstage_tools` with a **pure model
  built from the project** (unit-tested without GTK) and a thin GTK part.
  The app rebuilds every model in `refresh_panels()` after each commit,
  selection change, or document swap.
- Panel edits go through pure helpers that return `Option<Entry>`, with
  `None` when nothing would change, so refreshing widgets never submits an
  edit (`properties::settings_edit`, `layers::flags_edit`, …).
- Panels work on the **edited composition** (the end of the breadcrumb,
  `App::edited()`), never on `project.home()` directly.

## How we work
- **Prefer adding a capability** (a format, an option) to making authors
  convert around its absence, and put what costs a shipped game size or
  dependencies behind a Cargo feature it can compile out (`docs/vision.md`).
- **Plan each step first** (plan mode, where your tool has one), get
  approval, then build. Small fixes don't need a plan. Keep steps small:
  roughly one roadmap bullet each.
- **Every change comes with tests in the right tier** (see
  `docs/testing.md`). Temporarily break the code once to prove a new
  regression test fails.
- **Look at rendered output before blessing goldens.** Visual review has
  caught a real bug that the passing tests would otherwise have locked in.
- **Keep docs current in the same commit:**
  - Check off roadmap items.
  - Update the spec in `docs/specs/` whose behaviour changed (statuses,
    the effects catalogue, review items). Specs say what a capability
    does; ADRs say why. See `docs/specs/README.md`.
  - Record decisions in an ADR.
  - Update `docs/testing.md` and `docs/dev-setup.md` when tests or setup
    change.
- **Never leave a follow-up only in chat.** A gap, shortcut, or
  "small follow-up" you notice but don't fix now goes under "Loose ends"
  in `docs/roadmap.md` in the same commit, saying where it is and what
  done looks like. Delete the entry in the commit that fixes it. Mention
  it to the user too, but the roadmap is the record.
  Steps of the verification plan stay in `docs/verification.md`.
- **Every change reaches `main` through a pull request**, small fixes and
  docs included. Branch from an up-to-date `main`, and keep each PR to one
  change. Say in the PR what changed and how it was checked. The user
  merges, or tells you to; being asked to build something isn't that.
- **Choose how to merge by judgement**, for the history someone will want to
  read later. By default, rebase onto `main` into a logical set of commits
  and fast-forward. Squash when the PR is really one change, with
  GitHub's squash and merge (`gh pr merge --squash`), never by squashing
  locally and force-pushing. Use a merge commit when you'd want to revert the
  PR's commits as a set. How, and what to watch for: `CONTRIBUTING.md#merging`.
- **CI must pass before a merge.** Linux (`.github/workflows/ci.yml`, Fedora
  45 container) runs `scripts/check.sh`, and macOS and Windows CI run on the
  same changes; docs-only changes skip all three (`docs/testing.md#ci`).
  Watch them with `gh pr checks --watch`, and fix failures on the branch.
  **macOS is the exception** (decided 2026-12-22): GitHub is often short of
  macOS runners, and cancels a job that waited 15 minutes with no steps run.
  Don't wait for those or keep re-running them; merge without macOS, say so
  in the PR, and fix what it would have caught later. A macOS job that ran
  and failed is still worth reading.
- **Read the review comments before a merge.** Copilot reviews PRs on its own,
  a few minutes after they open, and `gh pr checks` doesn't show it:
  `gh api repos/unFocus/Backstage2D/pulls/<N>/comments`. Check each one
  against the code (#101's was a real bug, found after the merge).
- **To check interactive states (hover, clicks, drags), use a headless
  session:** `cage -- backstage_uidriver --script s.txt -- backstage_tools`.
  The script can move, click (with modifiers), press keys, and take
  screenshots, which you then read. See "Headless sessions" in
  `docs/testing.md`. It never touches the user's desktop.
- **When checking the GUI on the desktop,** run it with `setsid`,
  screenshot with `spectacle -b -n -a -o <file>`, and clean up afterwards.
  You can't click there.
- **Headless UI runs** use `cage` with `WLR_BACKENDS=headless`.

## Gotchas
- Linux truncates process names to 15 characters:
  `pgrep -x backstage_player` never matches. Use `pkill -f <full path>`.
  But a `-f` pattern also matches the shell running it when its own command
  line contains the pattern. Kill by PID, matching the end of the line
  (`ps -eo pid,args | awk '/[b]ackstage_tools$/ {print $1}'`), and keep the
  plain binary path out of that same command (no relaunch in it).
- wgpu's `vertex_attr_array!` packs attributes back to back, so padding in
  instance structs must come last. `item_attributes_match_the_struct_layout`
  guards this.
- wgpu 30 API changes:
  - `queue.present(texture)`
  - `get_current_texture()` returns a `CurrentSurfaceTexture` enum
  - `request_adapter` returns a `Result`
  - `VertexState.buffers` holds `Option`s
- `input::Key` (a physical key) isn't re-exported from `backstage_core`:
  `animation::Key` is a keyframe.
- Use `relm4::gtk` rather than depending on gtk4 separately under another
  name, so the versions stay unified.
- The editor's UI smoke tests check some results after fixed waits, and run at
  the same time, so a test that compiles much goes in a file of its own
  (`backstage_tools/tests/smoke.rs`): cargo runs test files one by one.
- Cargo builds only the package it's asked for, so `backstage_stage` and
  `backstage_player` beside the editor can be stale. When cargo starts the
  editor (`CARGO` set), `cli::companions` builds both first, with the
  editor's profile; the tests' `stage_binary()` does the same. A stage that
  exits before connecting (one from an older protocol rejects its
  arguments) is reported at once with its stderr and a rebuild hint.
