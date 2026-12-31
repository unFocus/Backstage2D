# Backstage2D — working notes for coding agents

A mostly-2D game engine with a Flash-inspired editor, in Rust (it started
as a Flash Pro–style animation tool; see `docs/vision.md`). Read
`docs/roadmap.md` for where things stand, `docs/releases.md` for what each
release up to 1.0.0 claims and proves, `docs/specs/` for what a
capability should do, and the ADRs in `docs/adr/` before
changing anything architectural.
`docs/README.md` sums up each ADR in a few lines; start there to find the
one you need. ADRs 0010, 0011, and 0013 are still proposed.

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
- **Adding or bumping a crate that needs system libraries or tools, or moving
  to a new Fedora release:** update CI, the docs, and the bundles in the same PR.
  The places are in `docs/dev-setup.md#keeping-system-packages-and-ci-in-sync`.

## Commands
```sh
scripts/check.sh                                   # everything CI runs; must pass before committing
scripts/check.sh lint|test|smoke                   # one part of it (CI runs the three in parallel)
scripts/check.sh random                            # the random tests with many more cases (about 10 minutes; CI runs it weekly)
cargo run -p backstage_tools [-- project.bs2d]     # editor (builds, then starts, backstage_stage and backstage_player)
cargo run -p backstage_player -- samples/bounce.bs2m      # a movie, or a project folder
```
The rest are in `docs/commands.md`: samples, recording and replaying play, web and
Windows bundles, proofs, fuzzing, benchmarks, and re-blessing goldens,
samples, and replays (`BACKSTAGE_BLESS=1`; look first).
- `BACKSTAGE_WGPU_FALLBACK=1` forces the software renderer (lavapipe on Linux,
  DX12 WARP on Windows); macOS ignores it because Metal has no software
  adapter. `BACKSTAGE_AUDIO=off`
  keeps the player silent; `scripts/check.sh` and the smoke tests set it.
- On Linux and Windows the editor shows the stage's textures without copying
  them (ADR 0002), except when GTK draws with Cairo (on Windows, with anything
  but Vulkan). `BACKSTAGE_FRAMES=copied` forces copying. On macOS, IOSurface
  sharing is opt-in with `BACKSTAGE_FRAMES=shared` until Mach-port handoff
  replaces `kIOSurfaceIsGlobal`. The log says which it does.
- **Editor behaviour and keys** (File menu, shortcuts, clicking on the
  stage, the player's keys): `docs/dev-setup.md`. Panels:
  `docs/specs/editor-panels.md`. The stage protocol (`Transport`,
  `Selection`, `Tool`, `Points`, `Paint`, `DrawMode`, `Pen`, `Zoom`, `Pointer`, `DoubleClick`, `Menu`, `Listen`, `Picked`, `Enter`, `AddText`, `EditText`, `Framing`, `Cursor`, `Notice`, `Sync`, `ShareFrames`, `Shared`, `Release`, `ShareD3d12`, `SharedD3d12`, `ShareIoSurface`, `SharedIoSurface`, `IoSurfaceOpened`, gesture commits):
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
- Only `backstage_protocol`, `backstage_share` and `backstage_show` (textures
  shared between processes: only the stage links the first, and only the editor
  the second), and `backstage_uidriver` may use `unsafe`. Every other crate, games included, has `#![forbid(unsafe_code)]` in its `lib.rs`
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
  (`backstage_tools`, `backstage_stage`, `backstage_svg`, `backstage_share`,
  `backstage_show`) are `GPL-3.0-only`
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
- **Before changing a game,** `samples/brick_breaker.bs2d`, or a `Cx` method,
  read `games/AGENTS.md`.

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
  `PROTOCOL_VERSION` (now 35) with them.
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

## Editor panels
Read `crates/backstage_tools/AGENTS.md` before changing the editor's panels:
their roles, pure models, and how they submit edits.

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
  "small follow-up" you notice but don't fix now goes in
  `docs/roadmap.md` in the same commit, under the "Loose ends" of the release
  that should fix it (or "Later"), saying where it is and what done looks
  like. Delete the entry in the commit that fixes it. Mention it to the user
  too, but the roadmap is the record.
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
