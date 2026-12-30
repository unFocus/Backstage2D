# Spec: compositions and animation

**Status:** Built through M6, except where a requirement says otherwise.
Replaces `timeline-and-display-list.md` (2026-12-14). The model is
[ADR 0003](../adr/0003-document-model.md)'s; the runtime around it (the
world, clocks, the director) is [game runtime](game-runtime.md), and how
the editor shows it is [editor panels](editor-panels.md).

## Intent
Flash's reusable animated symbols, without frames or a mutable display
list. A composition is a fixed tree of nodes plus named animations that key
their properties over **time**, so a 2 s tween takes 2 s at any display or
tick rate. Compositions nest, and nested instances either follow their
parent's time (Flash's Graphic) or run on their own with a mixer that
blends animations, so a button can crossfade between states smoothly
however quickly the pointer moves on and off.

Evaluating is a pure function of the project, the world, and a time, so
scrubbing, seeking, rewinding, and replays come free.

## Requirements

### Compositions and nodes
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| CA-1 | A **composition** is a fixed node tree plus named animations. Nothing enters or leaves the tree by time: appearing and disappearing is keyed visibility. | Built | Core validation tests |
| CA-2 | Nodes are groups, shapes, flipbooks, bitmaps, text, lights, nested composition instances, and masks. Sibling order is z-order. | Partial: bitmaps aren't drawn yet, and masks are skipped (`masks_are_skipped_for_now`) | `eval` tests |
| CA-3 | There's no root timeline: a director scene names the composition it shows ([game runtime](game-runtime.md)). | Built | Director tests |
| CA-4 | Nodes carry editor-only **hide, lock, and outline** flags that playback never sees and publishing strips. | Built | Movie tests (flags dropped); `backstage_stage::view` tests |

### Animations
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| CA-10 | An animation keys node properties over time, in flicks. Before the first key the first value holds; after the last, the last. | Built | `before_after_and_on_keys` |
| CA-11 | Easing is per key: hold, linear, cubic Bézier, and named presets. | Built | `ease` tests (`matches_reference`, `monotonic_for_monotonic_curves`) |
| CA-12 | Loop modes: once, loop, and ping-pong. An instance's `repeat` overrides the animation's. | Built | `once_clamps`, `loop_wraps_exactly`, `ping_pong_reflects`, `repeat_overrides_loop_mode` |
| CA-13 | An optional **step** holds values for a fixed interval (on twos, or a retro look); the keys stay continuous. | Built | `step_quantizes` |
| CA-14 | Frame-by-frame animation is a flipbook node whose `drawing` property is keyed with hold keys. | Built | `flipbook_follows_hold_keys` |
| CA-15 | **Markers** are named times in an animation, for events and script cues. | Partial: stored and validated; nothing reads them yet (see [scripting](../scripting.md)) | Validation tests |
| CA-16 | All of this is exact integer math on flicks: local time is always within the animation. | Built | `always_within_duration`, `endpoints_are_exact` |

### Nesting and blending
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| CA-20 | A **synced** instance plays one of its animations on its parent's local animation time plus an offset, so nested loops line up with the parent's loop. | Built | `eval` tests |
| CA-21 | Synced children follow the parent's **dominant** (highest-weight) layer's time. | Built | `synced_children_follow_the_dominant_layer` |
| CA-22 | A **free** instance runs on its own time ([game runtime](game-runtime.md)'s clocks) with a **mixer** of weighted layers, each an animation with its own start time and a fixed or linearly fading weight. Without a mixer it plays its configured (or default) animation from zero. | Built | `mixers_shift_free_instances`, `weights_fade_linearly_and_clamp`, `explicit_full_weight_layer_matches_the_implicit_default` |
| CA-23 | On an instance's handle: `play` switches at once; `crossfade` fades every other layer out and the target in, and a layer still fading comes back **without restarting**; `prune` drops layers that have finished fading out. | Built | World tests (`crossfade_from_implicit_default`, `prune_drops_only_finished_fade_outs`, `zero_duration_crossfade_is_play`) |
| CA-24 | **Numbers, colours, and times blend** by weight. With total weight `W ≥ 1`, the weighted average; with `W < 1`, `rest·(1−W) + Σ wᵢvᵢ`. So a crossfade is exactly `(1−f)·A + f·B`, and a property only A animates eases back to rest as B takes over. | Built | `crossfade_endpoints_are_exact`, `partial_weight_falls_back_to_rest`, `over_unity_weights_normalize` |
| CA-25 | **Rotation and skew** blend along the shortest arc (350° and 10° meet at 0°). | Built | `angles_take_the_shortest_arc` |
| CA-26 | **Discrete** properties (visibility, blend mode, a flipbook's drawing) come from the strongest layer; a later layer wins a tie. | Built | `discrete_takes_the_strongest_later_wins_ties` |
| CA-27 | Blend spaces, additive layers, and eased fades. | Planned (0.5.0, with state machines) | — |

### Evaluation
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| CA-30 | `evaluate(project, world, now)` is pure and deterministic, and gives a flat scene of draw items. An empty or root-only world is valid: an instance with no live instance bound plays its defaults. | Built | `deterministic`, `empty_root_only_and_loaded_worlds_draw_alike`, `instances_added_after_loading_play_their_defaults` |
| CA-31 | Each property resolves as **script override > blended animation > rest value**, so the timeline and game code never fight over a shared object. | Built | `overrides_beat_animation_and_rest` |
| CA-32 | Transform order is `T(position) · R(rotation) · Skew · S(scale) · T(−pivot)`, in degrees, positive clockwise (y is down); a node's world transform is `parent · local`. | Built | `rotation_is_around_the_pivot`, `scale_and_skew_follow_the_documented_matrix` |
| CA-33 | Opacity multiplies down the tree; colour transforms apply the child's first, then the parent's; an invisible node hides its whole subtree. | Built | `color_transforms_compose_child_first`, `parents_compose_and_invisible_subtrees_are_skipped` |
| CA-34 | Painter's order is depth-first in child order; an instance's content draws before the instance node's own children. | Built | `eval` tests |
| CA-35 | **Masks** clip what's under them. | Planned: skipped by `evaluate` for now | `masks_are_skipped_for_now` |
| CA-36 | Any composition can be evaluated on its own (`evaluate_from`), as the editor does when you enter one. | Built | `evaluate_from_any_composition` |

## Authoring
- **Editor:** the outliner shows the tree; Properties edits rest values;
  stage drags and nudges key animated properties at the playhead and set
  rest values for the rest ([ADR 0006](../adr/0006-on-stage-editing.md)).
  Keys can be moved, eased, and removed on the timeline
  ([EP-28](editor-panels.md)), a property's first key is made in Properties
  (EP-11), and animations are added, named, timed, and deleted in the
  timeline's animation menu (EP-30). The mixer is game code's.
- **Rust:** `backstage_core::sample` and the brick breaker's `project.rs`
  build compositions and animations in code.
- **RON:** project files by hand.
- `cargo run -p backstage_core --example scene_dump -- samples/bounce.bs2d 0.5s [--crossfade squash@1s/0.2s]`
  prints an evaluated scene.

## Review
- **Group opacity isn't isolated:** overlapping children of a
  half-transparent group each blend on their own, as in Flash without
  "cache as bitmap" ([rendering](../rendering.md)). Should a group be able
  to fade as one layer (render layers, M8)?

## Open questions
- **Events from input:** capture and bubble like the DOM, or simpler
  routing through state machines?
- **Masks:** exact clipping semantics and nesting limits.
- **Markers:** how they reach game code (an event per crossing, read in
  `tick`?), decided with timers in M7.

## Links
- [ADR 0003](../adr/0003-document-model.md): the document model, the
  scene, and time.
- [ADR 0008](../adr/0008-game-runtime.md): compositions as templates; the
  world and controllers.
- Roadmap: M1 (the model and `evaluate`); 0.5.0 (state machines,
  blend spaces).
