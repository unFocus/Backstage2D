# ADR 0008: A 2D game engine: templates, the world, scenes, and controllers

**Status:** Accepted (2026-11-05). Changes parts of
[ADR 0003](0003-document-model.md) (the root composition as the stage, and
how runtime objects are identified) and the direction in
[vision.md](../vision.md). The code lands milestone by milestone (see the
roadmap); this ADR fixes the shape first. Addendum on clocks and perception
(2026-11-06) at the end.

## Context
Backstage2D started as a Flash Pro–style animation tool. Its goal is now a
**mostly-2D game engine** with a Flash-inspired editor. The long-term target
is a top-down action-adventure. Four small, original genre templates mark the
way there, each one needing roughly the previous one's engine plus a little
more:

| Template | New engine pieces it needs |
|---|---|
| **Brick breaker** | fixed tick, input, game code, the director (title → play → game over), text, audio, simple collision |
| **Falling blocks** | spawning at runtime, timers, a seeded random generator |
| **Platformer** | bitmaps and sprite sheets, tilemaps and tile collision, a camera, a kinematic controller, character state machines |
| **Top-down adventure** | sorting by y, room transitions, persistent world state and saves, dialogue, a tile painter |

A point-and-click template (and point-and-click UI) comes when convenient.

The user's requirements:
- **No root animation timeline.** The root of a project is a director that
  changes scenes, not a stage with a `main` animation.
- **More than one kind of timeline:** clips, Rive-style state machines, and
  others.
- **Code parity.** Anything the editor's scene graph can represent must be
  achievable fairly directly in code. Spawning is not a special case.
- **The editor follows what you entered.** The panel under the stage shows a
  timeline, a state machine graph, and so on, depending on what you entered
  (by double-clicking it on the stage, or from Layers or the Library).

### What carries over from ADR 0003
Most of it. ADR 0003 already chose the Rive/Spine/Godot family over Flash's
display list:
- A composition is a **fixed node tree with named clips** (animations). Clips
  key that tree's properties; flipbooks and keyed visibility cover cel
  animation.
- The **mixer** and crossfades, **time in flicks**, and the editing aids
  (time and spatial grids).
- The **evaluated scene**: a pure, deterministic function produces the flat
  list the renderer draws, and hit testing and the editor read it.
- Precedence: **script override > animation > rest value**.

What changes is what sits *around* compositions at runtime, and what the
project's root is.

## Decision

### Templates and the world
- **The document holds templates.** A composition is a prefab: a node tree
  plus its clips and state machines. A **scene** is a composition used as a
  root (see below).
- **At runtime there is a world:** a serializable arena of live
  **instances**. Each instance names its composition and carries its own
  state: transform and property overrides, a mixer or state machine, its
  clocks, and its child instances.
- **Instances are named by generational handles:** an index plus a
  generation counter that bumps when a slot is reused. A stale handle reads
  as "gone", never as whatever took the slot. Game code holds handles, never
  references (see [ADR 0009](0009-game-code.md)).
- **Loading a scene spawns its authored tree** through the same path a game's
  `spawn` call uses. Authored and spawned instances are the same kind of
  thing; the authored ones simply come from the document.
- Handles replace `InstancePath` as the runtime identity. An authored
  instance gets its handle when its scene loads; the editor can still map it
  back to its node path in the document.
- **Rule: a clip animates only its own template's nodes.** Whatever game
  code adds to an instance at runtime is its own instance, so blending stays
  well defined.

### `step` and `evaluate`
Clips are pure functions of time, but state machines, the director, and game
code depend on the history of inputs. So the runtime has two functions:
- **`step(&mut World, &Inputs, dt)`** runs on a **fixed logic tick** (60 Hz by
  default, set per project): input, the director, state machines, game code,
  collision, then the clocks.
- **`evaluate(&Project, &World, now) -> Scene`** stays pure and deterministic.
  Rendering runs at the display's rate and interpolates between ticks.
- Inside an instance, clips are still sampled from time, so the editor can
  scrub a clip exactly as it does today. Previewing anything driven by `step`
  (a state machine, the director) is a **simulation** in the editor, with
  controls for its inputs.
- An empty world is valid, as an empty `RuntimeState` is now.
- Same project, same inputs, same tick: same world. Determinism is a
  requirement, not a nicety (replays, rewind, tests).

### Scenes and the director
- **A scene is a composition plus world settings:** a camera, bounds, and
  later its tilemap layers and render layers
  ([ADR 0010](0010-render-policies.md)).
- **The director** is the project's entry point, replacing `Project.root`.
  It is a graph whose states are scenes, with transitions fired by game-code
  events or inputs (for example title → play → game over). Scene states own
  loading and unloading and what persists across them.
- Within one scene, a big map is one composition; the camera follows or
  snaps between rooms. Separate places (a dungeon, an interior) are separate
  scenes.
- The project format change (a director instead of `root`) lands with the
  code and bumps `FORMAT_VERSION`; old projects load as a director with one
  scene, their root composition.

### Controllers: the kinds of timeline
A composition instance is driven by a **controller**:

| Kind | Drives | Edited with |
|---|---|---|
| **Clip** | node properties over time | the timeline (built) |
| **State machine** | clips and blend spaces through states, with inputs (bool, number, trigger), transitions with durations and conditions, layers, and listeners (pointer events on hit-tested shapes that set inputs) | a graph, with a simulate preview |
| **Sequence** | tracks that target instances (play a clip, set an input), the camera, audio, and events | a multitrack timeline |

- **State machines and the director share one graph model.** A director's
  states hold scenes; a state machine's states hold clips or blend spaces.
- State machine state lives in the world, so it serializes with everything
  else.
- `TimeMode::Synced` (Flash's Graphic) stays: a synced child follows its
  parent's clip, which is still useful inside clips.

### Code parity
- The **engine API** covers everything the editor can author: instantiate a
  composition, create nodes of each kind, set properties, play and crossfade
  clips, set state machine inputs, tween, move the camera, change scene.
- Parity runs one way: code can do dynamic things the editor never shows,
  but nothing the editor makes is out of code's reach.
- The editor may later show a scene *as code*: the calls that would build it.
- The API is language-neutral; [ADR 0009](0009-game-code.md) decides the
  language.

### Editor contexts
- **The edit target** generalizes ADR 0005's edited composition to a path
  plus a **facet**: which part of the entered thing is being edited.
- **The panel under the stage is chosen by the facet:** clip timeline, state
  machine graph, director graph, tile palette, or sequence. Something with
  more than one facet (a composition with clips and a state machine) shows
  tabs.
- **Entering** gains double-click on the stage (Flash style), alongside the
  Library and Layers; the breadcrumb tracks it.
- `ToStage::Transport` gains a variant per facet as each is built (a protocol
  bump each time).

### Collision
None of the four templates needs rigid-body physics. Kinematic movement plus
AABB, circle, and tile collision covers them, written in core, deterministic,
and run in `step`.

## Consequences
- **ADR 0003 changes** in two places: "the stage is simply the root
  composition" gives way to the director and scenes, and runtime objects are
  named by handles rather than instance paths. The rest of ADR 0003 stands.
- `Project::blank` makes a director with one empty `"Main"` scene (still
  keeping a 1 s looping `main` clip while the editor only has a clip
  timeline; dropping the default clip waits for M8's director facet).
- The player becomes the game runtime. **Test Movie becomes Play.** UI and
  docs say "game"; the `.bs2m` container, `core::movie`, and `MOVIE_VERSION`
  keep their names until ADR 0007's planned revisit.
- Architecture rule 7 stands: game code never runs in the editing stage, only
  in the player (Play).
- **A new test tier:** each template ships with recorded input replays,
  checked by a world-state hash and golden frames.
- `evaluate` over a world must stay fast with hundreds of instances; a
  benchmark comes with the world.
- The roadmap is rebuilt around the templates: M6 brick breaker, M7 falling
  blocks, M8 platformer, M9 top-down adventure.

## Implementation notes
Current behaviour: the [game runtime spec](../specs/game-runtime.md). These
notes are the dated record of how it was built, and why.

### The world (2026-11-26, M6)
`backstage_core::world` replaces `RuntimeState` and `InstancePath`.
- **`World`** holds slots of live `Instance`s (a composition, a parent handle,
  the authored `Instance` node it was spawned for, its bound children by node,
  and a mixer), a last-freed-first free list, and the root. It serializes to
  RON. `Handle` is an index plus a generation that bumps when the slot is
  freed.
- **`World::load(project, comp)`** spawns the root and, in node-ID order, an
  instance for every `Instance` node below it, through `spawn`, the path game
  code will use. For now `spawn` binds only to authored `Instance` nodes;
  where runtime spawns with no node draw is decided with M7's spawning.
- **`evaluate` tolerates a partial or stale world.** An `Instance` node with
  nothing bound (or bound to another composition) plays its defaults, as an
  empty `RuntimeState` did. So an empty world is valid, and the editor passes
  `World::with_root` (a root with only a mixer) instead of loading and
  re-syncing a world after every edit or drag preview. A world whose root is
  another composition is ignored by `evaluate_from`.
- **Draw items** carry `instance: Option<Handle>` (the live instance) and
  `top: NodeId` (the evaluated composition's node they sit under, which is
  what picking and the editor want). `World::node_path` maps a handle back to
  the document.
- **Benchmark** (`cargo run --release -p backstage_core --example
  world_bench -- <pairs>`, `sample::crowd`, half the free balls
  crossfading; Ryzen 7 5700X, release build):

  | Instances | Items | Load | `evaluate` median | p99 |
  |---|---|---|---|---|
  | 304 | 204 | 0.05 ms | 0.07 ms | 0.09 ms |
  | 1,504 | 1,004 | 0.19 ms | 0.38 ms | 0.42 ms |
  | 6,004 | 4,004 | 0.72 ms | 1.71 ms | 1.83 ms |

  Linear in items, and well inside a 16.7 ms frame at the sizes the
  templates need. No optimization was needed yet.

### Clocks (2026-11-28, M6)
The addendum's clocks, in `backstage_core::rate` and `world::clocks`.
- **`Rate`** is an exact, non-negative rational (`num / den`, kept reduced),
  written in files as `"1"`, `"1/3"`, or `"0.5"` (decimals only up to three
  places; else a fraction). This is the lit vectors experiment's design,
  promoted. An **`Accumulator`** turns elapsed time into elapsed time at a
  rate in integer flicks, carrying what doesn't divide out, so even rates
  that leave a remainder every tick (1/11 at 60 Hz) are exact over an hour.
  Changing rate rebases the carried part, so a clock never jumps.
- **The project declares clocks** (`Project.clocks`: a name, a rate, an
  optional parent), and an `Instance` node can name one (`clock`), which
  that instance and its subtree run on. Both are written only when set, so
  `FORMAT_VERSION` stays 1, and both travel in movies. Validation: a missing
  parent, a cycle, a duplicate name (game code finds clocks by name), and a
  node naming a missing clock. There is no editor UI for clocks yet.
- **`World::advance(dt)`** moves the clocks first, each by its *parent's
  advance* times its rate (never a product of rates, so every level stays
  exact), then every instance from the root down. Each instance moves by its
  own clock's advance if it names one, else its parent instance's (the root:
  `dt`), times its own `rate`. So slowing an instance slows its subtree,
  except for children on a clock of their own. Clock and instance state
  serialize, so they replay.
- **Instances own their time.** `Instance.time` starts at zero when spawned.
  Mixer layers start, and fades run, on it, so `play`, `crossfade`, and
  `prune` no longer take a time: they act at the instance's now.
- **`evaluate`** reads a live instance's `time`. An unbound free instance
  plays on its parent's reading, and `now` only times a root the world
  doesn't have. The editor's root-only world carries the playhead as the
  root's time (`World::with_root(comp, mixer, time)`), so scrubbing is
  unchanged.
- **The clock API** (methods on `World` for now; the engine API will wrap
  them): `set_clock_rate`, `ramp_clock_rate`, `pause_clock` and
  `resume_clock`, `hit_stop`, `clock_now`, and for instances `set_rate` and
  `instance_time`. Each returns `false` (or `None`) for a clock the world
  doesn't have or an instance that's gone.
  - **Ramps are linear,** over a duration of the *parent's* time, starting
    from wherever the rate is (mid-ramp included). Each advance runs at the
    ramp's average over that step (the rate at the step's midpoint, exact for
    a linear ramp), quantized to 1/720,720 (which divides by 2 through 16),
    and a ramp that ends mid-step runs the rest of the step at its target, on
    which it lands exactly. Eased ramps can come later if a template wants
    them.
  - **Pausing** is a flag beside the rate, so resuming restores the rate.
  - **A hit-stop** holds a clock for a duration of its parent's time, so it
    runs out even though the clock itself is still. The step it ends in runs
    only its leftover part. A second hit-stop extends to the later end.
  - A paused or held clock advances by nothing, so its children and the
    instances on it stop too, while a sibling (`ui`) runs on.
  - The accumulator now remembers which denominator it carries in and
    rescales on a change, so no caller has to rebase: changing a rate, by
    hand or through a ramp's changing steps, loses under a flick per change
    and never jumps.
- The player first advanced its world by the time played each frame; the
  fixed tick (below) replaced that.
- **Extremes (2026-12-26).** A file could hold a rate that ran time
  backwards or a time that panicked the parser. Rates now stop at
  `Rate::MAX` (`u32::MAX`), so that no tick, a second at most, overflows at
  one, and `Time`'s arithmetic saturates. Clocks multiply through their
  parents, so a limit on rates alone couldn't rule overflow out. A clock
  that reaches the end of time stops there. A ramp whose terms don't fit in
  an `i128` is worked out in `f64` instead, with `+ - * /` and rounding
  only, so it's still deterministic; ordinary ramps are exact as before.

### The fixed tick and input (2026-11-28, M6)
In `backstage_core::step` and `backstage_core::input`.
- **The tick rate** is `settings.tick_rate` (per second, default 60, written
  only when set, and travelling in movies). It must divide a second into a
  whole number of flicks (a second is 2⁹·3²·5⁵·7² flicks, so 24, 30, 50, 60,
  90, 120, 144, and 240 all do; 11 doesn't). So every tick is exact.
- **`step(project, world, input)`** runs one tick in this ADR's order:
  input, then (as their items land) the director, state machines, game
  code, and collision, then the clocks (`World::advance(project.tick())`).
  `World::ticks()` counts the steps taken; it serializes, for replays.
- **`Ticker`** turns real time into whole ticks a frame at a time, keeping
  the remainder (an hour of irregular frames is an hour of ticks, exactly).
  A frame runs at most `MAX_TICKS_PER_FRAME` (8); real time beyond that is
  dropped and reported, so a stall slows the game instead of making it
  catch up ever longer. The same project and inputs give the same world at
  any frame rate.
- **Rendering between ticks draws a look-ahead copy:** `world.looking_ahead(
  ticker.leftover())`, the world cloned and advanced by the time since the
  last tick, without stepping. Everything that moves today is driven by
  clocks, and clips are pure functions of time, so this is exact rather
  than an approximation, and it never runs logic ahead or feeds back. When
  game code starts setting transforms, those will interpolate between the
  previous and current tick instead; that's decided with the engine API.
  The copy costs about 0.12 ms for 1,504 instances (`world_bench`).
- The player runs the ticker on its pausable play clock, so a pause stops
  the ticks.
- **Input reaches `step` as one `InputFrame` per tick:** the bindings held
  at its end, those pressed and released during it, and the pointer in
  stage coordinates (`None` outside the window). An `InputState` collects the
  player's `InputEvent`s between ticks. A press and release within one tick
  still reports both, so quick taps aren't lost; key repeat presses only
  once; losing focus releases everything. Frames serialize (an idle one is
  `()`), so a recorded replay is a list of them.
- **Keys are physical,** named by their W3C `code` (`"KeyA"`,
  `"ArrowLeft"`), so WASD stays put on any layout. Core has its own `Key`
  enum (63 keys: letters, digits, arrows, Space, Enter, Escape, Tab,
  Backspace, Shift/Control/Alt, F1–F12); the player maps winit's codes onto
  it with a table its tests check name by name. Pointer buttons are
  Primary, Secondary, and Middle. Gamepads come later.
- **Actions** are named in the project (`actions: { "left": [Key("ArrowLeft"),
  Key("KeyA")] }`, written only when set, travelling in movies), and
  `input.held(project, "left")`, `pressed`, and `released` are true when
  any binding is. An action the project doesn't define is never held. Empty
  action names are invalid.
- The player maps window pixels to the stage through `frame_stage`, the
  framing the renderer draws with, so a click lands where it's drawn,
  letterboxing included. It keeps Space (pause), F/F11, Escape, and Ctrl+Q
  for itself for now; they move behind a development flag once a game
  needs them (Space is the obvious launch key). Since 2026-12-01 they have:
  the player always keeps F11 and Ctrl+Q, and `--dev-keys` (which Play in
  the editor passes) also keeps Space, F, and Escape; otherwise those go to
  the game.
- `AddNode` now boxes its node: the node's new field pushed `Command` (and
  so the protocol's `Committed`) over clippy's size limit, and boxing is
  invisible in RON and on the wire.

### Scenes and the director (2026-11-28, M6)
In `backstage_core::graph` and `Project.director`.
- **One graph model** (`Graph<S>`), which the director uses now and state
  machines will later: states by `StateId` (`"state_…"`), a start state, and
  transitions in priority order. A transition leaves one state, or any state
  but its target (`from: None`), and fires on a `Trigger`: `Action` (a
  project input action pressed this tick), `Event` (a named event raised
  this tick), or `After` (time spent in the state). The first matching
  transition wins; at most one fires per tick.
- **The director is `Graph<Scene>`,** a scene being a name and the
  composition it loads (camera and bounds come with M8's camera). It
  replaces `Project.root`: `project.home()` is the start scene's
  composition, which the editor opens on and the stage shows by default, and
  the Library labels compositions with the scenes that load them ("Start
  scene: Title"). There's no editor UI for the director yet (it's the
  director facet, with M8's editor facets).
- **Format 2.** `project.ron` and movie payloads hold `director` instead of
  `root`. Format 1 files and movies still load: their root becomes a
  director of one scene named after the composition, with an ID taken from
  the composition's, so converting twice gives equal projects. Saving
  writes format 2. `MOVIE_VERSION` didn't change: the container is the same,
  and an older reader refuses a format 2 payload by its version.
  `samples/compat/` keeps the sample as it was in format 1 (project and
  movie); both must keep loading, as today's sample.
- **Validation:** a missing start scene, a scene loading a missing
  composition, a transition to or from a missing scene, empty or duplicate
  scene names, an `After` of no time, and an `Action` the project doesn't
  define (better refused than silently dead).
- **At runtime,** `World::start(project)` loads the start scene and records
  the director's state (the scene, and the real time spent in it), which
  serializes with the world. `World::load` stays for the editor and tests,
  with no director.
- **`step`'s director stage** runs after input and before the clocks: it adds
  the tick to the time in the scene, then takes the first transition whose
  trigger fired (`After` fires on the tick the time reaches it: 10 s at 60
  Hz is the 600th tick in the scene). At most one change per tick.
- **A scene change** (`World::go_to`, which game code can also call)
  despawns the old scene's tree and spawns the new one's through `spawn`, as
  loading does; handles to old instances read as gone. The clocks run on
  (they're project-wide), the new root starts at time zero, and the time in
  the scene resets. The clocks then advance in the same tick, so that tick is
  the new scene's first.
- **Events** (`World::raise`) wait in the world until the director next runs,
  which takes them, so each counts once. Game code runs after the director
  in a tick, so what it raises reaches the next tick.
- **Deferred:** what persists across scenes (game code's own state does,
  since the engine API: it's the `Game` value; persistent world state is M9), per-scene cameras
  and bounds (M8), and the director panel (M8's editor facets).
- The player runs `World::start`, and `--input-log` also prints each scene
  change ("tick 699: scene Play → Title").

### The engine API, part 1 (2026-11-28, M6)
Game code runs in `step` and can move things.
- **Script overrides** (`Instance.overrides`, by node and property) hold
  the values game code sets on nodes of an instance's composition.
  `evaluate` applies them after blending, so ADR 0003's precedence holds:
  **override > animation > rest**. `World::set_node` checks before it
  changes anything (a live instance, a node of its composition that has the
  property, a value of the right kind) and refuses `TimeOffset`. An
  instance's own placement lives on its parent's `Instance` node, so
  `World::set(handle, ..)` writes there. The root has no placement. Overrides
  go when their instance is despawned, and a scene change starts clean.
  An empty override map isn't serialized, so worlds without game code are
  unchanged.
- **Names, not IDs:** `World::find(project, from, "hud/score")` follows node
  names down through instances, and `Composition::node_named` takes the first
  match in tree order (depth first, z-order), because names needn't be
  unique. Clips, clocks, and scenes are found by name too.
- **`Game`** (`backstage_core::game`) is a value (`Clone + Serialize +
  Deserialize`) with three hooks: `start` (once), `scene_started` (the start
  scene and each scene entered after it), and `tick`. `game::start(project,
  &mut game)` is `World::start` plus the start hooks. Waiting is done in
  game state (ticks counted, a phase remembered), not with coroutines: that
  answers scripting.md's question for now. State machines (M8) and timers
  (M7) will take some of it over.
- **`Cx`** is the engine API that game code receives as `cx: &mut Cx`, a
  parameter, which fits ADR 0009's borrowing rule. It takes names and gives
  out handles. It offers input by action name, `dt` and tick count, scene and
  `go_to`, `raise`, `find`, `spawn` and `despawn` by node name, placement and
  node properties (`set`, `set_position`, `get`, `set_node`, `clear`), clips by
  name (`play`, `crossfade`), and clocks by name (rates, ramps, pause,
  hit-stop). `get` reads back an override or the rest value, never the
  animation: code that drives a property should own it.
- **`step(project, world, game, input)`** runs the director, then
  `scene_started` if a scene was entered since game code last ran, then
  `tick`, then the clocks. A director change calls `scene_started` in the
  same tick, before `tick`. A `go_to` from game code takes effect at once,
  and its `scene_started` comes at the start of the next tick (the world's
  `entered` flag, which serializes). `NoGame` is the code of a movie
  without any.
- **The player is a library:** `backstage_player::run(game)` is the whole
  player, generic over the game. A game is a binary crate whose `main` calls
  it; the `backstage_player` binary is `run(NoGame)`. No dylibs and no ABI.
  Play in the editor still runs `backstage_player` on a movie; Play for a
  project with code (building its crate) comes later.
- **Parity still to come:** creating nodes at runtime, tweens, the camera,
  and state machine inputs, each with its feature. Code-driven motion
  doesn't yet interpolate between ticks (`looking_ahead` only moves
  clocks), so on a display faster than the tick it moves in tick steps.
  That's part 2.

### The engine API, part 2 (2026-11-29, M6)
- **Code-driven motion is interpolated between ticks.** At the start of its
  game stage, `step` has each instance copy its overrides into `previous`.
  `looking_ahead(project, dt)` then shows each number or colour override
  `dt / tick` of the way from `previous` to now. Discrete values, and
  overrides with no previous value, show as they are. So code motion is
  drawn up to one tick behind and never overshoots, while clocks (and so
  clips) stay exact at `dt`. Mixing the two is off by at most one tick
  (16.7 ms at 60 Hz). Angles interpolate as plain numbers.
  `World::snap` / `Cx::snap` is for teleports: the new place shows at once.
  `previous` serializes with the world.
- **Game crates live in `games/`** (workspace members). The first is
  `games/brick_breaker`: a library holding the game code and its project
  (built in code, with fixed IDs, and checked in at
  `samples/brick_breaker.bs2d/` so the editor can open it), plus a binary
  that is `backstage_player::run_project(game, project())`. A project path
  on the command line still wins. Nothing depends on a game, and a game
  ships the player but never the editor or the lint
  (`dependency_boundaries.rs`). (Since 2026-12-29 the game code is in the
  sample's own `src/`: ADR 0009's addendum.)
- **The brick breaker so far:**
  - The paddle moves on keys or follows the pointer.
  - The ball rides on the paddle until `launch` (the press that started
    the scene doesn't count), then bounces off three walls with plain
    arithmetic.
  - Each lost ball hides a life marker and re-serves (snapped). The last
    raises `lost`, and the director goes back to Title.
  - The ball passed through the paddle and the bricks until collision
    queries landed (below).

### Collision queries (2026-11-29, M6)
- **`backstage_core::collide` is plain geometry:** `Aabb`, `Circle`, and
  `Collider` values, with overlap tests, contacts (a push-out normal and
  depth), and swept tests (`Circle::sweep`, `Aabb::sweep`) that return a
  `Hit` (the fraction of the motion and the surface normal). `first_hit`
  picks the earliest of a list, the first listed on a tie. Overlaps are
  strict, so a shape moved to a hit only touches and can move away; a shape
  that starts overlapping hits at once going in and never going out.
  Corners of a box are rounded for a circle, as they should be.
- **Game code holds its shapes.** Nothing reads the world or the art:
  colliders aren't authored yet, and art bounds come from tessellation,
  which core can't use. Authored colliders (and ones from art) come with
  tiles in M8. So there's no `Cx` change, and code parity is unaffected.
- **Deterministic:** only `+ - * /` and `sqrt` (correctly rounded in IEEE
  754), no trigonometry or fused multiply-adds, fixed tie orders. The
  brick breaker's paddle aims with a slope, not an angle, for the same
  reason.
- **Fast rates (the open question in the clocks addendum):** sweeps, not
  substeps. A tick tests its whole motion, so no speed or clock rate
  tunnels. Code resolves a tick by sweeping, moving to the hit, responding,
  and sweeping again with the time left, a bounded number of times (the
  brick breaker's `MAX_BOUNCES`, 8); any motion left after that is dropped.
- **The brick breaker** now bounces off three walls (boxes outside the
  field), the paddle, and the bricks. The paddle aims the ball by where it
  lands (straight up in the middle, up to 60° from vertical at the ends, at
  the same speed); side hits just reflect, so a missed ball still falls. A
  broken brick is hidden, not despawned: an `Instance` node with nothing
  bound plays its defaults, so a despawned brick would come back. Clearing
  every brick does nothing special until the template.

### The template, part 1: code on a clock, a hit-stop, and an end (2026-12-02, M6)
- **Code moving things reads its clock's last advance.** `Cx::clock_dt(name)`
  (`World::clock_advance`, from `ClockState::last_advance`) is how far that
  clock moved on the last tick. It's zero before the first tick, and while
  the clock is paused or held by a hit-stop. Code that moves things on it
  slows, pauses, and stops with it, as clips on that clock do. Game code
  runs before the tick's clocks advance in `step`, so a change made in a
  tick (a rate, a pause, a hit-stop) shows from the next tick on. Code
  reacts one tick late, the same lag as an event it raises. We kept
  `step`'s order rather than advance clocks first, because a hit-stop
  called during a tick would then apply to nothing until the next one
  anyway. The last advance is saved as clock state, so replays stay exact.
- **The brick breaker** runs its field on a `play` clock, so a hit-stop on
  it freezes the paddle and the ball. Input waits until the hold ends, and
  the music, on real time, plays on. A 3-tick hit-stop on every broken
  brick was tried and taken out: a freeze on its own, on every hit, read as
  lag. Hit-stops wait for heavy hits (a brick that drops an item or
  explodes), together with a screen shake and a heavier sound. Breaking
  the last brick stops the ball, plays `cleared`, and raises `cleared`. That
  event, or `lost`, takes the director to the Over scene. Over shows
  "Cleared!" or "Game over" and the final score, which game code fills in
  from `scene_started`. `start`, or 6 s, goes back to Title.

### The template, part 2: recorded replays (2026-12-02, M6)
- **An input log is every tick's `InputFrame`** (`backstage_core::replay::
  InputLog`), stored as runs of identical frames: a RON list with one
  `(ticks, frame)` run per line. Reading joins neighbouring equal runs, so a
  log reads back to what pushing its frames gives. `Playback` plays one
  back. Since `step` is deterministic, the log is the whole replay; nothing
  else is recorded.
- **`state_hash(world, game)`** is 64-bit FNV-1a (now `core::fnv`, shared
  with the document hash) over both values' canonical RON. Anything either
  would save changes it.
- **The player records and replays:** `--record FILE` saves the frames it
  used when it quits. `--replay FILE` feeds a log's frames from the game's
  start, dropping live input meanwhile (so presses don't pile up), and live
  input takes over when the log ends. Recording during a replay logs the
  replayed frames.
- **A replay test** (`games/<game>/tests/replay.rs`) plays each checked-in
  log through `step` and compares an expectation: the tick count, each
  scene change with its tick, the outcome (for the brick breaker: score,
  lives, cleared), and the final hash. It also takes golden frames at
  chosen ticks, rendered as the player shows the world, on lavapipe.
  Blessing rewrites the expectations and frames, never the inputs. A
  further test asserts what the expectations must say (the clear replay
  clears, the lose replay loses), so blessing can't quietly lock in a
  broken game. Another plays a log twice and compares the hash every tick.
- **Making replays:** real play with `--record`, or a scripted autopilot
  (`games/brick_breaker/examples/autopilot.rs`) that reads the game's state
  to steer, which a replay never does. The first two replays (clearing the
  board in 4,923 ticks; losing every ball) came from the autopilot. If the
  rules change, a log can stop doing what its name says, and the
  outcome assertions catch that. Then record or generate it again. That
  happened at once: taking the hit-stop off ordinary hits put the clear
  replay's steering out of step, its ball was lost, and it was
  regenerated.
- **Golden images are shared test support:** `backstage_render::golden`
  (behind its `golden` feature) renders a frame on lavapipe and compares it
  with a PNG within the usual tolerance. The renderer's goldens and the
  games' replay goldens use it.
- **Every platform must agree** (2026-12-27): the expectations moved apart
  from the golden frames (`replay.rs` and `replay_frames.rs`), so macOS,
  Windows, and `wasm32` check them too, against the same hashes. They also
  note the hash every 500 ticks, to say where a platform first differs.

### A first slice of the camera: a view and a shake (2026-12-08, M6)
- **Why now:** the brick breaker's heavy hits want a screen shake with
  their hit-stop (see "The template, part 1"). Shaking a group of the scene
  from game code was the alternative; a camera in the world instead is
  what M8's following camera grows from, and it shakes everything (lights,
  the backdrop) without the scene being built for it.
- **The camera is world state** (`world::Camera`): a `position` game code
  sets (`Cx::set_camera`; that stage point is drawn at the origin) and an
  optional `Shake`. It serializes with the world, so replays hash it, and
  is left out of files while it's at rest. Scene changes leave it as it is.
- **`evaluate` applies the view** (the position plus the shake's offset)
  as the root's transform, so draw items, lights, and node states all
  move; the renderer and picking see the scene as it's drawn. The editor's
  root-only world has no camera, so editing is unaffected.
- **A shake** (`Cx::shake(amplitude, duration)`, or `shake_on(clock, …)`)
  jitters the view up to `amplitude` px, falling linearly to zero over
  `duration`. Each tick's displacement comes from the world's tick count
  (SplitMix64's finaliser), so it's deterministic without random state.
  `step` settles it after the clocks advance, by its clock's last advance:
  on real time (the default) it runs through a hit-stop on any clock; on a
  game clock it holds and slows with it. A new shake replaces the running
  one only if it's stronger than what's left of it.
- **Frames between ticks interpolate the view** from where it stood when
  the tick's game code began, like overrides; `snap_camera` cuts. The
  jitter is per tick, so between ticks it moves in straight lines.
- **First use:** the brick breaker's bombs. A bomb holds the `play` clock
  for 0.1 s and shakes on real time for 0.4 s, so the freeze is felt as
  impact rather than lag; it's the only hit-stop the game uses.
- **Later, with M8:** following a target, bounds, zoom, and per-scene
  cameras.

### Clocks: independent playback speed
Different things need to run at different speeds: a hit-stop (a brief pause
for effect), slow motion, or plants sped up until you can see them move.
Today a mixer layer stores a global `started` time, and its clock is
`now - started`; fades read `now` too. That can't express a rate that changes
during play. So:
- **The project declares named clocks** (for example `world`, `ui`, `plants`).
  A clock has a rate and optionally a parent, and its effective rate is its
  own times its parent's. Slowing `world` slows everything under it, while
  `ui` keeps running.
- **Each instance reads one clock,** inherited down the tree unless
  overridden, and has its own rate multiplier. So one enemy, one plant, or a
  whole group can change speed.
- **`step` advances clocks by accumulating:** each tick adds `tick × rate`.
  Instances, mixer layers, and fades read their own clock, never global time.
  `TimeMode::Synced` is unchanged: a synced child follows its parent's clip.
- **Rates are exact** (a fixed-point or rational type, chosen with the code),
  so clocks stay in integer flicks and deterministic.
- **The engine API covers:**
  - setting a rate, or ramping it over a duration (easing into slow motion)
  - pausing and resuming
  - **hit-stop:** pausing a clock for a duration measured on its parent, so
    the pause itself can end
- **The logic tick stays fixed in real time.** Game code receives the `dt` of
  the clock it runs on. Collision handles fast rates with swept tests (see
  the implementation notes, "Collision queries").
- **Scrubbing is unaffected:** the timeline samples a clip at a time value. A
  simulation preview gets controls for clock rates.
- **Audio** can follow a clock or ignore it, per sound (decided with audio).
- **Clock state is world state:** it serializes and replays.

### Perception
Mechanics that change how the player perceives the world (seeing as a bee
does, or seeing slow things move) are something the engine should enable.
- **The current perception is world state,** readable by `step` and game
  code, because it can be a gameplay rule: a platform that exists only in bee
  vision.
- **A perception mode combines three independent systems:**
  - channel remapping in the final pass
    ([ADR 0010](0010-render-policies.md))
  - clock rates
  - perception-dependent visibility and collision
- **Modes can blend** over time, and within a mask (a circle of bee vision
  around the player).
