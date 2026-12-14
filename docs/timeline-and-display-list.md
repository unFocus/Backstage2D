# Compositions, animations, and the scene

How the model in [ADR 0003](adr/0003-document-model.md) behaves. This
replaces the original Flash-style notes: there are no frames, no keyframe
spans, and no mutable display list.

[ADR 0008](adr/0008-game-runtime.md) puts a runtime **world** of
instances around this, named by handles, and a director of scenes in place
of a root composition (both built in M6). Later, state machines and
sequences join clips as controllers. The clip, mixer, and blending rules
below stay as they are.

## Compositions
- A **Composition** is a fixed **node tree** plus named **animations**. A
  director scene names the composition it shows; the start scene's is what
  the editor opens (`project.home()`).
- Nodes are groups, shapes, flipbooks, bitmaps, text, lights, nested
  composition instances, and masks. Sibling order is z-order.
- The editor shows every composition's tree in the timeline's **outliner**, with
  editor-only hide, lock, and outline on any node (see Editor panels).

## Animations
- An animation keys node properties over **time** (flicks). A 2 s tween is
  2 s at any display rate.
- Easing applies per key: hold, linear, cubic bezier, and named presets.
- **Loop modes:** once, loop, and ping-pong.
- **Markers** are named times, used for events and script cues.
- **Optional `step`** holds values for a fixed interval, for the "on twos"
  or retro look. The stored keys stay continuous.
- **Frame-by-frame** animation uses a flipbook node: its `drawing` property
  is keyed with hold keys.
- **Appearing and disappearing** is keyed visibility.

## Nesting and blending
- A nested instance is either:
  - **Synced:** it plays one of its animations on its parent's clock, with
    an offset and repeat. This is the Flash "Graphic" trick.
  - **Free:** it has its own clock and its own **mixer**.
- A **mixer** holds weighted **layers**. Each layer is an animation with
  its own start time, and a weight that is either fixed or fading linearly.
  An instance without a mixer plays its configured (or default) animation
  at full weight from time zero.
- **Runtime API** (`World`, on an instance's handle):
  - `play` switches immediately.
  - `crossfade` fades every other layer out and the target in. A layer
    that's still fading comes back without restarting, so quickly moving on
    and off a button is smooth.
  - `prune` drops layers that have finished fading out.
- **Blending rules**, for each property keyed by at least one layer:
  - **Numbers, colors (`Rgba`), and times.** With total weight `W`:
    - If `W ≥ 1`, the weighted average.
    - If `W < 1`, `rest·(1−W) + Σ wᵢvᵢ`: the remainder falls back to the
      rest value.

    So a crossfade is exactly `(1−f)·A + f·B`. A property only A animates
    eases back to rest as B takes over.
  - **Rotation and skew** take the shortest arc (350° and 10° meet at 0°).
  - **Discrete** properties (visibility, blend mode, flipbook drawing)
    come from the strongest layer. A later layer wins a tie.
  - **Synced children** follow the parent's **dominant** (highest-weight)
    layer's time.
- **Later:** blend spaces, additive layers, eased fades, and state machines.

## Evaluation rules
Implemented in `backstage_core::eval`.
- **Clocks:**
  - The root instance and **free** instances run on their own `time`,
    which `World::advance` accumulates in `step` from their clock (or their
    parent's) times their rate ([ADR 0008's addendum](adr/0008-game-runtime.md)).
    In the editor, a root-only world is evaluated at the playhead.
  - **Synced** instances run on their **parent's local animation time**
    plus `offset`. The parent's time is already looped or ping-ponged, so
    nested loops line up with the parent's loop, as Flash Graphics did.
- **Local time:** the loop mode (or the instance's `repeat`) maps the clock
  into `0..=duration`. Then `step` quantizes it. All of this is exact
  integer math on flicks.
- **Keys:** before the first key, the first value applies; after the last,
  the last. In between, the earlier key's ease applies. Discrete
  properties hold.
- **Transform order:** `T(position) · R(rotation) · Skew · S(scale) ·
  T(−pivot)`. Angles are degrees, and positive rotation is clockwise
  (y is down). The world transform is `parent · local`.
- **Inheritance:**
  - Opacity multiplies down the tree.
  - Color transforms apply the child's first, then the parent's.
  - An invisible node hides its whole subtree.
- **Painter's order:** depth-first, in child order. An instance's content
  draws before the instance node's own children.
- **Not yet:** masks (skipped for now).

## The scene
- `evaluate(project, world, now)` produces the scene to draw. It's a pure
  function, so scrubbing, seeking, and rewinding are free.
- Each property is resolved in order: **script override > blended animation
  > rest value.** The timeline and game code never fight over a shared
  object.
- Game code reaches instances by **generational handle**
  (`world::Handle`), found by a path of node names (`cx.find("hud/score")`).
  Handles name instances in the world; they aren't references, so a stale
  one is detected rather than dangling. Spawning from game code comes in
  M7.

## Editor panels
- **Structure and time are separate.** The node tree is fixed and
  animations only key properties: nothing enters or leaves by playhead
  position. So the tree's structure (order, grouping, names,
  hide/lock/outline) is an **outliner** that works the same whatever
  animation is shown, and the keys of one animation sit beside it. (In
  Flash a layer's content changed per keyframe, so layers and time had to
  share one interface; here they share one panel only to save showing the
  tree twice.) Until 2026-12-13 the outliner was a separate Layers panel
  that the timeline mirrored; they're one panel now
  ([editor panels](specs/editor-panels.md), EP-1).
- **The outliner** is the timeline's left column: the edited composition's
  tree. Groups expand and collapse (session state, not saved; everything
  starts expanded), and double-clicking a name or pressing F2 renames it.
  Each row's keys are drawn beside it (`tree::visible_rows`, aligned to the
  rows' real positions); a collapsed row's keys are its whole subtree's,
  drawn dimmer. An instance has no expander: its content is another
  composition. The key area can be hidden (Keys), leaving the outliner.
- **Hide, lock, and outline** are toggles on each outliner row. They're
  editor-only (saved with the project, undoable, never seen by playback)
  and apply to the node's subtree; a toggle that's only inherited shows
  faded. Hidden nodes aren't drawn on the editor's stage, outlined ones are
  drawn as thin outlines in the node's colour (the swatch on its row), and
  locked ones can't be edited in Properties or picked on the stage.
  Hidden and locked rows' names are dimmed.
- **Library** lists production items in sections (compositions, the start
  scene marked; materials; bitmaps; fonts; sounds), each sorted by name, and
  highlights the composition being edited. Double-clicking a composition
  edits it, straight from the root. **Imports** lists the files behind
  them.
- **Entering a composition** (Flash's "edit symbol"): double-clicking an
  instance in the outliner edits the composition it shows (F2 still renames it).
  A breadcrumb over the stage's top-left corner ("Stage › Ball") goes back
  out, and is hidden at the root. The composition is edited **in
  isolation**: the stage shows only it, with its origin (registration
  point) at the stage centre and a small dark cross there. Entering or
  leaving clears the selection, expands every group, and shows that
  composition's default animation paused at 0. The editor sends the edited
  composition with the playhead (`ToStage::Transport`, protocol v4), so a
  restarted stage comes back in it. Editing in place, with the parent shown
  around it, can come later.
- **Selection** is an ordered list of nodes of the composition being
  edited, the last one primary; Properties shows the primary. Panels set it
  to one node; on the stage, Shift+click and the marquee select several.
  Escape, a click on empty stage, or a click below the timeline's rows
  clears it. The editor owns it and the
  stage mirrors it (`ToStage::Selection`, ADR 0005).
- **Properties** shows the selected node's *rest* values (and a shape's or
  text's material), or the document settings and lighting when nothing is
  selected, or a material clicked in the Library (EP-6). Every change is a command (`SetRest`,
  `RenameNode`, `SetSettings`), so it's undoable. A property the shown
  animation keys is marked ◆: editing it changes the rest value, not the
  keys. (Key editing comes later.)
- **Keyboard:** the window-level shortcuts (Enter, Escape, arrows, Ctrl+Z)
  step aside while a text field or spin button has focus, or a popover is
  open, so those keep their own keys.

## Editing aids (not playback)
- **Time grid:** keys and the timeline's playhead snap to N ticks per
  second (default 60; 30 for classic games). The timeline's Snap toggle and
  grid menu change `EditorPrefs`, which is an undoable edit saved with the
  project.
- **The editor's playhead:** the editor owns a transport (the edited
  composition, the animation it plays, its clock, and whether it's playing) and
  sends it to the stage (`ToStage::Transport`), again whenever a stage
  connects. So a restarted stage comes back at the same moment. The stage
  starts paused at 0, as in Flash. Enter plays and pauses, and scrubbing
  pauses. Seeking just evaluates another moment (`evaluate` is pure), so
  free-running nested instances move with it. Without a `Transport`, the
  stage (and the player) plays the default animation from zero.
- **Spatial grid:** with snapping on (Ctrl+', or the Properties panel's
  document view, saved in `EditorPrefs`), moves put the primary node's pivot
  on the grid and scale handles put the dragged corner on it. The grid shows
  while snapping is on.
- **Pixel-art mode** (project setting): whole-pixel positions and
  nearest-neighbor bitmaps.

## Open questions
- Event model for input: capture/bubble like the DOM, or simpler routing
  through state machines?
- Masks: exact clipping semantics and nesting limits.
