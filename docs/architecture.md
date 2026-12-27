# Architecture

## Layering

```
 tools process                           stage process (restartable)
┌──────────────────────┐    protocol     ┌──────────────────────────────┐
│ backstage_tools      │ ──Load───────>  │ backstage_stage              │
│  GTK 4 + Relm4       │   (base + log)  │  document (single writer)    │
│  timeline+outliner,  │ ──Submit─────>  │  evaluate + renderer         │
│  library, imports,   │ ──Transport──>  │  editor view (hide/outline)  │
│  properties          │ ──Selection──>  │  mirrors of edit state       │
│  selection, playhead │ <──Loaded─────  │  on-stage edit hooks (M4):   │
│  document copy +     │ <──Committed──  │   selection, bounds, bezier, │
│  recovery log        │ <──frames─────  │   transform, snapping        │
└─────────┬────────────┘    (opt. B/C)   └─────────────┬────────────────┘
          │                                            │
          └──> backstage_core, backstage_edit,   <─────┘
                    backstage_protocol

 Play: backstage_player process (runs game code), started from the document
```

See [ADR 0002](adr/0002-stage-process-isolation.md) for how the processes
are split, and [ADR 0004](adr/0004-commands-and-document-authority.md) for
how edits flow between them.

**Built so far:**
- The process split, supervision, and crash/hang recovery.
- Shared-memory frames, and the stage rendering the evaluated project.
- The standalone player.
- Edit commands with undo/redo: the stage commits them, the editor keeps a
  copy and autosaves the log, and a restarted stage replays it (M2).
- The editor's panels on the real document (M3): a timeline with a
  playhead the editor owns and sends to the stage (`Transport`) and the
  node tree as its outliner (editor-only hide/lock/outline), Properties, a
  Library from which any composition can be entered, and Imports, the
  files behind it ([editor panels](specs/editor-panels.md)). Open/Save, and
  restoring unsaved work after an editor crash.
- On-stage editing (M4), project files (M4.5), and publishing a movie the
  player opens, with Play running it from the editor (M5).
- The M6 game runtime ([ADR 0008](adr/0008-game-runtime.md),
  [ADR 0009](adr/0009-game-code.md)): the world of instances named by
  generational handles, named clocks with exact rational rates, `step` on
  a fixed tick with `InputFrame`s and look-ahead interpolation, the
  director (`Graph<Scene>`, format 2), the `Game`/`Cx` engine API with
  script overrides, deterministic collision queries (`collide`), the early
  `backstage_script::subset` lint, and the brick breaker
  template, finished with its lit look, levels, and power-ups.
- Asset files (`AssetFiles`) beside the project, in movies, and in game
  binaries; one-line text nodes in a font asset; and sound
  ([ADR 0012](adr/0012-audio.md)): WAV, Opus, and Vorbis files, synths, and
  songs, played as one-shots and music from game code through
  `backstage_audio`'s mixer, which only the player links.
- Lighting's first slice ([ADR 0010](adr/0010-render-policies.md),
  [materials and lighting](specs/materials-and-lighting.md)): light nodes,
  materials, relief, glass, and bloom; materials and scene lighting are
  edited in the Library and Properties.
- SVG import (`backstage_svg`, editor only), the web player (WebGPU), and
  the Windows 11 editor.

**Still to come:** the rest of the look editor and drawing tools
([drawing spec](specs/drawing-and-relief-editing.md)); spawning, timers,
and seeded RNG (M7); bitmaps, render policies, state machines, and editor
facets (M8 on); and the subset checker, and perhaps an
interpreter, on the language track ([ADR 0009](adr/0009-game-code.md)). See the [roadmap](roadmap.md).

**Where state lives** ([ADR 0005](adr/0005-edit-state.md)):
- **The document:** commits ordered by the stage, saved by the editor.
- **Edit state:** selection, playhead, the edited composition, and expanded
  nodes. Owned by the tools process; the stage keeps mirrors (`Transport`,
  `Selection`), resent on every connect.
- **Stage state:** hover and the drag in progress. Owned by the stage.

Rules:
1. `backstage_core` has **no** GPU, windowing, or GUI dependencies. It can be
   tested headless. `backstage_edit` (commands, undo, on-stage edits) is
   as pure, and only the editor links it: protocol, stage, and tools, never
   the player or a game.
2. `backstage_render` draws the flat `Scene` that `backstage_core::evaluate`
   produces. It never walks the document tree or samples animations itself.
   It reads only the project settings it needs to frame the stage.
3. The editor and the player share the same core, render, and script crates.
   Authoring preview and published playback must behave the same.
4. The GUI framework only matters to the editor crate. Changing it should
   never touch core or render.
5. The tools process never links wgpu or the script VM. It only speaks the
   protocol. Runtime-side crates (core, edit, protocol, render, script, stage,
   player) never depend on `backstage_tools` or on GTK/Relm4. Check with
   `cargo tree -p backstage_tools` and `cargo tree -p backstage_stage`.
6. The stage decides the order of edits. The tools process keeps a copy of
   every committed change, so a stage crash never loses committed work. It
   sends edits only to a stage whose replay matched its copy (ADR 0004).
7. Game code never runs in the editing stage. It runs in the player
   process (Play).

## Core data model
Defined in [ADR 0003](adr/0003-document-model.md), with the runtime
reshaped by [ADR 0008](adr/0008-game-runtime.md): compositions are
templates, a **world** of instances named by generational handles holds
runtime state, and a **director** of scenes (`Project.director`) replaces
the root composition as the entry point. Today:
- A **Project** holds a library of **Compositions** and assets, named
  **clocks**, named input **actions**, named **sounds**, a palette of
  **materials**, and the
  **director** graph. Asset bytes (fonts, sounds) travel beside it as
  `AssetFiles`, never inside it.
- Each composition has a fixed **node tree** and named **animations** that
  key node properties over time. Times are in flicks, not frames.
- At runtime, `evaluate(&Project, &World, now) -> Scene` produces a flat
  list of draw items. The renderer, hit testing, and the editor's on-stage
  tools all consume it.
- The **world** (`backstage_core::world`) is an arena of live instances
  named by generational handles; `World::start` (and `World::load`) spawns
  a scene's authored tree. Each instance holds its mixer, clock/rate state,
  and script overrides. It is small, data-oriented, and serializable.
- Nodes carry **editor-only flags** (hide, lock, outline) that playback
  never sees. The editor's stage applies them to the evaluated scene
  (`backstage_stage::view`); the player doesn't.
- Edits are **commands** (`backstage_core::Command`) whose `apply` returns
  the inverse. A **`Document`** wraps the project with its undo/redo history
  and a sequence number, and changes only through log entries (`Do`,
  `Undo`, `Redo`). See [ADR 0004](adr/0004-commands-and-document-authority.md).

## Frame loop (player / stage)
Rendering runs at the display's refresh rate (optionally capped) in the
player. The editor's stage draws only when something changes (input, a
commit, the transport, the selection, a resize), and every 60 Hz tick while
playing; a paused, untouched stage sends no frames. Nothing in the document depends on it. In the editor, the stage
evaluates a root-only world (`World::with_root`) at the timeline's playhead.

In the player (`backstage_player`), game logic runs on a **fixed tick**
(60 Hz by default, `settings.tick_rate`):
1. Gather input into one `InputFrame` per tick.
2. For each tick that's due (via `Ticker`), `step(&Project, &mut World,
   &mut Game, &InputFrame)`: the director, state machines (M8), game code
   (`Game::scene_started` and `tick` with `Cx`), collision, then `World::advance`,
   which accumulates `tick × rate` in integer flicks. Game code writes the
   world, never the document.
3. `evaluate(&Project, &shown, now) -> Scene`, using `World::looking_ahead`
   to advance clocks and interpolate script overrides between ticks:
   flattened transforms, culling.
4. Submit to wgpu.
