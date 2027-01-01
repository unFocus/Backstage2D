# Spec: game runtime

**Status:** Built through M6, except where a requirement says otherwise
(2026-12-14). The decisions are [ADR 0008](../adr/0008-game-runtime.md)'s
and [ADR 0009](../adr/0009-game-code.md)'s; their implementation notes keep
the reasoning and the history. This spec says what the runtime does today.

## Intent
A small, deterministic 2D game runtime around the authored project. The
same project and the same inputs give the same world on any machine and at
any frame rate, so replays, tests, and (later) rewind come cheap. Things can
run at their own speed: a hit-stop freezes the field while the music plays
on, and a slow-motion clock slows everything on it exactly. Game code can
do everything the editor can author (code parity), and holds handles,
never references.

## Requirements

### The world
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| GR-1 | The **world** is an arena of live instances named by generational **handles**. A handle to a freed slot reads as gone, even after the slot is reused. | Built | `stale_handles_read_as_gone`; world tests |
| GR-2 | Loading a scene spawns its authored tree through the same `spawn` game code uses. | Built | World tests (loading the authored tree) |
| GR-3 | The world serializes to RON, and round-trips, so a world (with its clocks, director, overrides, and camera) can be saved and compared. | Built | World and step tests (RON round trips) |
| GR-4 | `evaluate` tolerates a partial or stale world: an instance node with nothing bound plays its defaults, so the editor's root-only world needs no syncing after edits. | Built | `empty_root_only_and_loaded_worlds_draw_alike` |
| GR-5 | `evaluate` over about 1,500 instances takes well under a frame (0.38 ms median on the Ryzen 7 5700X). | Built | `cargo run --release -p backstage_core --example world_bench -- 500` |
| GR-6 | Game code spawns and destroys instances freely, without hitching (preallocated slots). | Planned (0.2.0) | — |

### Clocks
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| GR-10 | The project declares named **clocks** with a rate and an optional parent; an instance node can name the clock it and its subtree run on. | Built | Validation and I/O tests |
| GR-11 | **Rates are exact rationals** (`"1/3"`, `"0.5"` in files), accumulated in integer flicks: exact over an hour at any rate, and changing a rate never jumps. | Built | `accumulation_is_exact_over_an_hour`, `changing_rate_never_jumps`, `instance_times_are_exact_at_awkward_rates` |
| GR-12 | Each clock advances by its parent's advance times its rate; each instance by its clock's advance (else its parent instance's) times its own rate. Slowing an instance slows its subtree, except children on their own clock. | Built | World clock tests |
| GR-13 | Clips, mixer layers, and fades run on their instance's own time, never global time. | Built | `a_crossfade_on_a_slowed_instance_takes_longer_in_real_time` |
| GR-14 | Clocks can be **ramped** linearly (landing exactly on the target), **paused** and resumed (at the old rate), and **held by a hit-stop** for a duration of their parent's time; a second hit-stop extends to the later end. Paused or held clocks stop everything on them while siblings run on. | Built | `a_ramp_is_monotonic_and_lands_exactly_on_its_target`, `a_hit_stop_holds_for_its_duration_of_parent_time`, `a_new_hit_stop_extends_to_the_later_end` |
| GR-15 | Game code moves things on a clock by that clock's **last advance** (`cx.clock_dt`), which is zero while it's paused or held, so code motion slows and stops with the clock. A change made in a tick shows from the next tick. | Built | Game tests (`clock_dt`); the brick breaker's hit-stop tests |
| GR-16 | Editing clocks in the editor (declaring them, choosing an instance's clock) and a preview with rate controls. | Partial (2026-12-30: editing, EP-40 in [editor panels](editor-panels.md)); the preview is Later | `clocks.rs` tests in `backstage_tools` |
| GR-17 | **Rates and times have ends, and time never runs backwards.** A rate is at most 4,294,967,295; a larger one in a file is refused, and `Rate::new` returns `None`. A time is a signed 64-bit count of flicks (about 414 years); one past that in a file is refused, and arithmetic stops at the end instead of wrapping. A clock or instance that gets there stops, and so does what runs on it. | Built | `rates_have_a_largest_value`, `the_end_of_time_stops_children_too`, `scaled_time_never_runs_backwards`, `arithmetic_stops_at_the_ends`, `any_number_parses_or_is_refused` |

### The fixed tick
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| GR-20 | The world moves in **whole ticks** of `settings.tick_rate` (60 by default), which must divide a second into whole flicks (24, 30, 50, 60, 90, 120, 144, 240 do; 11 doesn't). | Built | `step_moves_one_tick_of_the_projects_rate`; validation tests |
| GR-21 | A tick runs: input, the director, (state machines), game code, then the clocks. | Built (state machines: M8) | `step` tests |
| GR-22 | The player turns real time into ticks, keeping the remainder; a frame runs at most 8 ticks and drops the rest, so a stall slows the game rather than making it catch up. | Built | `whole_ticks_and_the_remainder`, `an_hour_of_irregular_frames_is_an_hour_of_ticks`, `a_stall_runs_at_most_the_cap_and_drops_the_rest` |
| GR-23 | The same project and inputs give the same world at 30, 60, or 144 Hz frames, and with irregular frames. | Built | `the_world_is_the_same_at_any_frame_rate`, `the_same_inputs_give_the_same_game` |
| GR-24 | **Between ticks** the player draws a look-ahead copy: clocks (and so clips) exact at that moment; code-driven values interpolated from the tick's start, drawn up to one tick behind and never overshooting. Discrete values snap; `snap` cuts after a teleport. Look-ahead never runs logic. | Built | `what_is_drawn_between_ticks_is_the_world_at_that_moment`; interpolation tests |

### Input
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| GR-30 | Input reaches `step` as **one `InputFrame` per tick**: what's held at its end, what was pressed and released during it, and the pointer in stage coordinates. A tap within one tick isn't lost; key repeat presses once; losing focus releases everything. | Built | `a_hold_presses_once_then_stays_held`, `a_tap_within_one_tick_is_not_lost`, `letting_go_of_everything` |
| GR-31 | Keys are **physical**, by W3C code (WASD stays put on any layout); pointer buttons are primary, secondary, and middle; one-finger touch acts as the pointer. | Built | `every_key_name_reads_back`; player tests |
| GR-32 | The project names **actions** bound to keys and buttons; an action is held when any binding is, and an undefined one is never held. | Built | `actions_listen_to_any_of_their_bindings` |
| GR-33 | Clicks land where things are drawn, letterboxing included. | Built | Player tests (window pixels onto the stage) |
| GR-34 | Gamepads. | Planned (0.2.0) | — |

### Scenes and the director
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| GR-40 | The project's entry point is a **director**: a graph of scenes, each loading a composition, with transitions in priority order triggered by an action pressed, an event raised, or time in the scene. | Built | Graph and director tests |
| GR-41 | At most one scene change per tick; the first matching transition wins; an action fires on its press only; `After` fires on the exact tick; each event counts once. | Built | `at_most_one_scene_change_per_tick`, `an_action_changes_scene_on_its_press_only`, `after_fires_on_the_exact_tick`, `events_fire_once` |
| GR-42 | A scene change replaces the tree (old handles read as gone, the new root starts at zero) while the clocks run on; game code's own state carries over. | Built | `a_scene_change_replaces_the_tree_and_the_clocks_run_on` |
| GR-43 | Format 1 projects and movies (a root composition) load as one scene. | Built | `samples/compat/`; format tests |
| GR-44 | Scenes and transitions are made in the editor (EP-41 in [editor panels](editor-panels.md)); a graph panel for them. | Partial (2026-12-30: a list of each scene's transitions); the graph is planned (0.5.0) | `scenes.rs` tests in `backstage_tools` |
| GR-45 | Persistent world state and saves across scenes. | Planned (0.7.0) | — |

### Game code and the engine API
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| GR-50 | Game code is a **`Game`** value with `start`, `scene_started` (the start scene and each one entered), and `tick` hooks. Waiting lives in game state. It serializes with the world. | Built | Game tests |
| GR-51 | **`Cx`** is the engine API: names in (nodes by `/` path, clips, clocks, scenes, actions, groups, tags), handles out. It covers input, time, scenes and events, placement, tree and tag queries (`children`, `children_in`, `name`, `composition_name`, `tags`, `has_tag`), node properties, clips, clocks, text, sound, and the camera. | Built | Game tests (`children_queries_respect_dfs_z_order_groups_and_stale_handles`) |
| GR-52 | **Script overrides** beat animation, which beats rest values. Setting one checks everything first and changes nothing on a bad node, property, value kind, or stale handle. Overrides go with their instance. | Built | `overrides_beat_animation_and_rest`, `a_hidden_override_skips_the_subtree`; world tests |
| GR-53 | Game code shows another string in a text node (`set_text`), an override that beats the node's own text. | Built | Text tests |
| GR-54 | A `go_to` from game code takes effect at once, with `scene_started` on the next tick; an event code raises reaches the director the next tick. | Built | Game tests |
| GR-55 | A game is one binary: a library with its code and project, plus `main` calling `backstage_player::run_project` (`run_web` on the web). Movies without code run `NoGame`. | Built | `games/brick_breaker` |
| GR-56 | Game code is Rust. Our template games keep to the value-semantics subset, checked by a lint in their tests; people's projects are regular Rust, with no subset imposed. There is no interpreter before 1.0. | Partial: the early lint (`backstage_script::subset`); a fuller checker is Later | `tests/subset.rs` |
| GR-57 | Timers and a seeded random generator in the engine. | Planned (0.2.0) | — |

### Collision
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| GR-60 | Collision queries are plain values (boxes, circles): overlaps (strict, so touching isn't overlapping), contacts with a push-out, and **swept** tests, so no speed or clock rate tunnels. | Built | `collide` tests and proptests |
| GR-61 | Queries are bit-for-bit deterministic: only `+ - * /` and `sqrt`, fixed tie orders. | Built | `collide` proptests (same sweep, same bits) |
| GR-62 | Authored colliders, tiles, and a kinematic character controller. | Planned (0.6.0) | — |

### The camera
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| GR-70 | The **camera** is world state: a position game code sets, applied by `evaluate` to everything drawn and every light; interpolated between ticks; `snap_camera` cuts. | Built | `the_camera_moves_everything_drawn_and_every_light` |
| GR-71 | A **shake** jitters the view, falling linearly to zero, deterministic from the tick count. On real time it runs through any hit-stop; on a clock it holds and slows with it. A new shake replaces the running one only if stronger. | Built | `a_shake_fades_to_nothing_over_its_duration`, `the_same_tick_shakes_the_same_way`, `the_stronger_shake_wins`, `a_held_clock_holds_the_shake` |
| GR-72 | A camera that follows, with bounds, zoom, and per-scene cameras. | Planned (0.6.0) | — |

### Replays
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| GR-80 | An **input log** is every tick's `InputFrame`, stored as runs; since `step` is deterministic, it's the whole replay. | Built | `replay` tests |
| GR-81 | `state_hash` (FNV-1a over the world's and game's RON) identifies a moment; the same log gives the same hash every tick, on Linux, macOS, Windows, and `wasm32`. | Built | `the_state_hash_is_stable_and_changes_with_the_world_or_the_game`; the brick breaker's replay tests, on each of them |
| GR-82 | The player records (`--record`) and replays (`--replay`) logs; live input takes over when a log ends. | Built | Player tests |

## Authoring
- **Rust:** a game crate in `games/` (the brick breaker is the reference),
  with its project built in code and checked in as a sample.
- **RON:** clocks, actions, tick rate, and the director in `project.ron`.
- **Editor:** none of the runtime's settings yet (clocks, actions, the
  director); the Library marks scene compositions.
- **Try it:** `cargo run -p backstage_player -- samples/scenes.bs2d --input-log`
  (the director: Enter or click starts; back after 10 s), and
  `cargo run -p brick_breaker`.

## Review
- **Code reacts one tick late** to changes it makes to clocks and to the
  events it raises, because game code runs before the clocks advance.
  Kept, so a hit-stop called in a tick applies to that tick's advance.
  Revisit if a template needs same-tick reactions.
- **Look-ahead interpolates angles as plain numbers.** Fine at game speeds;
  a fast spin across 180° in one tick would turn the wrong way between
  ticks.
- **A broken brick is hidden, not despawned:** a despawned instance's
  authored node would play its defaults again. M7's spawning should give
  authored instances a way to stay gone.

## Open questions
- **Markers and listeners reaching game code** (events per marker crossing,
  UI listeners), decided with timers (M7) and state machines (M8).
- **A reusable pool** for particles and pooled objects, weighed with M7's
  spawning.

## Links
- [ADR 0008](../adr/0008-game-runtime.md): the runtime, its addendum
  (clocks, perception), and its implementation notes.
- [ADR 0009](../adr/0009-game-code.md) and [scripting](../scripting.md):
  game code.
- [Compositions and animation](compositions-and-animation.md): what
  `evaluate` does with the world.
- Roadmap: M6 (done); 0.1.0 (clocks), 0.2.0, 0.5.0, 0.6.0, and 0.7.0.
