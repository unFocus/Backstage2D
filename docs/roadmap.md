# Roadmap

The **document model** is the main thread: rendering, editing, undo, crash
recovery that keeps your work, and scripting all build on it. Each milestone
lands with tests in the tiers described in [testing.md](testing.md).

The [verification plan](verification.md) runs beside this one: small steps that
harden what's built.

## Done

### M0: skeleton
- [x] Cargo workspace, crate boundaries
- [x] Platform policy ([platforms.md](platforms.md))
- [x] GUI framework: GTK 4 + Relm4 ([ADR 0001](adr/0001-gui-framework.md))
- [x] Stage/tools process split ([ADR 0002](adr/0002-stage-process-isolation.md))
- [x] Repo on GitHub (`unFocus/Backstage2D`, `main`). The original AS3 project is on the `archive` branch.
- [x] CI: `scripts/check.sh` on every push and pull request (Fedora container, lavapipe, headless cage)

### M0.5: editor mockup
- [x] `backstage_protocol`: versioned messages, postcard framing, shared-memory frame ring
- [x] `backstage_render`: test scene rendered into a caller-provided texture view
- [x] `backstage_stage`: headless wgpu, 60 Hz frames into the ring, heartbeat
- [x] `backstage_tools`: GTK 4 + Relm4 window with library, stage, properties, and timeline sections
- [x] Stage supervisor: spawn, crash detection, hang watchdog, auto-restart, stale file cleanup
- [x] Pointer forwarding, and stage-side latency measured: median 16.6 ms on the RX 6800 (ADR 0002)
- [x] Automated tests: unit, integration, golden images, wire-format snapshot, dependency boundaries, headless UI smoke

### M1: first real content
The goal: a real project, animated over time and rendered with lyon, shown
both in the editor's stage and in a standalone player window. The model is
defined in [ADR 0003](adr/0003-document-model.md).
- [x] `Time` in flicks, typed IDs, and the `Project` / `Composition` / `Node` / `Animation` / `Track` / `Key` types, with validation
- [x] Project directory format (`name.bs2d/`, RON), with the sample project `samples/bounce.bs2d/` as the format snapshot
- [x] `evaluate` for a single animation: easing, loop modes, step, nested synced and free instances (`scene_dump` example prints a scene)
- [x] Mixer with crossfade blending (`scene_dump --crossfade squash@1s/0.2s` shows it)
- [x] lyon tessellation with a mesh cache. Draws the evaluated scene instead of the test scene. MSAA. Pixel-art mode.
- [x] Sample project (in the repo) and golden images of it
- [x] `backstage_player`: a winit + wgpu window that plays a project (Space pauses, F fullscreen)

### M2: edit commands and crash recovery with no lost work
The design is recorded in [ADR 0004](adr/0004-commands-and-document-authority.md).
- [x] `Command` type in core: apply returns the inverse, failures change nothing, results stay valid
- [x] Undo/redo log: `Document` (project, history, sequence number) changed only by `Entry`s (do, undo, redo), replay, and a document hash
- [x] Protocol: document snapshot on connect, edit commands in both directions
- [x] The stage is the only writer: it applies each command, numbers it, and sends it out
- [x] The editor keeps a copy of the document and autosaves the command log (restoring it after an editor crash came in M3)
- [x] On a stage restart, the editor sends the snapshot and replays the log. Test: replay gives an identical document (`a_restarted_stage_replays_the_editors_log`)
- [x] Undo/Redo and a temporary debug edit in the editor, exercised by the UI smoke test
- [x] ADR 0004: the command and document design
- [x] Bump `PROTOCOL_VERSION` (now 2)

### M3: editor panels on real data
- [x] Timeline widget: one animation at a time, a row per node, and an animation picker. Scrubbing moves the stage's playhead. Time grid snapping. It shows the edited composition, fits the animation to the panel width, and shows key marks per node without editing them. Protocol v3 adds `Transport`.
- Library, properties, and layers panels, in three steps:
  - [x] Selection and the Properties panel: the selected node's rest values (or the document settings when nothing is selected), edited through commands. Clicking a timeline row selects.
  - [x] Layers panel (outliner) owning the tree, rename, and hide/lock/outline (saved as editor-only flags, see the ADR 0003 addendum). The timeline mirrors its expand state and selection.
  - [x] Library panel, and entering a composition (double-click it in the Library, or an instance in Layers): the stage, timeline, layers, and properties switch to it, with a breadcrumb back. Compositions are edited in isolation, origin at the stage centre. Protocol v4.
- [x] Open, Save, and Save As (project folders), with a prompt for unsaved changes. Saving marks the recovery log as saved rather than clearing it, so undo still works after a save.
- [x] Offer to restore unsaved edits from a recovery directory after an editor crash. Undo history comes back too. Orphans with nothing unsaved are cleaned up.

### M4: on-stage editing
The stage became an editing surface: picking, marquee, moves, scale and
rotate handles, and snapping, all drawn by the engine and committed as
undoable commands that key animated properties (ADR 0005, ADR 0006).
- On-stage selection and transforms, all drawn by the engine:
  - [x] Hit testing on the real paths (fills, and strokes with a few pixels of slop), click selection (outermost group, Ctrl for the deepest node, Shift toggles, locked nodes let clicks through), hover, and selection boxes. The stage applies a pick at once and reports `Picked` (protocol v7, ADR 0005).
  - [x] Test tooling: `backstage_uidriver` gives the headless UI smoke test real pointer and keyboard input (cage's virtual input) and screenshots. The smoke test clicks on the stage through GTK. The stage reports its `Framing` (protocol v8).
  - [x] Marquee selection: drag on empty stage; it selects what it touches, Shift adds, and hover boxes preview the result. Selection boxes now sit 2 px outside the bounds.
  - Transform handles (scale, rotate), and real cursors instead of the stage's crosshair (protocol v9):
    - [x] One node: an oriented box, 8 scale handles (Shift keeps the aspect ratio, Alt scales about the pivot), rotate zones outside the corners (Shift snaps to 15°), and the pivot mark
    - [x] Several nodes: a shared box with corner handles (uniform scale about the opposite corner or, with Alt, the centre; rotate about the centre, Shift in 15° steps)
  - [x] Spatial grid snapping: moves put the primary node's pivot on the grid, and scale handles put the dragged corner on it. The grid shows while snapping is on. Set it in the Properties panel's document view, or toggle with Ctrl+'.
- [x] Drag gestures become commands. Undo works across them. Dragging selected nodes previews live and commits one command on release. Animated properties get a key at the playhead, and others change their rest value (ADR 0006). The arrow keys nudge the selection the same way (1 px, or 10 with Shift). Escape cancels a drag.
- [x] Render as soon as input arrives instead of on the fixed tick; idle while paused. Protocol v6 carries pointer presses, releases, and modifiers. The latency probe's median went from 16.6 ms to 0.9 ms (ADR 0002).

### M4.5: project files
Open, close, and start projects the way any editor does.
- [x] File → New (Ctrl+N): a blank, untitled project (`Project::blank`: an empty stage composition and a looping 1 s `main` animation), so the first Save is a Save As
- [x] File → Close (Ctrl+W): no project open. The stage process stops, the panels empty, and a banner points to New and Open. Its last events are ignored, so it isn't restarted
- [x] File → Quit (Ctrl+Q), and the File menu in sections
- [x] `backstage_tools path/to/project.bs2d` opens a project at startup (over `BACKSTAGE_PROJECT`)
- [x] Headless check: the UI smoke test's `files` mode presses Ctrl+N and Ctrl+W through the UI driver and opens the project again

### M5: publish to the desktop player
Turn a project into a movie that plays without the editor, and preview it
with Play. Desktop player only for now (web and video export come
later).
- [x] **Movie format (ADR 0007, `backstage_core::movie`).** A `.bs2m` file:
  a magic number and a movie format version, then the project's canonical
  RON, deflated (`flate2`, already in the tree). This replaces ADR 0003's
  "postcard" movie, which can't work because core types skip default
  fields (see `core_types_do_not_survive_postcard`). Publishing validates
  the project and strips editor-only data (`EditorPrefs`, node
  hide/lock/outline flags; hidden nodes still play). `publish(&Project)`
  and `read_movie(bytes)` are pure. Tests: a round trip gives the stripped
  project; `evaluate` gives identical scenes from the project and the movie;
  bad magic and newer versions are refused; an insta snapshot of the header.
  `samples/bounce.bs2m` (1.1 KB) is checked in as the compatibility
  fixture.
- [x] **The player opens movies:** `backstage_player foo.bs2m` (project
  folders still work for development). The window opens at the stage size,
  titled from the movie. The player smoke test plays a published sample.
  The title is the movie's publish title, or else the file name without
  `.bs2m`.
- [x] **File → Publish in the editor (Shift+F12).** Writes `<name>.bs2m`
  next to the project by default, with no dialog; an untitled project asks
  where. Done in the tools process through core, with no stage or renderer.
  Publish settings (title, output path) live in `project.ron` as
  `publish: (..)`, written only when set, so `FORMAT_VERSION` stays 1. They
  are edited in the Properties panel's document view (Movie title, Movie
  file) with `SetPublishSettings`. The title travels in the movie and names
  the player's window; the output path is stripped (ADR 0007).
- [x] **Play (Ctrl+Enter; was Test Movie).** File → Play publishes the
  edited project, unsaved edits included, to a temporary movie
  (`$XDG_RUNTIME_DIR/backstage2d/play-<pid>.bs2m`) and starts the player on
  it; playing again replaces the running one. A player that fails or
  crashes is reported with its exit code or signal and the end of its
  stderr; one the user closes isn't. Quitting the editor closes it. Game
  code will run there (architecture rule 7). The editor's movie labels
  became game labels (Game title, Game file; the file format keeps its
  names, ADR 0008). Tested with stand-in players and a headless run of the
  real one.

The projector (the player and a game as one executable) moves to Later.

Open questions:
- **Revisit the payload encoding before shipping output.** Compressed RON
  is the simple choice for now: it reuses the tested save/load path, and the
  sample is 12.3 KB of RON, 1.5 KB deflated. When movies get large (big
  drawings, embedded assets) or load time matters, a new movie version can
  switch to CBOR or a postcard-safe form; the version header keeps old files
  readable.
- **Licensing:** decided in [ADR 0014](adr/0014-licensing-and-cla.md)
  (`MIT OR Apache-2.0` runtime, `GPL-3.0-only` editor with an editor-only CLA).
- **Assets:** bitmaps aren't drawn yet, so embedding them waits; the ADR
  should leave room in the container.

### Experiment: lit vectors and perception
A throwaway example, kept out of the engine's API, to see whether the look and
the mechanics are worth pursuing. Its result can change
[ADR 0010](adr/0010-render-policies.md).
- [x] Vector shapes with height from distance to the edge, one emissive shape,
  and a light following the pointer.
- [x] A bee-vision toggle (a channel remapped in a final pass).
- [x] A second clock running plants fast.

The code is `crates/backstage_render/examples/lit_vectors/`. The results are in
[ADR 0010's findings](adr/0010-render-policies.md#findings-the-lit-vectors-experiment-2026-11-07).

A second round (`--scene character`) tests a vector character with a matching normal
map under warm and cool lights; see
[its findings](adr/0010-render-policies.md#findings-round-2-a-character-with-a-matching-normal-map-2026-11-07).

### Platforms: the Windows 11 editor and the web player
- [x] Windows 11 editor. Steps, each portable on Linux and macOS too:
  - [x] The stage link on loopback TCP with a token, not a Unix socket
    (ADR 0002's "Transport"); the stage builds on Windows, and CI builds it
  - [x] Asset paths (and the publish output) saved with `/` whatever the
    OS (`backstage_core::portable_path`; AGENTS.md: Linux and macOS
    conventions are canonical, and Windows converts at its edges), and
    `asset_path_is_inside` refusing a name with `\` or `:`
  - [x] A runtime directory on Windows (`runtime_dir` falls back to
    `<temp_dir>/backstage2d`, alongside macOS's `<temp_dir>/bs2d`), and frame
    rings Windows can delete while mapped (closing the `File` handle after
    `MmapMut::map_mut` lets Rust's POSIX-semantics `remove_file` unlink an old
    ring on resize even while the tools process still holds its mapping)
  - [x] A recovery folder on Windows: `recovery::root_from` uses
    `%LOCALAPPDATA%\Backstage2D\recovery` when `XDG_STATE_HOME` is unset, and
    `Recovery` locks a dedicated `lock` file (opened read+write for Win32
    `LockFileEx`, leaving `log.ron` readable under Windows mandatory locking),
    truncates partial crash lines with write access, and skips Unix directory
    `fsync` in `put_assets`
  - [x] Stale runtime files found by owner locks (`backstage_protocol::runtime`),
    not `kill(pid, 0)`
  - [x] `backstage_tools` free of Unix-only code outside `cfg(unix)`: the
    UI driver, Play's crash report (NTSTATUS names on Windows), `libc`, and
    the Unix-only player tests; sibling `backstage_stage.exe` /
    `backstage_player.exe` paths keep `EXE_SUFFIX`
  - [x] Small platform bits: dark mode (`appearance.rs` reads
    `AppsUseLightTheme` on Windows), and HiDPI / fractional scaling (GTK 4's
    Win32 backend uses integer `surface_scale = dpi / 96` so `StageView`
    renders 1:1 physical pixels while `gtk-xft-dpi` scales UI text at 125%,
    150%, and 200%+)
  - [x] GTK 4 on Windows: built from source with `gvsbuild` (MSVC, matching
    the player), `scripts/bundle-windows.ps1` bundles its runtime DLLs, pixbuf
    loaders, compiled GSettings schemas, and Adwaita icons, and
    `.github/workflows/windows.yml` caches GTK 4 and builds/tests the full
    workspace (including `stage_protocol` and `supervisor` on DX12 WARP)
  - [x] Bring-up on a Windows machine, verified on the 4K Lenovo Yoga
    (Windows 11, GeForce GTX 1050 Vulkan + DX12 WARP):
    1. Built GTK 4.24.1 with `gvsbuild`, then `cargo clippy --workspace --all-targets -- -D warnings` and `cargo build --workspace`.
    2. `cargo test -p backstage_tools --lib` (100 tests, including `play::windows_tests`).
    3. Verified `%TEMP%\backstage2d` runtime dir and `%LOCALAPPDATA%\Backstage2D\recovery` crash recovery (all 5 self-driving `BACKSTAGE_SMOKE` modes passed with `XDG_*` and `HOME` unset).
    4. Resized the live editor window and verified old frame rings are deleted immediately while mapped.
    5. Passed `cargo test -p backstage_stage --test stage_protocol` (40 WARP tests + real-GPU `latency_probe` at 5.1 ms median) and `cargo test -p backstage_tools --test supervisor` (including Windows `tasklist` `pid_alive`).
    6. Verified loopback-only `127.0.0.1` listener (no Windows Firewall prompt), dark mode, HiDPI scaling, and standalone bundle execution without `C:\gtk-build` on `PATH`.
- [x] Web player: WebGPU (`wasm32-unknown-unknown`), `scripts/build-web.sh`
  bundles, and the editor's File → Publish for Web…, with Ogg Opus through
  safe, pure-Rust `symphonia-opus` (ADR 0012)

### M6: a playable game → the brick breaker template
- [x] **The world:** an arena of instances named by generational handles;
  loading a scene spawns its authored tree. Replaces `RuntimeState` and
  `InstancePath` at runtime. A benchmark of `evaluate` over the world
  (`examples/world_bench.rs`: about 0.4 ms a frame for 1,500 instances,
  see ADR 0008's implementation notes).
- [x] **Clocks** (ADR 0008's addendum): named clocks with exact rates and
  parents, per-instance rates, linear ramps, pauses, and hit-stop,
  accumulated by `World::advance` (which `step` will call). Instances, mixer
  layers, and fades read their own time, not global time (see ADR 0008's
  implementation notes).
- [x] **`step` on a fixed tick** (60 Hz default, `settings.tick_rate`), with
  rendering between ticks from a look-ahead copy of the world. Input mapping:
  physical keys and the pointer in stage coordinates, as one `InputFrame`
  per tick, read through the project's named actions (gamepads later).
- [x] **Scenes and the director:** the project's entry point is a director
  graph of scenes (`Graph<Scene>`, shared with future state machines),
  switched in `step` by input actions, events, or time in the scene.
  `FORMAT_VERSION` 2; old projects and movies load as one scene
  (`samples/compat/`). `samples/scenes.bs2d` tries it: Title → Play → Title.
- [x] **The engine API** (code parity: everything the editor authors), and
  the template's game code as a plain Rust crate in the subset style,
  run natively by the player ([ADR 0009](adr/0009-game-code.md) staging):
  - [x] Part 1: script overrides (override > animation > rest), finding
    instances and nodes by name, the `Game` trait (`start`,
    `scene_started`, `tick`) and `Cx`, the engine API it calls, run by
    `step`. The player is a library (`backstage_player::run(game)`), so a
    game is one binary (see ADR 0008's implementation notes).
  - [x] Part 2: code-driven motion interpolated between ticks (`snap` for
    teleports), the brick breaker's game crate (`games/brick_breaker`:
    paddle, serve, walls, lives, title and play scenes; no paddle or brick
    hits until collision), and an early subset lint
    (`backstage_script::subset`) that its tests run over its code.
- [x] **Collision queries:** circles and boxes, in core, deterministic
  (`backstage_core::collide`: overlaps, contacts, and swept tests, so fast
  balls and fast clocks don't tunnel). The brick breaker's ball bounces off
  the paddle (aimed by where it lands) and breaks bricks.
- [x] **Text, first path:** one font for a score
  ([ADR 0010](adr/0010-render-policies.md)).
  - [x] Asset files travel: `AssetFiles` beside the project, read from and
    saved to the project folder, carried in movies (version 2), sent to the
    stage with `Load` (protocol 10), and built into game binaries.
  - [x] Text: fonts as project assets (Atkinson Hyperlegible Next, OFL, in
    `assets/fonts/`), a one-line text node, `Cx::set_text`, glyph outlines
    shaped with harfrust and drawn from skrifa, picking on the stage, and the
    brick breaker's score (7/5/3/1 a brick by row) and title.
  - Later: typing on the stage itself, several lines, and a glyph atlas for
    small text.
- [x] **Audio** ([ADR 0012](adr/0012-audio.md), proposed):
  - [x] Sound files play: WAV and Opus (assets already travel in movies), the mixer,
    `play_sound` and music as world state, clocks followed by resampling.
    - [x] Part 1: sounds in the project (`project.sounds`), one-shots as each
      tick's events and music as world state (`Cx::play_sound`,
      `play_music`, `stop_music`), and `backstage_audio`: WAV and Ogg Opus
      decoding (originally libopus, then pure-Rust `opus-rs`; now safe,
      pure-Rust `symphonia-opus` for native + web), and the mixer, tested offline (clocks followed by
      resampling, a golden render). Our own mixer, not Firewheel (see ADR
      0012's implementation notes).
    - [x] Part 2: device output (cpal, behind `Output`), the player plays
      sound (`BACKSTAGE_AUDIO=off` silences it), and the brick breaker's
      sound effects as files (launch, paddle, wall, brick, lost; to be
      replaced by synths in the next step).
  - [x] Synths, baked at load; the brick breaker's sound effects. Voices
    (a wave, an envelope, a sweep and vibrato, filters) summed, in RON
    beside file sources; baked by `backstage_audio::synth`; the
    brick breaker ships no sound files.
  - [x] Sequences (notes on instruments, tempo on a clock): songs of
    instruments (synths with a root note), patterns in exact beats, and
    parts, baked note by note at load and scheduled by the mixer's
    sequencers, so a slower clock slows the tempo and keeps the pitch. The
    brick breaker's theme, an original eight-bar loop.
- [x] **The template**, with replay tests, and a hit-stop when the ball
  breaks a brick:
  - [x] Part 1: game code moving by its clock (`Cx::clock_dt`), the field
    on a `play` clock that a hit-stop freezes, and an end: clearing the
    board wins, and an Over scene shows "Cleared!" or "Game over" and the
    score. A hit-stop on every brick read as lag, so it was taken off
    ordinary hits; it waits for heavy hits (see the look, below).
  - [x] Part 2: recorded input replays (`backstage_core::replay`, the
    player's `--record` and `--replay`, an autopilot that wrote the first
    two), checked by a world-state hash and golden frames
    (`games/brick_breaker/tests/replay.rs`).
- [x] **A look that shows off the engine.** Even this first template should
  look like nothing else, using what makes Backstage2D different rather than
  flat shapes. The direction (2026-12-03): **glass-block bricks** lit from
  behind by a **neon tapestry**, a coarse woven cloth of matte threads with a
  few self-lit RGB strands whose pulses travel along them and show through
  the glass; the **ball, the paddle, and some bricks as lights**; colours
  past white (HDR) that **glow**. Built as general engine features driven by
  project data (ADR 0010's first slice), not a game hook, in four parts
  (the [materials and lighting spec](specs/materials-and-lighting.md) lists
  each effect and its status):
  - [x] Part 1: an HDR lit pipeline in the renderer. Lights as nodes
    (`NodeKind::Light`, in `Scene.lights`), a materials palette (emission,
    gloss) named per path and text, authored relief layers on shapes
    (`Shape.relief`, baked at load), project lighting settings (ambient,
    exposure, bloom), and the passes: channels, lighting, bloom, a hue-keeping
    tone map. Unlit projects draw exactly as before. See ADR 0010's and
    0011's implementation notes.
  - [x] `samples/lit.bs2d` (`sample::lit()`): the bounce, lit, with
    glowing balls carrying lights, a glossy grooved ground, pulsing stripes,
    and glass panes, so parts 1 and 2 can be seen in the player and editor.
  - [x] Part 2: glass. A material (`Material.glass`) that shows the lit
    backdrop behind it (everything drawn before the first glass item),
    refracted by its relief and filtered by its fill, with its own
    highlights.
  - [x] Part 3: the brick breaker's look. The direction (2026-12-07): old
    Irish meets future tech. The backdrop is a stage for effects rather
    than art to admire, and it's generated in code (no artist). Five steps:
    - [x] Brick kinds as gameplay (`project::Kind`, laid out by
      `project::LEVEL`): glass and tech break at a touch, stone takes two
      hits and bronze three, cracking for each hit survived; scores by
      kind; a tech brick sets off a surge (`BrickBreaker::surges`, and a
      sound) for the backdrop to answer. Flat looks for now; replays
      re-recorded.
    - [x] A knotwork backdrop (`project::backdrop`): a woven plait from
      one 2×2-cell tile instanced in a grid and turned 45°, with relief the
      ball's light rakes across; fibres on a few seeded strands, quiet at
      rest (`idle`) and flaring past white when a tech brick breaks
      (`surge`, then a fade back). Lighting is on: a dark slate field,
      unlit bone text, a glowing ball carrying a warm light. A ripple
      through the strands comes later.
    - [x] Brick materials (`project::bricks`): frosted, reeded glass that
      bends the backdrop (drawn before the other bricks, so it never shows
      them); matte stone with a carved S-scroll; glossy bronze hammered by a
      seed; dark tech panels inscribed in ogham ("SOLAS", light) with a
      self-lit inlay and a small light each, which goes out with the brick.
      A lacquered paddle with a self-lit strip; glossy slate walls.
    - [x] Break clips per material (`project::bricks`): each brick's
      `break` clip flashes it past white, then swaps it for shards cut by a
      seed when the project is built and hidden at rest (nothing spawns at
      the break): glass splinters, stone crumbles, bronze crumples and
      drops, tech throws sparks as its panel goes dark. Every shard stays
      inside the brick's own footprint (a test plays each clip through).
      The game stops colliding with a broken brick at once, puts a tech
      brick's light out at once, and hides the brick once the clip has
      played (`BrickBreaker::breaking`). Shards flying over other bricks
      wait for a layering answer (render layers or a draw-order override).
    - [x] Three levels, three colour stories (`project::levels()`), played in
      turn: Solas (light: slate dusk, cyan and magenta threads), Muir (the
      sea: blue-green, aqua and gold threads, a teal wash), and Tine (fire:
      ember, orange and violet threads, a forge's glow from below), each
      with its own layout (full, a gate, a crown) and ogham word. Colour
      comes like stage lighting: per-scene lighting settings (ambient,
      exposure, bloom; an addendum to ADR 0010), lights over the field, and
      tints on neutral art (the backdrop split into a weave and two fibre
      groups, each tinted). A cleared level holds 1.5 s, then the next starts
      with the score and lives kept; clearing Tine ends on "Cleared!". The
      clear replay re-recorded through all three levels.
    Goldens re-blessed after review.
  - [x] Part 4: power-ups and heavy hits. Drops caught by the paddle (a wide
    paddle, multi-ball with a light per ball), and bomb bricks that break
    their neighbours with ceremony: a hit-stop together with a screen shake
    and a thunkier sound. A hit-stop alone reads as lag, so ordinary hits get
    none. Replays re-recorded. Four steps; extra balls and drops are
    pre-authored pools shown by game code (M7's spawning replaces them):
    - [x] A camera in the world, a first slice of M8's: a position and a
      screen shake (`Cx::set_camera`, `Cx::shake`, `shake_on` a clock),
      applied by `evaluate` and interpolated between ticks (see ADR 0008's
      implementation notes).
    - [x] Bomb bricks and the heavy hit (`project::Kind::Bomb`, `x` in a
      layout, two a level): an iron casket with a burning triskele and a
      warm light. Breaking it breaks the eight bricks around it outright and
      sets off bombs among them, in one tick, with one ceremony: the `play`
      clock holds 0.1 s while the screen shakes on real time (harder for
      each bomb in the chain) and a `boom` synth sounds. Its `break` clip
      flares a `blast` light wide over the neighbours. Replays re-recorded.
    - [x] Drops and the wide paddle. A capital in a level's layout is a
      brick carrying a drop (two a level, `project::level_drops`). Breaking
      it shows one of the level's three pooled `drop` instances (a lacquer
      capsule with a self-lit strip and a small light) falling from the
      brick on the `play` clock. The paddle catches it by touch: a `catch`
      synth, and the paddle widens (half-width 40 to 64, drawn by scaling
      it in x) for 12 s of `play` time, renewed by another catch. A missed
      drop is hidden past the bottom; losing a ball or starting a level
      narrows the paddle. The autopilot chases drops while the ball is far
      off; replays re-recorded, with two new golden frames (`clear_drop`,
      `clear_wide`).
    - [x] Multi-ball, a light per ball. Each level's drops have powers
      (`project::Power`, listed in `Level::powers` for its capitals): the
      left one wide, the right one multi, a capsule with three glowing beads
      and a warm light, from a pool of its own. Catching a multi drop puts
      two pooled extra balls in play (`BrickBreaker::extra`, at most three
      balls), each carrying the ball's light, leaving 25° either side of the
      ball's heading, always upwards (mirrored if it's falling, so the three
      don't land on the paddle together and leave as one), or launched from
      the paddle while serving. Every ball bounces, breaks bricks, and sets
      off bombs and surges the same way. A lost extra costs nothing; when the
      main ball falls, an extra takes its place, and only the last ball
      costs a life. A clear stops them all. Replays re-recorded, and a new
      golden frame (`clear_multi`).

### The brick breaker, made in the editor
Before M7, the editor catches up with the engine (decided 2026-12-10). The
guide: everything the brick breaker has, written in Rust today, can be made
in the editor ([the drawing spec's acceptance table](specs/drawing-and-relief-editing.md#acceptance-the-brick-breaker-made-in-the-editor)),
so artists work in the editor rather than in code. The direction is
[ADR 0011](adr/0011-art-with-relief.md)'s editing decisions and
[ADR 0013](adr/0013-authoring-and-runtime-graphs.md). In order, each planned
on its own:
- [x] **SVG import and the look editor.** Imported paths land in groups
  (DE-1); Properties edits a path's relief layers and material; a palette
  panel (DE-30); a preview light that follows the pointer, and the height,
  normals, and materials views (DE-50, DE-51); scene lighting in Properties
  (DE-42); a light tool (DE-40). Done when a brick and the paddle can be
  remade in the editor. The lit vectors experiment's second round found
  that hand-written coordinates give stiff art, and that a real test of the
  style needs an artist's SVG
  ([ADR 0010](adr/0010-render-policies.md#findings-round-2-a-character-with-a-matching-normal-map-2026-11-07)).
  Decided 2026-12-11: import is Flash's Ctrl+R (a composition in the
  Library, plus one instance on the edited scene), and the source SVG is
  kept as an editor-only asset. The Library gets sections: compositions,
  media (which ship), and sources (which don't).
  - [x] **Commands for compositions and assets** (`AddComposition`,
    `RemoveComposition`, `AddAsset`, `RemoveAsset`; removal refused while
    in use), with asset bytes travelling beside entries
    ([ADR 0004](adr/0004-commands-and-document-authority.md), section 6):
    `ToStage::PutAssets` (protocol v11), stores that only grow in the
    editor and the stage, and the bytes kept for crash recovery.
  - [x] **SVG import** (DE-1): File → Import… (Ctrl+R) makes a composition
    from an SVG and places an instance of it, in one undoable entry. The
    `backstage_svg` crate (usvg, editor only) maps groups to group nodes
    (transforms decomposed exactly) and each path to a shape node; linear
    gradients convert exactly; even-odd fills (`StyledPath.fill_rule`).
    The file is kept as a source asset (`AssetKind::Svg`, never
    published; `Composition.source`), and the Library lists compositions,
    media, and sources. Fixtures are compared with resvg's rendering.
  - [x] **Editor panels, settled** ([spec](specs/editor-panels.md),
    decided 2026-12-13): the timeline holds the outliner (no Layers
    panel), and its key area can be hidden (`EditorPrefs::hide_keys`); the
    Library lists production items (compositions, bitmaps, fonts, sounds);
    a new Imports panel lists the files behind them, what ships, and what
    uses each.
  - [x] **Materials and scene lighting:** `SetMaterial` (removal refused
    while in use), `SetNodeKind` (a node's art, never its kind), and
    `SetSceneLighting` commands; lighting in the document view (DE-42: the
    project's, or the edited scene's own); a Materials section in the
    Library (+ adds, Delete removes an unused one) and a material page in
    Properties (DE-30); Properties picks a shape's or text's material and
    edits its shared fields (EP-6). Materials go on whole nodes for now;
    regions wait for the material brush (DE-31).
  - [x] **Relief layers in Properties** (EP-15): a shape's layers listed
    in order; kind and measures edited; layers added from a path, moved,
    and removed, each a `SetNodeKind`. Drawing new lines waits for DE-21.
  - [x] **The preview light and views** (DE-50, DE-51): a light that
    follows the pointer (Ctrl+Shift+L), and the unlit, height, normals,
    and materials views, stepped through with Ctrl+L. Both are editor
    prefs mirrored to the stage (protocol v15); the renderer's light pass
    writes a channel instead of light for the channel views.
  - [x] **The light tool** (DE-40): the editor's first tool, in a tool
    strip at the stage's left edge (V, L; mirrored as `ToStage::Tool`,
    protocol v16). A click places a light, a drag sets its radius; lights
    show as suns with their radius and height as rings, pick over the art,
    and are edited in Properties.
  - [x] **The check:** remake a brick and the paddle in the editor (the
    drawing spec's acceptance table): `samples/remade.bs2d`, guarded by a
    golden image. Beside the game's own under the same lighting, both match
    (the paddle since 2026-12-18; the brick since its scroll could be carved,
    2026-12-25). What stood in the way became the steps below: zoom, fills
    and strokes, and grooves from lines.
- [x] **Stage zoom and pan** (EP-18): zoom at the pointer, pan, fit, and
  100%; entering a composition frames its art; handles and hit areas stay
  the same size on screen. The zoom is edit state the stage mirrors
  (protocol v17), and curves are flattened finer as it grows. A view bar at
  the stage's bottom right has the zoom and the preview light as a toggle.
  Entering a lit composition doesn't turn the light on by itself (decided
  2026-12-19), but in one without lights it stays on when the pointer
  leaves (DE-50).
- [x] **Edit points and bend edges** (DE-4): the Points tool (A) moves
  points, handles, and edges of a shape, imported art included; adds,
  deletes, and switches points between corner and smooth, by Alt or from the
  tool's options bar (EP-22). Relief layers made from the outline follow it.
  A relief bake took at most 4 ms a shape in the samples (release build), so
  a drag bakes in full, and coarsely only for shapes that would take over
  about 8 ms. Protocol v18; decisions in
  [ADR 0006's addendum](adr/0006-on-stage-editing.md#addendum-2026-12-22-editing-points).
- [x] **Fills and strokes in Properties** (EP-19): each path's fill and
  stroke, solid or gradient (stops, ends, or centre and radius), and the
  stroke's width, cap, join, and miter limit, each change one
  `SetNodeKind`. A new gradient fades the colour out across the path.
- [x] **Draw shapes and lines** (DE-2, DE-6): rectangle, ellipse, line, and pen
  tools in the tool strip. Done: each makes its own shape node, with the
  current fill and stroke, in one undoable entry.
  - [x] **Rectangle, ellipse, and line** (R, O, N), with the current fill
    and stroke in the tool's options bar: solid colours, since a gradient
    needs the shape's size and is given in Properties (EP-19). Protocol v19;
    decisions in the addenda of ADRs 0005 and 0006.
  - [x] **The pen** (P): a click places a corner, a drag a curve; the path is
    closed on its first point, or finished open. It's stage state until
    finished, then one entry. Protocol v20; decisions in the addenda of ADRs
    0005 and 0006.
  - [x] **The fill bucket** (K, DE-6): a click gives the path there the
    current fill, a solid colour, as one entry. Protocol v21; decisions in
    the addenda of ADRs 0005 and 0006. Gradients are a loose end.
- [x] **Grooves and ridges from lines** (DE-21, in part): Edit → Carve Lines
  into Shape moves the selected lines, drawn or imported, into the filled
  shape selected with them and carves each there, as one entry; Properties'
  "Groove from path N" does it for a line already in the shape. A groove
  starts at its stroke's width, follows its path's points, and is a ridge
  with a positive amount. Relief fields take hundredths. Decisions in
  [ADR 0006's addendum](adr/0006-on-stage-editing.md#addendum-2026-12-25-carving-lines).
- [x] **Cut and combine shapes:** Flash's cutting, without the accidents.
  Decisions in
  [ADR 0011](adr/0011-art-with-relief.md#cutting-out-and-drawing-modes-2026-12-25).
  Subtraction that stays live (DE-11) waits, since it changes the file format.
  - [x] **Cut Out and Combine** (DE-3): Cut Out (Shift+Delete), Union,
    Subtract, and Intersect in the Edit menu.
  - [x] **Drawing modes** (DE-7): Merge, Add, Cut, and Separate in the
    options bar. A merge that fails draws the shape as Separate and says so.
    Protocol v23; decisions in the addenda of ADRs 0005 and 0006.
- [x] **A right-click menu** on the stage, the outliner, and the Library
  (EP-25), with the commands it needs. Done: what EP-25 lists, each undoable
  and also reachable without the menu.
  - [x] **Cut, copy, paste, duplicate, select all, and stacking order**
    (EP-26), in the Edit menu and on keys.
  - [x] **Group** and ungroup (EP-27), on Ctrl+G and Ctrl+Shift+G.
  - [x] **The menu itself.** Protocol v25; decisions in
    [ADR 0005's addendum](adr/0005-edit-state.md).
- [x] **Keys on the timeline** (moved up from "Later", 2026-12-18): the
  break clips, the ball's squash, and the backdrop's surge are animations,
  and the editor can only key a transform by dragging on the stage. Done:
  animations added, named, and timed; keys of any property (colour and
  opacity included) added, moved, eased, and removed.
  - [x] **Pick, move, ease, and remove keys** (EP-28), on the timeline, by
    right-click, and from Edit → Keys. Decisions in
    [ADR 0005's addendum](adr/0005-edit-state.md).
  - [x] **Key any property** (EP-11, EP-29): each property's ◆ in
    Properties adds or removes its key at the playhead, and editing a keyed
    one sets a key there, as stage drags do. A node's row expands to one row
    per keyed property, so one property's keys can be moved and eased alone.
  - [x] **Animations** (EP-30): add, duplicate, rename, delete, and time
    them, and choose the default, in a menu beside the timeline's picker.
    One can't be made shorter than its last key or marker. Protocol v26;
    decisions in [ADR 0004](adr/0004-commands-and-document-authority.md),
    section 8.

### 0.1.0 so far
From here, work belongs to numbered releases ([releases.md](releases.md)).
- [x] **Making and placing compositions.** Compositions are added empty, made from the selection, renamed,
  removed, and placed from the Library, and Properties chooses which
  animation an instance plays.
  - [x] **Add, rename, and remove** them in the Library (EP-3). Protocol v27;
    decisions in
    [ADR 0004](adr/0004-commands-and-document-authority.md), section 10.
  - [x] **Place one from the Library,** by dragging it or from its menu (EP-3).
  - [x] **Make one from the selection,** with an instance in its place (EP-31).
  - [x] **Choose what an instance plays,** in Properties (EP-32).
- [x] **Play with game code** (PB-14). Early, because it's the least proven part. The project folder is a
  Rust project, with the code in `src/`
  ([ADR 0009's addendum](adr/0009-game-code.md#addendum-game-code-lives-in-the-project-2026-12-27)).
  What it needs from a downloaded editor is under "Game code from a
  downloaded editor" in 0.1.0. Web publishing with game code is in 0.2.0. In
  order, each planned on its own:
  - [x] **Play builds and runs the project's code,** with the project as
    edited, unsaved edits included. Play asks once per project folder first,
    and Save As copies the project's other files too. Tried with the brick breaker's code and
    `samples/brick_breaker.bs2d`.
  - [x] **Build progress and errors** (EP-34): a strip over the stage shows
    what compiles and for how long, with Stop. A failed build opens a window
    with everything cargo said, to copy whole for a coding agent, and a
    missing Rust says so and how to get it.
  - [x] **Add game code:** File → Add Game Code makes a starter game in
    the project (`Cargo.toml` and `src/`, from `games/starter`), pinned to the
    editor's engine version, and trusted without asking. An unsaved project
    is saved first.
  - [x] **`src` in the Library, opened in your code editor** (EP-33). We
    planned a small editor of our own, and dropped it 2026-12-28 (ADR 0009's
    addendum says why).
    - [x] The code files in the Library, and a choice of code editor.
    - [x] From a build error to its line in that editor.
  - [x] **What a coding agent needs** in the project folder (PB-15): a guide
    to the engine API (`AGENTS.md`, from `games/starter/guide.md`), and a
    generated list of the names code can use (`NAMES.md`: scenes, instances,
    clips, clocks, sounds, actions). It flags names used twice in
    a composition, since `Cx::find` sees only the first. The code is regular
    Rust, with no subset imposed.
  - [x] **Publish makes a game that runs,** on the platform it was
    published on: a folder with the program and its movie.
  - [x] **The brick breaker is a complete project,** with its code: a copy of
    `samples/brick_breaker.bs2d` opens, plays, and publishes anywhere.
- [x] **Text and fonts:** import a font, place text, and edit its words,
  font, size, weight, colour, and alignment.
  - [x] File → Import… takes a font into the Library, and Delete removes an
    unused one.
  - [x] A text's words, font, size, weight, colour, alignment, and digits in
    Properties.
  - [x] A Text tool (T), which brings a font to a project without one.
- [x] **The editor runs as an app:** it finds GTK's files in
  `Contents/Resources` by starting itself again with GTK's variables set
  (`backstage_tools/src/bundle.rs`), and gives cargo, games, and code editors
  the user's own back. `--version`, and the app ID `org.backstage2d.Backstage2D`.
- [x] **A script makes the app** (`scripts/bundle-macos.sh`), with an icon and
  licence notices, and a GitHub job started by hand (`macos-app.yml`) runs it
  and starts the editor with Homebrew out of reach.
- [x] **Licensing lands first** (PR #32, ADR 0014): downloads need a
  license, and the About dialog (0.1.0) declares it.
- [x] **A welcome screen** (EP-36) instead of the bounce sample when no
  project is given: New, Open…, and Open Sample.
- [x] **Ogg Vorbis on Symphonia's Ogg reader:** `symphonia-format-ogg`
  replaces the `ogg` crate and our pre-skip and end trimming (the Opus
  output gain moved into `symphonia-opus`, which gets the header), and
  `symphonia-codec-vorbis` decodes Vorbis through the same reader. The
  Opus output is unchanged bit for bit, so the golden audio passes as it
  was; Vorbis gets the same tests. The web player grew about 134 kB
  gzipped (ADR 0012's implementation notes).

## Next
[releases.md](releases.md) says what each release claims, what's in it, and
what proves it. This is the work itself, in order, each item planned when it
starts. Each milestone that ends with a template ships it as an original
sample, tested by recorded input replays (a world-state hash and golden
frames).

**Loose ends** are small gaps and follow-ups found while working on something
else, so they aren't lost in a conversation. Each says where it is and what
done looks like; the commit that fixes one deletes it. They're listed under
the release that fixes them, or "Later". One that loses work or breaks a
published game comes first, and goes out in a small release (0.1.1, say)
rather than waiting for the next numbered one.

### Beside 0.1.0: stage frames without copies
Moved forward from 0.8.0 (Kevin, 2026-12-30), for speed from the start, and so
the `unsafe` code is in use early. 0.1.0 doesn't wait for it. Why, how, and the
measurements: ADR 0002, "Option C on Linux".
- [ ] **Linux** (DMA-BUF):
  - [x] The stage's side: `backstage_share`, and the messages.
  - [x] The editor's side (`backstage_show`), falling back to the ring by
    itself, also while running. A line in the log says which way frames travel.
  - [x] On by default, except where GTK draws without the GPU.
    `BACKSTAGE_FRAMES=copied` forces the ring.
  - [ ] Frames at the screen's refresh rate while playing, not 60 a second
    (`FRAME_INTERVAL` in `backstage_stage`): 120 Hz and up.
- [x] **Windows** (Direct3D 12). Why, how, and the measurements: ADR 0002,
  "Option C on Windows: measured and started".
  - [x] The stage's side: it draws with Direct3D 12, and can share.
  - [x] The editor's side: GTK on the stage's GPU, and showing the textures.
  - [x] On by default where GTK draws with Vulkan. `BACKSTAGE_FRAMES=copied`
    forces the ring.
- [x] **macOS** (IOSurface). Why and how: ADR 0002, "Option C on macOS".
  - [x] The stage's side: private IOSurface-backed Metal textures in
    `backstage_share`, transferred as Mach send rights over a private
    parent-child Mach channel (`backstage_protocol::mach_ports`,
    `ShareIoSurface` / `SharedIoSurface`, protocol version 36). The kernel
    keeps in-flight surfaces alive until the editor opens them.
  - [x] The editor's side (`backstage_show`): `IOSurfaceLookupFromMachPort`
    with prompt `mach_port_deallocate`, OpenGL `GL_TEXTURE_RECTANGLE` to
    `GL_TEXTURE_2D` GPU blit with `GdkGLTextureBuilder`, releasing the stage
    slot only after the blit finishes (`glFinish()`), and falling back to the
    ring if GTK can't use it or draws without the GPU.
  - [x] On by default, except where GTK draws without the GPU.
    `BACKSTAGE_FRAMES=copied` forces the ring.

#### Loose ends
- **Shared textures are only tested on AMD and lavapipe** (noted 2026-12-30,
  `backstage_share/src/dmabuf.rs`). Vulkan wants a texture handed over formally to another
  process, which wgpu can't do, and a driver that keeps compression data could
  show wrong pixels without it. Done: `cargo test -p backstage_share --
  --ignored` passes on an Intel GPU and an NVIDIA one, or the handover is made.

- **Two graphics cards of different makers never share on Windows** (noted
  2026-12-30, `fast_gpu_driver` in `backstage_show/src/gpus.rs`), if Windows
  calls one the fast one and wgpu picks the other for the stage. The frames are
  copied, and GTK has moved for nothing. Done: the editor tells the stage which
  GPU to draw on (0.8.0's "A GPU preference").
- **The timeline redraws all its keys for every frame while playing** (noted
  2026-12-30, `queue_draw` in `backstage_tools/src/timeline.rs`), on the CPU,
  just to move the playhead. On the Yoga, maximized, with shared frames, the
  window showed 34 to 47 frames a second with it and 46 without. Done: only the
  playhead is drawn again.

- **Grid Paint says nothing when a lock stops it** (noted 2027-01-01,
  `paint_cell` and `erase_cell` in `backstage_edit/src/level_grid.rs`): a
  stroke over a locked tile, group, or root just does nothing. Done: the first
  one in a stroke shows a notice.

### 0.1.0: make a brick breaker

#### In the editor
The claim: a game's art, levels, and data are made in the editor, and its
logic is Rust that a coding agent can write from what's staged there. People
install Rust to run game code. In order, each planned on its own:
- [x] **The rest of the game's data:** new scenes and their transitions,
  input actions, clocks, and synths and songs. With each, take it
  out of what `games/starter/guide.md` says the editor can't make yet.
  - [x] Input actions and clocks (EP-39, EP-40)
  - [x] New scenes, the start scene, and transitions (EP-41)
  - [x] Synth sound effects (EP-42)
  - [x] Songs (EP-43)
- [x] **Level layouts:** Grid Paint tool (`G`, EP-44) places, replaces, and
  erases composition instances on a per-project `LevelGrid` saved in
  `EditorPrefs`; `Node.tags` are editable in Properties and stampable by the
  painter with derived used-tags chips and `NAMES.md` counts; `Cx::children`,
  `children_in`, `name`, `composition_name`, `tags`, and `has_tag` let game
  code read placed bricks and tags (`PROTOCOL_VERSION` 37).
- [ ] **Reordering and grouping in the outliner** (moved up from "Later",
  2026-12-28): drag rows in the timeline's outliner to reorder them and
  move them into or out of groups (`MoveNode` exists; stacking is menu- and
  key-only today, EP-26). The front layer is at the top now, and Ctrl+click
  and Shift+click select several (EP-7, EP-10); dragging is next.
- [ ] **The proof:** the brick breaker staged in the editor from an empty
  project, or something better in its place, then its logic written by a
  coding agent that can't see ours, in the engine's repository or the app.
  [How it's run, and what passes](releases.md#the-proof-of-010).
- [ ] **Quick rebuilds:** time Play after a one-line change to game code, on
  all three platforms, and tune the starter's dev build if it's slow (less
  debug info, a faster linker). Whether an interpreter is ever worth
  revisiting rests on this ([ADR 0009](adr/0009-game-code.md)).

#### The downloads
After the editor work, except the version and build ID, which can go early.
There's no public build before 0.1.0 (decided 2026-12-30: the Mac preview
planned the day before is dropped, and the Mac build comes with 0.1.0).
- [ ] **Version and build ID:** the version stays in the workspace's
  `Cargo.toml`, and a tag must match it. Every binary knows the commit it was
  built from, and the welcome screen, About, and `--version` show both, as
  `0.1.0 (ed6c47c)`; a build from a checkout says `dev`. On macOS,
  `CFBundleShortVersionString` and `CFBundleVersion` take only numbers, so
  `scripts/bundle-macos.sh` drops a suffix like `-alpha.1` and gives the
  commit count as the build number. Done: two builds can be told apart on
  each platform.
- [ ] **A design round,** before the packages are built:
  the whole editor looked at as one design. Open questions include whether
  tool options that change with the tool (EP-22) are the right model, and
  how commands are found: every one has a visible place, a button or a menu
  item that shows its key, and never only a key. Done: the decisions are in
  the editor-panels spec, with what they change listed here.
- [ ] **App identity:** the app ID `org.backstage2d.Backstage2D` (we own
  `backstage2d.org`, which Flathub verification needs). The icon comes from
  the site (`Backstage2D-site/public/favicon.svg`, the top-left logo; the
  director robot in `src/components/DialogueBox.astro` is the alternative),
  rasterized by a script into PNG sizes, `.ico`, and `.icns`. Also a
  `.desktop` file and metainfo, a version in every binary, and a
  `[profile.release]` with LTO, one codegen unit, and stripping. On
  Windows, the editor, the player, **and the stage** take
  `#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]`
  (release only, so `cargo run` keeps its console output). Without it on
  the stage, a windowless editor spawning it (`Supervisor::start`) makes
  Windows open a console for every stage start. Console tools the editor
  runs (like `cargo`) get `CREATE_NO_WINDOW`, as `appearance.rs` already
  does for `reg.exe`. Done: each platform's build shows the icon and the
  version, and Windows opens no console.
  Also a simpler drawing of the icon for 16 and 32 px, if its dashes and
  star blur there.
- [ ] **The welcome screen, finished:** the logo, the build ID, recent
  projects, the brick breaker (see Samples), and a link to more samples.
- [ ] **Samples:** the app carries the brick breaker's project (under 1 MB)
  beside the built-in one. Clicking it asks where to save a copy, then opens
  the copy, so no sample ever opens from a read-only bundle. Any others are
  zips on `backstage2d.org`, linked from Help, on a page for the editor's own
  version (`backstage2d.org/examples/v0.1/`, say), so an older editor never
  lands on samples saved in a newer format.
- [ ] **One resource folder per package:** the web player (and anything
  else bundled that isn't a binary) is found through one lookup:
  `web-player/` beside the executable in the Windows zip,
  `Contents/Resources/` in the macOS app (codesign rejects data in
  `Contents/MacOS/`), and `/app/share/backstage2d/`
  in the Flatpak, else the repo's
  `target/web/player` when run through cargo. Today
  `web_publish::find_runtime_dir` knows only the flat and repo layouts.
- [ ] **Help → About Backstage2D:** version, license (per ADR 0014), and the
  third-party notices. `cargo-about` covers every shipped binary's crates
  (editor, stage, player, and the web player's `backstage_web`), plus what
  Cargo doesn't see: the Atkinson Hyperlegible Next font (OFL), the bundled
  Adwaita icons, and the C libraries. The Windows zip and the DMG
  redistribute the whole LGPL C stack (GLib, Pango, Cairo, HarfBuzz,
  gdk-pixbuf, librsvg, GTK), so each release offers the exact source of
  the versions it bundles, not just links upstream. The Flatpak's GNOME
  runtime provides them itself. On macOS, check whether GTK puts About in
  the application menu before adding it to Help too. Settles the About part
  of the "Help menu is a stub" loose end.
- [ ] **Help → Report a Problem** opens a GitHub issue form that asks for the
  version, build ID, and system.
- [ ] **User docs:** a docs section (getting started, examples, publishing,
  and installing Rust once that's needed) lives in the repo, is published to
  `backstage2d.org`, and is what Help → Backstage2D Help opens (through
  `gtk::UriLauncher`, the portal, rather than spawning a browser). That
  settles the rest of the Help loose end. Two parts, planned as one set of
  docs (noted 2026-12-27):
  - **using the editor,** for people who never write code: drawing, relief
    and materials, animation, compositions, and publishing;
  - **the scripting API,** for people and coding agents: a guide and a
    reference. The agent guide under "Play with game code" comes first, and
    should share its source with these rather than become a second copy.
- [ ] **Game code from a downloaded editor:** part of the first release
  (decided 2026-12-27), planned with "Play with game code", which is done. Making a
  project and publishing a movie without code still need no Rust. To build
  game code:
  - users install Rust through **rustup** (on Windows its installer offers
    the Visual Studio Build Tools; on macOS it needs the Xcode command-line
    tools). The editor finds `cargo` on `PATH` or in the user's
    `.cargo/bin` (`%USERPROFILE%\.cargo\bin` on Windows; desktop launches
    often lack the shell's `PATH`), shows the version it found, and links
    to the docs' setup page when there's none.
  - a game crate outside our repo needs the engine crates. Today they're
    `publish = false` and found by workspace paths, so a release publishes
    them, or points Cargo at its git tag, or vendors their sources in the
    bundle (decided then). Tried 2026-12-26: a crate outside the repo builds
    against the engine as a Cargo git dependency. On Linux it needs the ALSA
    headers.
  - the Flatpak can't see the host's toolchain: it uses the Rust SDK
    extension (`flatpak-spawn --host` is the fallback), so its users needn't
    install Rust.
- [ ] **Windows: a portable zip** from `scripts/bundle-windows.ps1` (icon
  embedded, the web player beside it). It absorbs the "Nothing checks the
  Windows bundle on a clean machine" loose end. An installer (Inno Setup;
  MSIX needs signing) only if file associations or a Start menu entry
  become worth it. Unsigned for now: SmartScreen warns.
- [ ] **Linux: a Flatpak** on the GNOME runtime (GTK 4 included), downloaded
  from GitHub Releases like the other builds, with no Flathub or app stores
  yet (decided 2026-12-29): the first Linux package, and the only one for now, since it's the usual way to ship a GTK app and brings GTK and
  glibc whatever the distribution. We use nothing newer than GTK 4.14, so any
  supported runtime will do: 49 has GTK 4.20 and glibc 2.42, 50 has 4.22 and
  2.42, 51 has 4.24 and 2.44 (looked up 2026-12-29). Take the newest, and
  move on about once a year, when it goes out of support. Build it with
  GitHub's free `ubuntu-24.04-arm` runners for `aarch64`.
  It also carries what Publish needs, so that game makers install nothing
  more: Rust (its SDK extension) and the means to build games for an older
  glibc (see "A game published on a recent Linux" under Loose ends).
  Check that the editor, stage, and player work together in one
  sandbox (runtime files, shared memory, the loopback listener, which needs
  no network permission), and that projects, which
  are folders, open through the portal's folder chooser. A file opened
  through the portal grants nothing beside it, so File → Publish (PB-11),
  which writes the movie beside the project, asks where when it can't; and check that saving (a temporary file, then a
  rename) works through the document portal.
  It's also how we plan to reach **Googlebooks** (a target, decided
  2026-12-27), since it brings its own glibc: build it for `x86_64` and
  `aarch64` (Intel and Snapdragon models), and check on a real one that
  Flatpak runs in Apps Lab and that the stage gets the GPU. If it doesn't
  run there, build a package in a Debian 13 container instead.
- [ ] **macOS: an `.app` in a DMG**, arm64 only: the three binaries,
  Homebrew's GTK relocated into `Contents/Frameworks` with rewritten install
  names, and an `Info.plist`. Like the other packages, it bundles GTK's
  compiled schemas, pixbuf loaders (librsvg), and icons in
  `Contents/Resources`, and points GTK at them (`GSETTINGS_SCHEMA_DIR`,
  `GDK_PIXBUF_MODULE_FILE`, `XDG_DATA_DIRS`), since Homebrew's libraries
  have `/opt/homebrew` paths built in: a Mac with Homebrew would hide the
  gap. Check that the stage doesn't get its own Dock icon. Ad-hoc signed
  for now; Developer ID signing and notarization come in 0.9.0. The app itself
  is done; what's left is the DMG, and trying it on a Mac with a GPU:
  the stage, Play, and Publish.
- [ ] **Releases on tags:** pushing `v*` builds all three packages, plus the
  web player once (shared by them). In a release, the brick breaker
  sample's `Cargo.toml` names the engine by the release's tag, not `main`. Each package is smoke-tested by
  starting the editor from it, then uploaded to a draft GitHub Release.
  Hosted macOS runners have no Metal GPU, so there the smoke test starts
  the editor without a stage or project (proving the relocated GTK, its
  schemas, and the app's startup), and the stage and player are checked by
  hand on the M5 MacBook before the draft is published. Release notes: the
  workflow drafts them from `git log <previous tag>..<tag>` commit subjects
  (our commits are descriptive sentences), then someone edits the draft
  before publishing. Each release links the tagged source, which the GPL
  editor's downloads need (ADR 0014). Done: a tag produces a draft release
  that installs and starts on all three platforms.
- [ ] **An update notice** (EP-37; the editor's side is built, 2026-12-30, and
  the file goes on the site with 0.1.0): at most once a day, and only if the user agreed
  (a checkbox on the welcome screen and in Preferences, off until it's
  ticked), the editor reads a small file on our own site,
  `https://backstage2d.org/releases/latest.json` (the newest version and
  its page), and shows a button that opens that page. It never downloads or
  installs anything, sends nothing but the request, and stays quiet offline.
  Our site rather than GitHub's API (decided 2026-12-30): the address is built
  into every copy, and it's one we own, wherever the downloads move. The file
  is updated when a release is published, small ones included: by hand at
  first, then by the release workflow. The system's `curl` makes the request,
  so the editor has no network code of its own.
- [ ] **The website** (its own repository) gets the download, docs, and
  samples pages.

#### Loose ends
- **A web bundle that fails in Chrome only warns in CI** (noted 2027-01-01,
  `continue-on-error` in `.github/workflows/web.yml`), until software WebGPU
  has proved steady on GitHub's runners. Done: after about 20 passes in a row
  on `main`, the step fails the job.
- **A quick second edit to a scene's transitions can miss** (noted
  2026-12-30, from the review of #119; `place` in `scenes.rs` in
  `backstage_tools`): transitions have no IDs, so an edit made before the
  stage has answered the last one finds its transition by what it was. After
  a reorder, removing one of two identical transitions can take the other
  one, and an edit just after "From any scene" is switched is dropped. Done:
  each edit reaches its own transition, by an ID (a format change) or by
  following the edits still waiting.
- **A sound's sources can't be added or removed in the editor** (noted
  2026-12-30; `sounds.rs` in `backstage_tools`): a sound can pick one of
  several at random each time, but only the first synth is edited. Done:
  sources are listed, added, and removed, and each synth among them is edited.
- **A note's loudness can't be set in the editor** (noted 2026-12-30;
  `song_editor.rs` in `backstage_tools`): files can give each note a
  `velocity`, which moving a note keeps, but new ones are all as loud as their
  instrument. Done: the picked note's loudness can be set.
- **The song editor's rows and grid need a pointer** (noted 2026-12-30;
  `song_editor.rs`): the instruments and the fields can be reached by keyboard,
  but picking, placing, and moving patterns and notes can't. Done: arrow keys
  pick and move them.
- **Listen hasn't been tried on Windows or macOS** (noted 2026-12-30;
  `listen.rs` in `backstage_stage`): on Linux it opens the default device from
  a thread of its own. Done: a sound is heard from the editor on both.
- **Pressing a key for an action hasn't been tried on Windows or macOS**
  (noted 2026-12-30; `pressed_key` in `backstage_tools/src/actions.rs`):
  the tables of GTK's key numbers there come from the systems' own lists.
  Done: a letter, an arrow, and a right-hand Shift are each named right on
  both, and what a layout that isn't US does on Windows is known.
- **Two ways to lose an asset's bytes or a save aren't tested** (noted
  2026-12-26; `WorkingCopy::save_to` and `restore` in
  `backstage_tools/src/working_copy.rs`). `tests/crash.rs` crashes the editor
  before or after a save, never partway through one. And unsaved edits kept
  for one document read its opened assets from the project folder, where a
  later session may have replaced them. Done: the test does both, and restore
  either finds the right bytes or says they changed.
- **A project's assets must fit in one message to the stage** (noted
  2026-12-29; `ToStage::Load`, and `Supervisor::send`, which drops the
  error). Importing refuses what would pass `MAX_ASSET_BYTES` (48 MiB), but
  a project opened with more, from game code or put together by hand, gets a
  stage that never loads. Done: assets travel in as many messages as they
  need, with no limit of their own, and a message that can't be sent is
  reported.
- **A published game leaves out shared libraries its crates build** (noted
  2026-12-28; `Destination::write` in `backstage_tools/src/game_publish.rs`):
  Play finds them in the build folder (`BuiltGame::libraries`), but Publish
  copies only the program, so a game with a crate that bundles an SDK, say,
  won't start elsewhere. Crates that link statically, which is most, are
  fine. Done: the libraries the program needs go in the folder, and it finds
  them there.
- **A game published on a recent Linux won't start on an older one** (noted
  2026-12-28; documented in `games/starter/guide.md` and PB-14): it needs a
  glibc as new as its author's (2.44 from Fedora 45; Debian 13 has 2.41).
  Decided 2026-12-29: build against an older glibc. Publish builds with the
  author's own cargo and linker, so an older image in our CI doesn't cover it.
  The Flatpak's runtime is no older (glibc 2.42 or 2.44), so building inside it
  isn't enough: the Flatpak includes the linker and the older libraries
  (decided 2026-12-29). To settle then: which linker (try Zig's first, which
  can target a glibc version, untried so far), where the older libasound to
  link with comes from, and which version. Done: a game published
  on Fedora starts on the oldest distribution we name.
  (Windows' counterpart, the Visual C++ runtime, is left to game makers'
  installers and only documented, decided 2026-12-29: Publish neither ships
  it nor links it in.)
- **Nobody has published a game by hand on Windows or macOS** (noted
  2026-12-29): CI builds and tests the code there, but opens no window. Done:
  `samples/brick_breaker.bs2d` is copied, published, and played on a Windows
  laptop and the Mac, and on Windows the message box is seen once (run the
  game without its `game.bs2m`).
- **A published game that panics closes without a word on Windows** (noted
  2026-12-28; `show_without_console` in `backstage_player/src/lib.rs`): the
  message box is for errors the player returns, and a panic, in game code
  say, still goes to a stderr nobody sees. Done: it's shown too.
- **A published game contains its author's folder names** (noted 2026-12-28;
  `games/starter/src/main.rs`): `env!("CARGO_MANIFEST_DIR")` puts the
  project's full path, which often has the user's name, in the program, and
  the compiler adds source paths for panic messages. Done: neither is in a
  program that Publish made.
- **On macOS a published game is a plain program** (noted 2026-12-28): Finder
  opens it in Terminal, and without a signature Gatekeeper blocks a
  downloaded one. Done: Publish makes an `.app` there, with an icon, and the
  docs say what signing it takes.
- **A published game carries its fonts' licences only inside the font files**
  (noted 2026-12-29; `game_publish.rs`, `web_publish.rs`): saving puts the
  default font's OFL beside it in the project, but publishing copies no
  licence, and the one in the font's own data is packed in the movie, where a
  player can't easily read it. Done: the published folder has the licences of
  the fonts it carries.
- **A game's first build can use the wrong Rust when cargo started the editor**
  (noted 2026-12-29; `use_the_projects_toolchain` in
  `backstage_tools/src/game_build.rs`): with `RUSTUP_TOOLCHAIN` removed and
  cargo run directly, rustup picks `rustc` by the folder of the crate being
  compiled, and `hound`'s names Rust 1.40, which can't build it.
  `the_starter_builds` fails that way when `hound` isn't compiled yet. An editor
  started any other way is fine. Done: the project's own choice of toolchain is
  used for every crate.
- **Nothing checks the Windows bundle on a clean machine**
  (`scripts/bundle-windows.ps1`): it copies only the GTK DLLs its own PE
  import reader finds, so a parsing gap shows up only as a missing DLL on
  someone else's machine. Done: Windows CI builds the bundle and starts the
  editor from it with GTK's folder off `PATH` (a smoke mode that exits on
  its own), or the script copies every DLL in GTK's `bin` and the reader
  goes.
- **The Mac app reads Homebrew's translations of GTK** (noted 2026-12-29;
  `scripts/bundle-macos.sh`): GTK's folder for them is built in, with no
  setting, so on a Mac that has Homebrew's GTK its `gtk40.mo` is read. It's only
  text, and without Homebrew GTK's own words are in English. Done: the app brings
  the translations, and uses them.
- **Help menu is a stub** (`help_menu_sections` in
  `backstage_tools/src/app.rs`): `app.help` is unregistered, so Help →
  Backstage2D Help is always disabled, and there's no `app.about`
  (ADR 0001's parity note; `app.preferences` is wired). Done: each opens
  something real on every platform, or the item is gone.
- **The breadcrumb can't be read over a dark stage**
  (`crumbs` in `backstage_tools/src/app.rs`, and its CSS): "Stage ›" is
  dark text with nothing behind it. Done: it has a backing, as the status
  line has, seen in a headless session over dark and light stages.
- **Quick presses of a number's + and − don't all count** (noted 2026-12-26,
  the fields in `backstage_tools/src/properties.rs`): in a headless session,
  14 presses 250 ms apart changed Scale X by 3 to 5 steps, before and after
  Properties learned to key; at 600 ms all count. The cause isn't known; the
  field being shown again when each edit is committed is a suspect. Done:
  every press counts.
- **Ctrl+Z with nothing to undo is sent anyway** (`AppMsg::Undo` and
  `AppMsg::Redo` in `backstage_tools/src/app.rs`): the stage rejects it and
  the status line says "Edit rejected: nothing to undo", although the
  buttons are disabled. Easier to hit now that view toggles aren't
  undoable. Done: the editor sends neither when the document can't
  (`Document::can_undo`, and its redo counterpart), with a test.
- **An imported file nothing uses can't be removed** (noted 2026-12-27,
  `backstage_tools/src/imports.rs`): deleting an imported composition leaves
  its SVG in Imports as "unused". Done: Delete there removes a file nothing
  uses, as one undoable entry (`RemoveAsset` exists).
- **Old game builds are never cleaned up** (noted 2026-12-28; `target_dir` in
  `backstage_tools/src/game_build.rs`): each project with code gets a build
  folder in the cache (about 2 GB for the brick breaker), which stays when
  the project is moved or deleted. Done: the editor removes folders whose
  project is gone or that haven't been built in for a while.
- **The editor's fields smoke test fails on a busy machine** (noted
  2026-12-29; `SmokeCheckField` in `backstage_tools/src/app.rs`): it checks
  each input after a fixed wait, and failed once in CI while another test was
  compiling. Done: it waits for the edit it expects, up to a limit.

### 0.2.0: games that create things
- [ ] Spawning and destroying instances from game code; timers. Spawning
  must never hitch: instances reuse preallocated slots. A reusable pool
  that game code can use directly (for particles, say) is worth weighing
  then, and could replace the brick breaker's pre-authored ball and drop
  pools (noted 2026-12-10).
- [ ] A seeded random generator in the engine (the template uses a 7-bag).
- [ ] The template: a next-piece queue, title and end screens. Reference
  for the rules: the user's AS3 clone (`unfocus-games/trunk/Blocks`).
- [ ] **Gamepads** (GR-34).
- [ ] **Web builds with game code** (PB-14): Publish for Web includes a
  project's code. It needs the `wasm32-unknown-unknown` target and
  `wasm-bindgen-cli` at exactly `Cargo.lock`'s `wasm-bindgen` version
  (`scripts/build-web.sh` checks it).
- [ ] **Importing sound files** (EP-5): File → Import… takes a WAV, Ogg Opus,
  or Ogg Vorbis file (what the player decodes today) into Imports, and makes a
  sound in the Library that plays it, in one undoable step. A file the player
  couldn't play is refused, with the reason. Editing that sound (volume,
  variation, bus, looping) uses what 0.1.0 made for synths and songs.
- [ ] **The proof:** the template, with at least one sound imported from a
  file.

#### Loose ends
- **A game stays on the engine version it was started with** (noted
  2026-12-28; `backstage_tools/src/starter.rs`): Add Game Code pins the
  editor's engine in the project's `Cargo.toml`, and a newer editor doesn't
  notice an older pin. Its movies may then be too new for the game to read.
  Done: Play says when the two differ and offers to update the pin.
- **A damaged Vorbis file can stop the web player** (noted 2026-12-27; `ogg` in
  `backstage_audio/src/decode.rs`): Symphonia 0.6.1 panics on some damaged
  files (`lookup1_values` in both its Ogg and Vorbis crates,
  `synthesize_codewords`, and `render_line`; the files are in
  `backstage_audio/tests/fixtures/fuzz/`). `decode_within` catches it, but
  `wasm32` can't catch a panic. All are reported upstream. On 2026-12-27
  Symphonia's `main` had fixed `synthesize_codewords`
  ([#589](https://github.com/pdeljanov/Symphonia/pull/589)); `lookup1_values`
  ([#622](https://github.com/pdeljanov/Symphonia/issues/622)) and `render_line`
  ([#658](https://github.com/pdeljanov/Symphonia/issues/658)) had fixes
  proposed. Don't use AI to write to them: their guidelines rule it out. Done: a
  release we use has all three; then `CAUGHT` in
  `fuzz/fuzz_targets/sound.rs` goes.

### 0.3.0: draw with depth
Vector art at high resolution, with relief editing done right. The brick
breaker's art looks makeable without these, by hand and more slowly; one that
0.1.0's proof turns out to need moves there.
- [ ] **Pull regions up and down** (DE-20), with a profile that sets the
  shape, and relief that re-bakes fast enough to follow the pen (DE-26).
- [ ] **Holes and the shape builder** (DE-5): click a hole to select,
  move, or delete it whole; drag across regions to join or remove them.
- [ ] **The pressure brush** (DE-10): stylus input (pressure, hover cursor
  preview, barrel buttons, eraser) in the protocol, tried on both a pen
  laptop and off-screen tablets (with a diagnostic input-log mode for remote
  testers across Wayland, macOS, and Windows). Two-finger pan and zoom on a
  touchscreen came with EP-18; rotating the canvas (with a non-touch binding
  as well as two-finger touch) and pen-button modifiers (the rest of DE-9)
  go here.
- [ ] **Vector relief brushes** (DE-22, DE-22a): raise, lower, smooth, and
  pinch, with strokes kept as an editable stack and replayed at bake. Builds
  on the pressure brush.
- [ ] **Surface layers and shading to normals** (DE-28, DE-29): the glass
  and bronze looks become authored.
- [ ] **Features and expand** (DE-70, DE-71): repeat, scatter, shatter;
  the backdrop and the break clips.
- [ ] **The proof:** the brick breaker's art that's made in code today (the
  backdrop, the bricks' relief), redrawn in the editor.

#### Loose ends
- **Relief looks soft zoomed far in** (`TEXELS_PER_UNIT` in
  `backstage_render/src/relief.rs`): relief is baked at 2 texels a stage
  unit whatever the zoom, so at 1000% its edges blur over several pixels
  while the art stays sharp. Done: a zoomed-in stage bakes what it shows
  finer, without a hitch while zooming (with DE-26's coarser bake while
  dragging), or the softness is accepted as what the game shows.
- **A light's rings can't be dragged** (`backstage_stage/src/main.rs`,
  DE-40): radius and height are set by the placing drag or in Properties.
  Done: dragging a selected light's ring sets its radius (and the dashed
  one its height), as one committed entry, with a stage protocol test.
- **An import's origin is the file's corner** (`backstage_svg`,
  `backstage_tools/src/import.rs`): the composition's (0, 0) is the SVG's
  top left, so a piece turns and scales about its corner, where the game's
  art is centred. Moving every node by hand is the only way round it. Done:
  an imported composition's origin can be put at its art's middle, at
  import or after, as one undoable entry.
- **Imports can't re-import or replace a file**
  (`backstage_tools/src/imports.rs`): rows are listed only. Done: a
  changed SVG can be re-imported into its composition, and any file
  replaced with new bytes under a new asset ID (ADR 0004: an ID always
  names the same bytes), with the editor-panels spec's open question on
  edited compositions settled first.
- **A line of many contours carves into as many relief layers**
  (`grooves` in `backstage_edit/src/outline.rs`, DE-21): an inscription
  drawn as one path gets a layer a stroke, and Properties edits their widths
  and amounts one at a time. Done: the layers along one path can be edited
  together, each change one entry, with tests.
- **Lines in a shape aren't cut with it** (`reshaped` in
  `backstage_edit/src/combine.rs`, DE-3): a carved scroll's stroke still
  crosses a hole cut through its body. Done: open contours are cut where they
  cross the hole, their grooves with them, with tests.
- **A shape cut in two stays one node** (`combine_shapes` in
  `backstage_edit/src/combine.rs`, DE-3). Done: an Edit command makes each
  separate piece, holes kept, its own node, as one entry, with tests.
- **A merge can leave a ring of the cut shape's stroke** (`merge` in
  `backstage_edit/src/draw_into.rs`, DE-7): the stroke runs round the new
  hole too, and shows beside a new shape whose own is narrower. Done: in a
  merge, a cut shape is stroked only along its old edges, with tests and a
  golden.
- **Gradients can't be dragged on the stage** (`paint.rs` in
  `backstage_tools`, EP-19): a gradient's ends are numbers in Properties.
  Done: a selected shape's gradient shows its ends (or centre and radius) as
  handles on the stage, each drag one committed entry, with a stage protocol
  test.
- **The Bucket paints solid colours only** (`fill_path` in
  `backstage_edit/src/edit.rs`, DE-6): the current fill has no gradient, so
  a click replaces one with a colour. Done: the current fill can be a
  gradient, chosen in the options bar, and the Bucket fits it to the path
  clicked as Properties does (`set_kind` in `backstage_tools/src/paint.rs`),
  with a stage protocol test.
- **The Bucket fills a path's open contours along with its closed ones**
  (`fill_path` in `backstage_edit/src/edit.rs`, DE-6): a fill belongs to the
  whole path, so filling a closed outline also covers an open curve stored in
  the same path (imported art can have these). Done: only the closed contours
  are filled, the open ones moving to a path of their own with the same
  stroke and with relief kept, in one undoable entry, with tests.
- **An open path can't be continued** (`backstage_stage/src/pen.rs`, DE-2):
  the pen only starts new paths. Done: with an open path selected, a press
  on either of its ends goes on from there, finishing as one entry that
  changes that shape, with a stage protocol test.
- **Shift and Alt wait for the pointer to move** (`on_pointer` in
  `backstage_stage/src/main.rs`): pressed or let go during a drag held
  still, they change the preview only at the next move. The drawing tools
  count them at the release; moves, handles, and points commit the last
  move's. Done: a modifier's change reaches the stage as a move does, so
  every drag shows and commits what's held, with a stage protocol test.
- **No marquee around points** (`press_points` in
  `backstage_stage/src/main.rs`): several points are selected one Shift-click
  at a time. Done: with the Points tool, a drag from empty space selects the
  points inside it (Shift adds).
- **A paste in another composition can land out of view** (noted
  2026-12-25; `paste_nodes` in `backstage_edit/src/arrange.rs`): it keeps its
  coordinates, but a composition's art often sits round its origin and the
  stage's doesn't, so a ball from the stage's middle lands far from the
  Blinker's eye. It's selected, but not seen. Done: a paste that would be
  outside the view goes to its middle.
- **A new group's pivot ignores the size of text, bitmaps, and instances**
  (noted 2026-12-25; `bounds` in `backstage_edit/src/arrange/group.rs`): that
  crate can measure only paths, so the others count as their pivot points,
  and a group of them may turn about a point off its middle. Done: the pivot
  is the middle of the box the stage draws around the group.

### 0.4.0: HD bitmaps, then pixel art
- [ ] **Bitmap and pixel drawings** with raster channel layers, map import
  with the green flip, and PNG export (DE-27, DE-80, DE-81). High-resolution
  painted art comes first, with the same relief tools as vector art; pixel mode
  follows.
- [ ] Bitmaps, sprite sheets, and the cached and baked render policies;
  render layers (a pixel-art world under vector UI) (ADR 0010).
- [ ] Named channels and channel layers (ML-50, ADR 0010, shaped by the
  experiment). The final remapping pass goes with perception modes, in Later.
- [ ] **Sound assets as they're sold** ([ADR 0012](adr/0012-audio.md); Ogg
  Vorbis is done):
  - [ ] **Format features:** Symphonia's probe replaces the 4-byte check, and
    each decoder (Opus, Vorbis, later FLAC or MP3) sits behind a Cargo
    feature of `backstage_audio`, forwarded by `backstage_player`. A game
    turns off the formats it doesn't use, publishing checks a project's
    sounds against the formats its build has (an error, never silence), and
    the generic web runtime keeps every format. Features only add up across
    the dependency graph, so the default turns them all on. Measure each
    decoder's size in the wasm bundle first.
- [ ] **The proof:** a lit, painted HD character beside vector art, and a
  small pixel-art scene.

### 0.5.0: characters that move
- [ ] **Animated drawings**, below.
- [ ] **State machines** (inputs, states, transitions, blend spaces,
  listeners), with a graph panel and a simulate preview.
- [ ] **Editor facets:** the panel under the stage follows what you
  entered. Includes the director graph panel (until then
  a scene's transitions are a list in Properties, EP-41). (Entering by double-clicking on the stage: done 2026-12-24.)
- [ ] **The proof:** one character that idles, runs, and jumps.

#### Animated drawings
A drawing's points animated, as Flash animated a vector layer apart from an
instance (decided 2026-12-22, while planning DE-4; until then a drawing is a
still, and what's animated is the node or instance that holds it). It
starts with an ADR, building on
[ADR 0011](adr/0011-art-with-relief.md#animation-with-care)'s deformers and
[ADR 0010](adr/0010-render-policies.md)'s policies. What's settled:
- **Two kinds of animation:** points are keyed on the drawing; transforms,
  opacity, and colour on the node or instance.
- **Every key of a drawing has the same points.** Flash didn't ask for that,
  and guessed what became what. Here adding or deleting a point does it in
  every key. A tween between unrelated drawings is an authoring tool that
  matches them up first (DE-62).
- **Blended at the time that's drawn,** so the frame rate can change at
  runtime; publishing stores keys, not frames.
- **State machines** choose which animation plays and blend from one to
  the next. Two animations of one drawing can blend, since they share its
  points; between two drawings a transition cuts or crossfades.

To decide in the ADR:
- [ ] Which policies moving points get, with sensible defaults rather than
  every combination: live vector unless told otherwise, frames baked at
  publish as a choice; still art drawn many times is what caching is for.
- [ ] Relief on moving points: a bake takes milliseconds a shape, too long
  for every frame of a game.
- [ ] How keys of a drawing are stored, and edited with the Points tool at
  the playhead.

#### Loose ends
- **Flipbook drawings' points can't be edited** (`Target::of` in
  `backstage_stage/src/points.rs`): the Points tool takes shape nodes only.
  Done: it edits the drawing shown at the playhead, with a stage protocol
  test.
- **Flipbook drawings' paints can't be edited** (`PaintSlot::build` in
  `backstage_tools/src/paint.rs`): Properties shows a shape's fills and
  strokes only. Done: it edits the drawing shown at the playhead, with tests.
- **Flipbooks have no material picker** (`MaterialSlot::build` in
  `properties.rs`): shapes and text get one; a flipbook's drawings can name
  materials in RON but not in the editor. Done: a flipbook's picker sets
  every drawing's paths (or the shown drawing's, decided then), with tests.
- **The playhead can't sit at the end of a looping animation** (noted
  2026-12-26; `Playhead::local` in `backstage_tools/src/timeline.rs`): it
  wraps to 0 there, as playback does, so ◆, the fields in Properties, and
  drags on the stage can't reach a key at the very end. The timeline can
  still move, ease, and delete it. Done: scrubbing to the end shows and
  edits the end, in the editor and on the stage alike.
- **Nothing takes the playhead to a key** (noted 2026-12-26, `timeline.rs`
  in `backstage_tools`): it lands on a key off the time grid only by chance,
  and ◆ then adds one beside it. Done: commands for the previous and next
  key.
- **Markers can't be edited** (noted 2026-12-26, `timeline.rs` in
  `backstage_tools`): the timeline doesn't show an animation's markers, though
  one can stop it being made shorter. Done: markers are shown, added, named,
  moved, and removed there.
- **An animation's end can't be dragged** (noted 2026-12-26, the ruler in
  `backstage_tools/src/timeline.rs`): its duration is typed in the menu. Done:
  dragging the end on the ruler sets it, with the same limit.
- **Custom ease curves can't be made in the editor** (noted 2026-12-26,
  `keys.rs` in `backstage_tools`): the menus set hold, linear, and the three
  presets; a cubic Bézier in the file is kept and played. Done: a curve
  editor for the picked keys.

### 0.6.0: platformers
- [ ] Tilemaps and tile collision; a kinematic character controller.
- [ ] A camera that follows.
- [ ] The template.

### 0.7.0: worlds
- [ ] Sorting by y; room transitions (camera snaps and scene changes).
- [ ] Persistent world state and saves.
- [ ] Dialogue and menus (text layout, UI listeners). Several lines of text
  are laid out with Parley; Taffy is a candidate for menus that resize
  ([ADR 0010](adr/0010-render-policies.md), "Several lines").
- [ ] A tile painter in the editor, from the brick breaker's level painter.
- [ ] The template.

### 0.8.0: fast and small
- [ ] **Compiling the runtime graph** at publish (ADR 0013): static
  subtrees folded, identity opt-in, the same picture compiled and
  uncompiled.
  Trimming art hidden under opaque shapes, and joining shapes that look the
  same, belong here, where the publisher can do them without the artist
  giving up editable parts. Decided 2026-12-25: no editor tools for either,
  nor a stage view of what art costs to draw. They'd ask artists to fix by
  hand what publishing is meant to handle, going by costs the published game
  won't have.
  If drawing cost needs watching, measure it on the published movie, in the
  player or a test tool.
- [ ] **Baked relief in published games** (ML-34), rather than baking at load.
- [ ] **A smaller or faster movie payload** (PB-6), if the templates need it.
- [ ] **Lit 1080p at 60 Hz on integrated graphics** (ML-54): 18 ms in the
  experiment.
- [ ] **The proof:** all four templates hold 60 Hz on the target laptop.

#### The editor's own drawing
Asked for by Kevin, 2026-12-30: one GPU for the whole editor, chosen by the
user; Vulkan for GTK; and stage frames that stay on the GPU. The design and what's
known are in [ADR 0002](adr/0002-stage-process-isolation.md), "One GPU, and
frames that stay on it". In this order; any of it can go out earlier, in a
small release.
- [ ] **Measure first,** with throwaway changes that aren't merged. On the Yoga, on Windows
  and Linux, playing the bouncing ball and the brick breaker, at the default
  size and maximized at 4K:
  - Where GTK's time goes, with Cairo and with OpenGL: the stage's frame, or
    the rest of the window. Compare playing as usual, the same frame shown
    again and again, and the panels updating with no stage frame.
  - The stage on each GPU: frames a second, time to draw, and to read back.
  - Battery use while playing, on each GPU.
  - Moving a 4K frame from one GPU to the other, against sharing it on one.
  - The ring with one copy fewer: the GPU writes the frame straight into the
    ring's memory (ADR 0002, "Shared memory"). On the Intel GPU and on the
    GeForce.
  - The copies on the slowest Mac we can borrow, since we've only timed an
    M5 Max.

  Speed on Windows is measured (ADR 0002). Left: battery use, the ring with
  one copy fewer, Linux, and the Mac.

  Written down in ADR 0002, with what each later step could save at most. A
  step that can't save enough to notice is dropped.
- [ ] **One GPU for the whole editor** (EP-38): the stage draws on the GPU
  that GTK uses, instead of always asking for the fast one. On the Yoga on
  Windows that's slower, on either GPU (ADR 0002): measure one against two
  again once frames are zero-copy, and decide then.
- [ ] **A GPU preference** (EP-38), for computers with more than one.
- [x] **Vulkan for GTK on Windows:** twice as fast as Cairo maximized (ADR
  0002). Windows draws the title bars, and menus are flat, since Vulkan has no
  transparency there. CI and the bundle have a GTK built with it.
- Zero-copy stage frames moved up, to "Beside 0.1.0" (2026-12-30).

**Not planned:** the stage and GTK on different GPUs as a choice. Kevin's call
(2026-12-30): only if moving frames between them turns out cheap, and probably
not worth the work even then.

#### Loose ends
- **The editor allocates a new buffer for every stage frame** (noted
  2026-12-27; `FrameRing::read` in `backstage_protocol`, called from
  `backstage_tools/src/supervisor.rs`): at 4K that's 33 MB, and its page
  faults cost 1 to 2 ms a frame on x86 (ADR 0002, "Faster frame copies").
  Done: buffers are reused once GTK lets go of them, or zero-copy frames
  have replaced the ring.
- **`thousands_of_nodes_are_grouped_at_once` can take over its 3 s** (noted
  2026-12-26, `arrange/group.rs` in `backstage_edit`): it took 3.3 to 4.5 s on
  the dev host, on `main` too. Done: grouping is faster, or the test measures
  something that doesn't depend on the machine's speed that day.

### 0.9.0: freeze
No new features.
- [ ] **Settle the formats and the game API:** what 1.x promises to keep
  opening and compiling, written down, with a test for each.
- [ ] **Signed builds:** Developer ID signing and notarization on macOS, and
  code signing on Windows.
- [ ] **The docs, finished,** and a beta with people outside the project.

#### Loose ends
- **Playing a hostile movie isn't fuzzed** (noted 2026-12-27, `fuzz/`): the
  targets stop once a file has loaded. Bitmaps and fonts, which the renderer
  decodes, and `step` and `evaluate` over a strange but valid project, aren't
  covered. Done: a target for each, or a reason here not to.
- **A small SVG can still take gigabytes through markers or `use`** (noted
  2026-12-27; `import` in `backstage_svg/src/lib.rs`): usvg copies a marker's
  content to every vertex it's drawn at, so 60 KB (1,000 shapes, 16,000
  vertices) took over 3 GB, and 941 bytes of `use` elements that double took
  860 MB (usvg stops at a million nodes). Only the editor imports SVG. Done: the
  expanded size is estimated first, and a file past a limit is refused.

### 1.0.0: stable
- [ ] Projects, movies, and game code written for 1.0 work in every 1.x; all
  four templates ship; no known bug loses work.

## Later
Not needed for 1.0.
- **Linux: an AppImage,** if people ask for one (moved here 2026-12-29: the
  Flatpak comes first). It would bundle GTK, its loaders, schemas, and icons,
  and leave Mesa, the Vulkan loader, libasound, and the Wayland libraries to
  the host. It uses the host's glibc, so all of it has to be built on the
  oldest distribution it should run on, GTK included (Fedora 45's needs glibc
  2.43). The variables `AppRun` sets for the bundled libraries
  (`LD_LIBRARY_PATH`, `GSETTINGS_SCHEMA_DIR`, `GIO_MODULE_DIR`, …) must not
  leak into host programs the editor starts (`cargo`, a browser).
- **Frame generation** (Kevin's idea, 2026-12-30): the GPU makes up frames
  between finished ones, for games whose lighting or effects are too heavy to
  draw at the screen's rate. Real in-between frames come first
  (`World::looking_ahead`). Measure the input delay it adds, and how hard edges
  look, before building it.
- A point-and-click template (whenever convenient; UI uses the same
  listeners)
- Sequences: multitrack timelines that drive instances, the camera, audio,
  and events
- **Long recorded music** (ADR 0012), when a game has some and web load
  times are measured: first decode music lazily when a scene needs it,
  then stream it (a worker thread natively, decoding ahead each frame on
  the web), with `LOOPSTART`/`LOOPLENGTH` loop points
- **Free fonts from inside the editor** (Kevin, 2026-12-29): find and import
  openly licensed fonts from one or more online sources, so nobody has to
  know what a font file is. Until then, File → Import… takes a file.
- Video (cutscenes): its own decision; it would reuse Symphonia's container
  readers and the streaming design (ADR 0012's open questions)
- Projector: the player with a game appended, as one executable (Linux
  first)
- **Deferred from M3:**
  - Timeline: zoom and scrolling, and one row per property (editing keys
    moved up to "the brick breaker, made in the editor")
  - The outliner: highlighting every selected row, not just the primary
  - Editing a composition in place, with its parent shown around it, and
    returning to where you were when you leave it
  - Library: renaming compositions, opening assets
  - Stage: drag the pivot, skew handles, a custom rotate cursor
  - Properties: key animated properties at the playhead, as stage drags do
    (`edit::set_values`), instead of editing rest values
  - Restoring a choice of several crashed sessions, not just the newest
- Dockable panels (libpanel)
- Raster painting, shape tweens, masks, filters, blend modes
- GPU compute rasterization for live vectors
- Perception modes (ADR 0008's addendum), as a candidate mechanic, and the
  final pass they need (ML-51)
- A simulation preview in the editor, with controls for clock rates (the rest
  of GR-16)

### The editor's look on each platform
Asked for by Kevin, 2026-12-30: a round of small style changes that make the
editor fit each system.
- **KDE draws its own title bar,** in the user's Plasma theme, colors, and
  button layout, in place of the one GTK draws above the top menu bar. The menu
  bar setting goes on choosing: KDE's title bar with the top menu bar, the
  editor's own header bar without it. It has to be tried in a real Plasma
  session on Wayland.
- **Flat, square menus stay on Windows only.** They're there because Vulkan has
  no transparency on Windows; Plasma's own menus have soft corners and shadows.

### An interpreter for game code
**Not before 1.0** (decided 2026-12-30, [ADR 0009](adr/0009-game-code.md)):
Play uses cargo's dev build, and 0.1.0 measures how quick that is. The
subset check could come on its own, as an option. The steps below are what an
interpreter would take.

The game-code language of [ADR 0009](adr/0009-game-code.md). It would wait
for 0.2.0, so `Cx` settles (spawning, timers, and random numbers are still to come)
before its interpreter bindings are generated. When it starts, weigh
rustc as the referee against a checker of our own
([scripting.md](scripting.md#open-questions)).
- [ ] Parser (`syn`) and the subset and ownership checker
- [ ] A tree-walking interpreter in the player, with hot reload
- [ ] The engine API's interpreter bindings, generated from the same
  description as the Rust ones
- [ ] Differential tests: the brick breaker's game code, interpreted and
  native, gives the same replay results

### Loose ends
- **The right-click menu opens only by the secondary button** (noted
  2026-12-25, `context_menu.rs` and the stage's gestures in `app.rs`).
  Done: the Menu key and Shift+F10 open it for the selection, a long press
  opens it on a touchscreen, and so does Ctrl+click on macOS.
- **No key opens a composition from the Library** (noted 2026-12-27,
  `library.rs`): only a double-click or the right-click menu does, since
  Enter plays the timeline. Done: a key opens the selected one.
- **Pasting between projects** (noted 2026-12-25): the clipboard
  (`backstage_tools/src/arrange.rs`) empties when another project opens. Done:
  what the nodes use (materials, assets, compositions) comes with them.
- **Windows dark mode is read once, through `reg.exe`**
  (`appearance::follow_system`, the `cfg(windows)` one): it runs `reg query`
  and parses its text at startup, while Linux follows the portal's changes
  live. Done: the value is read directly with `windows-sys`'s registry
  functions (already in `Cargo.lock`; no subprocess, no text parsing), and a
  registry change notification on the key restyles a running editor when
  Windows switches between light and dark.
- **Ctrl+C in the editor's terminal leaves a running game or build behind**
  (noted 2026-12-28; `backstage_tools/src/process_tree.rs`): each has a
  process group of its own, so that all of it can be stopped, and the
  terminal's Ctrl+C reaches only the editor's. Quitting the editor any other
  way stops them. Done: the editor stops them on SIGINT and SIGTERM too.
- **Links in a failed build's errors need a pointer** (noted 2026-12-28;
  `add_links` in `backstage_tools/src/build_view.rs`): the places in the code
  can be clicked but not reached by keyboard. Done: one can be picked and
  opened with the keys alone.
- **Four source files are too long to find things in** (noted 2026-12-24):
  `app.rs` and `properties.rs` in `backstage_tools/src/` (about 3,000 lines
  each), `backstage_player/src/lib.rs`, and `backstage_stage/src/main.rs`
  (about 1,500 each). They need modules, not crates. Done, one file per PR
  and with no behaviour change: `app.rs` split by message area;
  `properties.rs` into material, lighting, relief, and paint sections with
  their pure models apart from the GTK; the player into arguments, input,
  sound, web, and the app; the stage's gestures and drags out of its main
  loop.
- **Flaky `recovery::tests::resume_refuses_a_directory_in_use`**
  (`backstage_tools/src/recovery.rs`; failed once in `scripts/check.sh` on
  2026-12-11, then passed five reruns): after `drop(live)`, `resume` still
  found the directory "in use", so the `flock` (then on `log.ron`, now on
  its `lock` file) outlived the drop. Likeliest
  cause: another test thread in the same binary spawned a process
  (`supervisor::tests::pid_alive_checks_process_existence` runs `true`)
  while the log was open. Until `exec`, the child holds a copy of every
  descriptor, `O_CLOEXEC` ones included, and an `flock` belongs to the
  open file, so it outlives our `drop`. That test is gone (2026-12-11, with
  `pid_alive`), and the tools library's tests no longer start processes.
  Done: no recurrence for a few weeks of `scripts/check.sh` runs, or, if
  it comes back, `resume` retried briefly.
- **Flaky `runtime::tests::files_of_owners_that_are_gone_are_swept`**
  (`backstage_protocol/src/runtime.rs`; failed once in `scripts/check.sh`
  on 2026-12-14, then passed six reruns): after `drop(alive)`, the second
  `sweep_in` still found `owner-42.lock` held, so it kept `owner-42.lock`
  and `stage-42-1.frames`. It looks like the recovery flake above (an
  `flock` outliving its `drop`), but nothing in the protocol crate's test
  binary starts a process, so the cause isn't known. Done: the cause found
  and fixed, or no recurrence for a few weeks of runs.
