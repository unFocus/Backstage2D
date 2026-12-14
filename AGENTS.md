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
  playhead.
- ADR 0007: published movies (`.bs2m`) are deflated RON in a versioned
  container, without editor-only data. Revisit before shipping output.
- ADR 0008: Backstage2D is a 2D game engine. Compositions are templates; a
  runtime world of instances named by generational handles; `step` on a
  fixed tick, `evaluate` stays pure; a director of scenes replaces the root
  composition; clips, state machines, and sequences are controllers; code
  parity. Four genre templates drive the roadmap. Addendum: named clocks with
  independent rates, and perception as world state.
- ADR 0009: game code is valid Rust restricted to value semantics (borrows
  only as parameters, no lifetimes, handles for sharing), interpreted in
  development and compiled by rustc for release.
- ADR 0010 (proposed): render policies (live vector, cached, baked, bitmap),
  render layers, named channels and channel layers, materials, lighting and a
  final remapping pass, and text.
- ADR 0011 (proposed): art with relief. A drawing (vector, planar, or bitmap)
  is the unit of art; draw flat, then sculpt depth as a height field and paint
  materials; keyframe care, deformers, and what blends vs. cuts. No 3D models.
  Editing decisions (2026-12-10): planar editing is a tool, paths in groups the
  storage; vector relief includes brush stacks and shading-to-normals; surface
  layers; raster channel layers for bitmap and pixel art. A layer is content
  (vector, bitmap, feature) + target channel + blend; heights stack before
  normals; a channel layer covers the whole composition it's in (nested
  instances too), never leaks out of it, and bakes in its own space.
- ADR 0012 (proposed): audio. WAV, Opus, and Vorbis files; synths (sound as math)
  baked at load; sequences whose tempo follows a clock. Sounds are named
  project data; `step` emits one-shots as events, and music is world state.
  Our own mixer on cpal, in the player only.
- ADR 0013 (proposed): the authoring graph (the project's tree, kept exactly)
  is compiled at publish into a runtime graph; runtime identity is opt-in, and
  static subtrees fold. The author marks what code can reach (exposed names, on instances);
  the publisher decides what each object costs (folded, baked, or a full
  instance). Games never get renderer APIs for performance.
  Generators are features (data the runtime expands) or game code.

## Environment
- **Dev host:** Bazzite (immutable Fedora 44), KDE on Wayland, AMD RX 6800.
  macOS (Apple Silicon / Metal) is also supported via Homebrew (`gtk4`,
  `pkgconf`; no `alsa-lib` needed, since cpal uses Core Audio).
  The runtime crates also target **WebGPU (`wasm32-unknown-unknown`)**
  (`rustup target add wasm32-unknown-unknown`; `scripts/check.sh` runs
  `cargo clippy --target wasm32-unknown-unknown` when installed, and CI always
  runs it).
  **Windows 11** builds the entire workspace natively with MSVC (VS 2022 Build
  Tools, C++ workload). The player, runtime crates, `backstage_stage`, and
  `brick_breaker` need no external system libraries; `backstage_tools` links
  GTK 4 built with `gvsbuild` (`C:\gtk-build\gtk\x64\release`; see
  `docs/dev-setup.md`), uses `%TEMP%\backstage2d` for runtime files and
  `%LOCALAPPDATA%\Backstage2D\recovery` for crash recovery, and can be
  packaged into a standalone folder with `scripts/bundle-windows.ps1`.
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
- GTK is built against brew's 4.24 headers but runs on the system's 4.22.
  Keep gtk4-rs's `v4_14` feature; don't raise it without revisiting
  `docs/dev-setup.md`.

## Commands
```sh
scripts/check.sh                                   # everything CI runs; must pass before committing
cargo run -p backstage_tools [-- project.bs2d]     # editor (builds, then starts, backstage_stage and backstage_player)
cargo run -p backstage_player -- samples/bounce.bs2m      # a movie, or a project folder
cargo run -p backstage_player -- samples/scenes.bs2d --input-log   # the director: Enter or click starts; back after 10 s
cargo run -p backstage_player -- samples/lit.bs2d          # lighting: glowing balls, relief, bloom, glass panes (also opens in the editor)
scripts/build-web.sh player [out-dir] [--movie samples/bounce.bs2m]  # generic .bs2m WebGPU web player bundle
scripts/build-web.sh game brick_breaker [out-dir]                    # static WebGPU web bundle for a Rust game crate
powershell -ExecutionPolicy Bypass -File scripts/bundle-windows.ps1  # Windows x64 editor + stage + player bundle (target/windows/editor)
cargo run -p brick_breaker                                # the M6 template game (arrows or pointer; Enter/Up launches)
BACKSTAGE_BLESS=1 cargo test -p brick_breaker checked_in  # rewrite samples/brick_breaker.bs2d from its code
cargo run -p brick_breaker -- --record out.ron             # record play as an input log (also --replay in.ron)
cargo run -p brick_breaker --example autopilot -- clear games/brick_breaker/tests/replays/clear.ron   # or lose
BACKSTAGE_BLESS=1 cargo test -p brick_breaker --test replay   # re-bless replay expectations and frames (look first)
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
- A project path on the command line (or `BACKSTAGE_PROJECT=<dir>`; the
  argument wins) makes the editor open that project at startup instead of
  the built-in sample. On macOS, editor accelerators (`<Meta>`) and
  stage deepest-node picking use `⌘` instead of `Ctrl` (every `Ctrl+…`
  shortcut below is `⌘…` on macOS), the File menu lives in the native macOS
  menu bar (`app.quit` in the Application menu) with the header bar's
  hamburger button hidden, and the player also accepts `⌘Q` and
  `Ctrl+⌘F`. Elsewhere the hamburger holds the same menus less Window
  (`menubar(macos)` in `app.rs`), with View → Full Screen on F11.
  File → Import… (Ctrl+R) brings in an SVG as a
  composition plus an instance of it (`import.rs`, `backstage_svg`; the file
  is kept as an `AssetKind::Svg` source, which publishing drops).
  File → Open (Ctrl+O) sends another one to the
  running stage with `Load`; the stage takes no project argument. New is
  Ctrl+N (`Project::blank`, untitled), Save Ctrl+S, Save As Ctrl+Shift+S,
  Quit Ctrl+Q. Play (Ctrl+Enter) publishes to a temporary movie and runs
  `backstage_player` on it (`play.rs`), replacing a running one; it
  needs no stage. Publish (Shift+F12) writes the movie with no dialog: to
  `movie_path` (`<name>.bs2m` beside the project, or the publish settings'
  file); an untitled project asks where. Publish for Web… (`web_publish.rs`)
  writes a static WebGPU/WASM folder (`index.html`, `backstage_player.js`,
  `backstage_player_bg.wasm`, `movie.bs2m`) using the prebuilt `backstage_web`
  runtime (`scripts/build-web.sh player` or `BACKSTAGE_WEB_PLAYER`). Close
  (Ctrl+W) leaves no project (`App::copy` is `None`):
  the stage is stopped, and stage events are ignored until New or Open
  starts one. Enter plays or pauses the
  timeline. Escape cancels a drag on the stage, or else clears the
  selection. The arrow keys nudge the selection by 1 px, or 10 with Shift.
  Ctrl+' turns grid snapping on or off (and shows the grid; spacing in
  the Properties panel's document view). F2 (or a double-click) renames
  the selected row in the timeline's outliner. Window shortcuts step aside
  for focused text fields, spin buttons, and popovers
  (`keys_belong_to_focus` in `app.rs`).
- The editor owns the playhead and sends it with `ToStage::Transport`,
  along with the edited composition. The selection is a
  list owned by the editor and mirrored with `ToStage::Selection`. The editor's stage
  starts paused at 0.
- The stage draws only when something changes (input, a commit, the
  transport, the selection, a resize), and every 60 Hz tick while playing.
  A paused, untouched stage sends no frames. Pointer input is
  `ToStage::Pointer(PointerEvent)`: moves, primary-button presses and
  releases, and modifiers.
- **Clicking on the stage:**
  - A click selects the outermost group under the pointer.
  - Ctrl+click selects the deepest node.
  - Shift+click toggles a node in or out of the selection.
  - Clicking empty space clears the selection. Dragging from there draws a
    marquee that selects what it touches (Shift adds).
  - Locked nodes can't be picked.
  - One selected node gets handles: scale (Shift keeps the ratio, Alt
    scales about the pivot) and rotate just outside the corners (Shift
    snaps to 15°). Several share one box with corner handles: they scale
    evenly and turn together (`edit::transform_nodes`). The stage sends
    `ToTools::Cursor`, and the editor sets it (protocol v9).
  - Dragging a selected node moves the whole selection. `edit::move_nodes`
    keys animated properties at the playhead and sets rest values for the
    rest. The stage commits the drag itself (`Committed { request: None }`).
  - The stage applies a pick at once and reports `ToTools::Picked`; the
    editor echoes `Selection`.
- The stage reports where it sits in the stage section with
  `ToTools::Framing` (logical pixels).
- Double-clicking a composition in the Library, or an
  instance in the timeline's outliner, edits that composition; the breadcrumb over the
  stage goes back.

## Architecture rules (enforced by `dependency_boundaries.rs`)
- `backstage_core` is pure data and logic. No GPU, GUI, windowing, or lyon.
- The tools crate (GTK) never links wgpu, lyon, the renderer, or the script
  crate. It talks to the stage only through `backstage_protocol`.
- Runtime crates (core, protocol, render, script, stage, player) never
  depend on the tools crate, GTK, or Relm4.
- Only the editor links `backstage_svg` (SVG import, on usvg); runtime
  crates never do.
- Nothing depends on `backstage_uidriver`, the test-only input and
  screenshot tool. Tests start it as a binary.
- The renderer draws `evaluate`'s `Scene`. It never samples animations
  itself.
- Platforms are Wayland, macOS, Windows 11, and WebGPU (`wasm32-unknown-unknown`,
  player/runtime only — no WebGL2 fallback). No X11 (winit is built
  Wayland-only). No GPL dependencies. LGPL and MPL are fine (statically
  linked LGPL code must stay relinkable by users).
- **Linux and macOS conventions are canonical; Windows adapts at its
  edges.** Anything written to disk or the wire (project files, movies,
  asset paths, logs) uses the Linux/macOS form: `/` separators, LF line
  endings. Windows code converts on the way in and out, so a project saved
  on Windows is byte-for-byte what Linux would save. Supporting Windows is
  the Windows port's job: don't complicate Linux or macOS code for it.
- **Licensing is undecided:** `LICENSE` says all rights reserved, and every
  crate has `publish = false`. Don't add license headers or change that
  without the user deciding.

## Game runtime conventions (ADRs 0008, 0009; planned, built from M6)
- **Code parity:** anything the editor can author must be reachable through
  the engine API. Spawning is not special: loading a scene spawns its
  authored tree the same way game code does.
- **Game code holds handles, never references.** In game code, `&`/`&mut`
  appear only as function parameters; no lifetimes, `Rc`, `RefCell`, or
  `unsafe`.
- **Determinism:** same project, inputs, and tick give the same world.
  `step` mutates the world; `evaluate` stays pure.
- **Clocks accumulate in `step`.** Instances, mixer layers, and fades read
  their clock, never global time, so rates can change during play.
  `World::advance(dt)` moves the project's clocks, then each instance's own
  `time` (its clock's advance, else its parent's, times its `rate`); `play`,
  `crossfade`, and `prune` act at the instance's `time`. Rates are exact
  rationals (`Rate`, `"1/3"` in files) accumulated in integer flicks.
  Clock API on `World`: `set_clock_rate`, `ramp_clock_rate` (linear),
  `pause_clock`/`resume_clock`, `hit_stop`; ramp and hit-stop durations are
  measured on the parent clock. Code that moves things on a clock moves them
  by `cx.clock_dt(name)`, that clock's advance on the last tick (zero when
  paused or held), not `cx.dt()`.
- **The world moves in whole ticks.** `step(project, world, input)` runs one
  tick of `settings.tick_rate` (60 by default); the player's `Ticker` turns
  real time into ticks (at most 8 a frame) and draws
  `world.looking_ahead(ticker.leftover())` between them. Never advance a
  live world by frame time.
- **Input is one `InputFrame` per tick** (`backstage_core::input`): physical
  keys by W3C code (`input::Key`, not re-exported: `animation::Key` is a
  keyframe), the pointer in stage coordinates, and the project's named
  `actions` (`input.held(project, "left")`). The player reserves F11 and
  Ctrl+Q; `--dev-keys` (used by Play in the editor) also reserves Space, F,
  and Escape, which otherwise pass through to the game.
- **Game code is a `Game`** (`backstage_core::game`): a serializable value
  with `start`, `scene_started`, and `tick(&mut self, cx: &mut Cx)`.
  `step(project, world, game, input)` runs it after the director;
  `game::start` starts one. `Cx` is the engine API: names in (nodes, clips,
  clocks, scenes, actions), handles out. Movies without code run `NoGame`.
  A game binary calls `backstage_player::run(game)` (or `run_project`; on
  `wasm32`, `backstage_player::run_web` / `run_movie_bytes` also accept
  `WebOptions` for canvas mounting and error reporting).
- **Text:** a `NodeKind::Text` node (one line in a `Font` asset; origin on
  the baseline). Game code shows another string with
  `cx.set_text(handle, "node", &string)`, an override that beats the node's
  own text. Fonts in the repository live under `assets/fonts/<name>/` with
  their OFL; projects embed their own copy as an asset file.
- **Sound** (ADR 0012): `project.sounds` are named; game code plays them by
  name. `cx.play_sound("hit")` is a one-shot, an event of that tick
  (`world.sounds_played()`, cleared as `step` starts; look-ahead is silent).
  `cx.play_music("theme")` returns a `MusicId`; music is world state until
  `stop_music` and its fade end. `backstage_audio` (player only) decodes WAV
  and Ogg Opus or Vorbis at load (all pure Rust via `hound`, Symphonia's Ogg
  reader and Vorbis decoder, and `symphonia-opus`,
  working identically on native and `wasm32`) and mixes offline-testably; `Feed` turns each tick
  into mixer `Message`s, after a `Message::Frame(last_tick)` per frame. The
  mixer must never allocate (`tests/no_alloc.rs`). The player plays them
  through `backstage_audio::Output` (cpal; on `wasm32`, `cpal`'s
  `wasm-bindgen` Web Audio backend opens lazily on the first user gesture). A sound's sources are files or
  synths (`backstage_core::synth`: voices with a wave, an envelope, a sweep,
  vibrato, and filters), baked at load by `backstage_audio::synth`; the
  brick breaker's effects are synths (`project::synth`). A source can also
  be a song (`backstage_core::song`: instruments, patterns in exact beats,
  parts), baked note by note and walked by the mixer's sequencers; its
  clock sets the tempo, not the pitch. The brick breaker's music is one
  (`project::theme`). Listen with
  `cargo run -p backstage_audio --example bake -- <project> <folder>`.
- **The camera** (`world::Camera`, a first slice of M8's): world state that
  `evaluate` applies as the root's transform. `cx.set_camera(x, y)` points
  the view; `cx.shake(amplitude, duration)` shakes it on real time (through
  any hit-stop), `shake_on(clock, …)` on a clock. Interpolated between
  ticks; `snap_camera` cuts.
- **Script overrides** (`World::set` for an instance's placement,
  `set_node` inside it) beat animation, which beats rest values. Frames
  between ticks interpolate them from the tick's start
  (`looking_ahead(project, dt)`); call `snap` after a teleport.
- **Lighting** (ADR 0010's first slice; `samples/lit.bs2d` shows it): a project with
  `settings.lighting` is lit; without, lights, materials, and relief are
  ignored and it draws as before. A director scene's own `lighting` replaces
  the project's (`Project::lighting_for`); `evaluate` resolves it into
  `Scene.lighting`, which is all the renderer reads. Lights are `NodeKind::Light` nodes (in
  `Scene.lights`); `project.materials` is a palette named per path
  (`StyledPath.material`) and text (`Text.material`): emission (HDR past 1),
  gloss. `Shape.relief` holds height layers, baked at load by
  `backstage_render::relief`. The passes are `backstage_render::lit`. An
  emissive material of 1 shows text in its own colour. Glass
  (`Material.glass`) shows the backdrop: what's drawn before the first glass
  item.
- **Collision is `backstage_core::collide`:** plain values (`Aabb`,
  `Circle`), overlaps, contacts, and swept tests; game code builds its own
  shapes (nothing is authored yet). Resolve motion by sweeping, moving to
  the hit, and sweeping the rest, a bounded number of times a tick, never
  by substeps. Keep it to `+ - * /` and `sqrt`.
- **Games live in `games/`**, one crate each: a library (code and a project
  built in code) plus a binary calling `backstage_player::run_project`
  (with the project's `AssetFiles`).
  Nothing depends on a game. Their tests run `backstage_script::subset`
  over `src/`, so game code must keep to the subset (tests in `tests/`).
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
- **The director replaced `Project.root`** (ADR 0008): `project.director` is
  a `Graph<Scene>`, and `project.home()` (the start scene's composition) is
  what the editor opens and the stage shows by default. The player runs
  `World::start(project)` (the start scene, plus the director's state);
  `step` changes scene on a transition's trigger (an action pressed, an event
  `World::raise`d, `After` a time in the scene), at most once a tick.
- **Movies** (`backstage_core::movie`, ADR 0007): changes show up in the
  movie snapshot. Bump `MOVIE_VERSION` (now 2) if old readers would break;
  old movies must keep loading (`samples/bounce.bs2m`, and the version 1
  container in `samples/compat/bounce-movie-v1.bs2m`).
- **Asset files** (fonts, bitmaps, sounds) travel beside the project as
  `AssetFiles` (bytes by `AssetId`), never inside `Project`:
  `load_asset_files`/`save_asset_files` for project folders (paths relative,
  inside the folder), after the payload in movies (`read_movie` returns a
  `Movie { project, files }`; `publish(project, files)`), in
  `ToStage::Load`'s `assets`, and in the renderer's `Frame.assets` (its
  `Typesetter`, shared with picking, reads fonts from them). The editor's
  `WorkingCopy` holds them. Game binaries pass theirs to `run_project`.
- Protocol changes show up in the insta wire snapshot. Bump
  `PROTOCOL_VERSION` (now 13) with them.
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
  random-edit proptest picker (`backstage_core/src/test_util.rs`).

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
  edit (`properties::rest_edit`, `layers::flags_edit`, …).
- Panels work on the **edited composition** (the end of the breadcrumb,
  `App::edited()`), never on `project.root` directly.

## How we work
- **Prefer adding a capability** (a format, an option) to making authors
  convert around its absence, and put what costs a shipped game size or
  dependencies behind a Cargo feature it can compile out (`docs/vision.md`).
- **Plan each step first** (plan mode, where your tool has one), get
  approval, then build. Keep steps small: roughly one roadmap bullet each.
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
- **Commits go to `main`** (solo project) with a descriptive message, then
  get pushed. CI (`.github/workflows/ci.yml`, Fedora 44 container) runs
  `scripts/check.sh`. Watch it with `gh run watch`. macOS CI
  (`macos.yml`) and Windows CI (`windows.yml`, with `gvsbuild` GTK 4 cached)
  run only on pull requests touching Cargo files or the platform-sensitive
  crates, or by hand (`gh workflow run macos.yml --ref <branch>`): hosted
  macOS minutes count 10× and Windows 2× against the free allowance.
  Windows CI also runs on pushes to `main` touching the same paths, since
  only a cache saved on `main` reaches every pull request, and a weekly
  job restores that GTK cache so it isn't evicted.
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
- Use `relm4::gtk` rather than depending on gtk4 separately under another
  name, so the versions stay unified.
- Cargo builds only the package it's asked for, so `backstage_stage` and
  `backstage_player` beside the editor can be stale. When cargo starts the
  editor (`CARGO` set), `cli::companions` builds both first, with the
  editor's profile; the tests' `stage_binary()` does the same. A stage that
  exits before connecting (one from an older protocol rejects its
  arguments) is reported at once with its stderr and a rebuild hint.
