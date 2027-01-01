# ADR 0006: On-stage editing: drags are stage gestures that commit commands

**Status:** Accepted (2026-10-11). Builds on
[ADR 0002](0002-stage-process-isolation.md) (edit hooks live in the engine),
[ADR 0004](0004-commands-and-document-authority.md) (the stage is the
document's only writer), and [ADR 0005](0005-edit-state.md) (gestures are
stage state).

## Context
M4 makes the stage an editing surface:
- clicking and marquee selection (steps 2–3)
- moving what's selected by dragging it (step 4)
- scale and rotate handles (step 5)

Three questions came up:
- who runs a drag
- what it shows while it's under way
- where its values go when the property is animated

## Decision

### The stage runs the gesture
The stage handles the press, the moves, and the release. It has the
geometry, and it draws the result on its next frame without a round trip.
A gesture is **stage state** (ADR 0005): short-lived, owned by the stage,
and lost if the stage crashes (at most the drag in progress).

- **Starting a move:** a press on a node that is selected once the press
  has picked. That's any plain press on a node, or one already in a
  multi-selection. It moves **every** selected node.
- **Going live:** after 3 logical pixels of movement (the same threshold as
  the marquee). A press and release in place is a click and edits nothing.
- **Releasing** commits **one** command (a `Batch` for several nodes or
  properties). One drag is one undo step.

### A preview on a copy of the document
When the drag goes live, the stage clones the document. On each move it:
- undoes the previous provisional command on the clone (with its inverse)
- applies the new one, built against the real document
- draws the clone, so boxes and hover follow it too

**It's exact:** it goes through the same `evaluate` as everything else,
keys included. The renderer's mesh cache is keyed per project, so it clears
once when drawing switches to the clone and once when it switches back.

### The stage commits its own command
The stage is the only writer (ADR 0004), so it applies the drag's command
itself and broadcasts `Committed { request: None }`. The editor's
`WorkingCopy` takes it like any other commit: it autosaves it, and Undo
reverses it.

### Where values go: keys on animated properties
`backstage_edit` holds the rule, so the stage's drags and the
editor's arrow-key nudges write the same thing:
- **A property with a track in the shown animation** gets a key at the
  playhead's animation-local time. A key already there keeps its ease; a
  new one is linear.
- **Any other property** changes the node's rest value.
- **Each property is decided on its own.** A node keyed on X but not Y gets
  a key for X and a rest change for Y.

This is ADR 0002's "dragging an object in the middle of a tween edits or
creates a keyframe". Flash's motion tweens behaved the same way.

The key time is taken **when the drag goes live**, not at the press. A pause
of playback caused by the press has arrived by then.

### The delta is mapped into each node's parent space
`evaluate` now records each node of the evaluated composition, groups
included, in `Scene.nodes` with its evaluated props and world transform.
`edit::move_nodes`:
- maps the pointer's stage-space delta through the inverse of each parent's
  world linear part
- adds it to the node's position at the playhead

A node inside a scaled or rotated group follows the pointer exactly. A
node whose ancestor is also selected is left to move with it.

### Cancelling
A move ends without committing on any of these:
- `CancelGesture`. The editor sends it on Escape **while its own drag
  gesture on the stage section is held**. Otherwise Escape deselects as
  before, so the editor needs no state from the stage.
- Any commit, since the preview was built on the old document.
- A `Load`.
- A `Selection` that differs from the stage's mirror. The editor's echo of
  the stage's own pick is equal, so it doesn't cancel.

A `Transport` mid-drag doesn't cancel. The preview follows it, and the key
time is already fixed.

### Handles (M4 step 5)
**One selected node** gets free-transform handles:
- **The box:** the node's own bounds, measured in its own space, so it turns
  and skews with the node. It's padded 2 logical pixels on screen.
- **8 scale handles** at the corners and edge middles.
- **Rotate zones** within 16 logical pixels outside the corners.
- **The pivot** (registration point), drawn as a diamond.

**Hit priority:** handle, then rotate zone, then the node (a move), then
empty space (a marquee).

**Scaling:**
- `edit::scale_node` keeps the **opposite handle** fixed. Alt keeps the
  pivot fixed instead.
- The dragged handle follows the pointer.
- The position compensates, so the anchor doesn't move.
- An edge handle changes one axis. Shift on a corner keeps the aspect ratio.

**Rotating:** `edit::rotate_node` turns about the pivot by the angle the
pointer sweeps around it, and Shift snaps the result to 15°.

**Several selected nodes:**
- Each keeps its own box. They share one stage-aligned box, padded 6
  pixels so it clears theirs, with **corner handles only**, rotate zones
  past its corners, and its centre as the pivot.
- **A corner scales them all evenly** about the opposite corner (Alt: the
  centre).
- **Past a corner turns them all** about the centre. Shift snaps the turn
  to 15° steps; the nodes may start at different angles.
- `edit::transform_nodes` moves each node's pivot point through the same
  turn and scale, adds the angle to its rotation, and multiplies its scale.
- **This is exact when the nodes' parents neither skew nor scale
  unevenly.** Under such a parent, a node's own rotation and scale can't
  express the shared transform, and it drifts. Non-uniform scale is
  single-node only for the same reason.

Handle drags write X, Y, ScaleX, ScaleY, and Rotation through `set_values`,
so they key animated properties like a move, with the same preview,
commit, and cancellation.

**Cursors:**
- The stage reports `ToTools::Cursor(CursorKind)` for what's under the
  pointer, only when it changes (protocol v9):
  - **default** over nothing
  - **pointer** over a node to pick
  - **move** over a selected one
  - a **resize arrow** along a handle's direction on screen, so it turns with
    the node
  - **crosshair** for rotate, since there's no standard rotate cursor
- The editor sets it on the stage section.
- The stage's own pointer crosshair, a debug aid since M0.5, is gone. The
  latency probe now watches the hover box instead.

### Snapping (M4 step 6)
- **One switch:** `EditorPrefs.spatial_snap` turns snapping on and shows
  the grid. `spatial_grid` is the spacing. The Properties panel's document
  view edits both, and Ctrl+' toggles snapping. They're saved with the
  project, like the time grid. (Since 2026-12-15 they're editor view
  state that the stage mirrors, not edits: ADR 0005's addendum.)
- **Where the grid sits:** through the edited composition's origin. That's
  the stage's corner for the root, and the stage centre for an entered
  composition.
- **Moves:** the **primary** node's pivot lands on a grid point
  (`edit::snapped_move`), and the rest of the selection moves by the same
  amount.
- **Scale handles** (one node or a shared box): the point the handle is
  dragged to snaps, so the shape's true corner lands on the grid.
  - Handles are measured on the true bounds. The 2 or 6 px padding is only
    how the box is drawn.
  - A press keeps its offset from the handle, so nothing jumps when you
    grab it.
- **Not snapped:** rotation (Shift has 15° steps), the marquee, and arrow
  nudges.

### Arrow keys
They nudge the selection by 1 stage pixel, or 10 with Shift (Flash's
convention). The editor does this with the same `edit::move_nodes`,
submitting the command as usual, so nudges key animated properties too.
They replaced the debug nudge.

## Addendum (2026-12-22): editing points
The Points tool (DE-4) edits one shape's points, handles, and edges with the
same gesture: a preview on a copy, one command on release, the same
cancelling.

- **The edits are `backstage_edit::outline`'s,** pure functions on a shape.
  Each becomes a `SetNodeKind` (`edit_points`), so there's no new
  command. A drawing isn't animated, so no key is written; animating points
  is a milestone of its own (the roadmap's "Animated drawings").
- **The points selected are stage state,** like the hover, not edit state:
  no panel shows them, and they mean nothing once the shape has other
  points. The stage tells the editor only what the tool's buttons need
  (`ToTools::Points`), and the editor's buttons and keys act on them through
  `ToStage::Points` (protocol v18).
- **Corner or smooth is worked out from the handles,** never stored, so the
  file format doesn't change and imported art needs no conversion. A little
  more bend is allowed on very short handles, which an SVG's rounding tilts.
- **Relief follows by matching:** a layer whose outline equals the path's
  before the edit gets the same edit. Linking them in the file was the
  alternative; it would change the format for the same result.
- **The renderer is told** (`Renderer::redraft_shape`): it caches meshes and
  relief by a shape's address, which a preview's edits don't change. The
  relief is baked in full while dragging if that takes under about 8 ms, as
  every shape in the samples does (at most 4 ms, release build), and
  coarsely if not, until the release.

## Addendum (2026-12-22): drawing shapes
The drawing tools (DE-2) are the same kind of gesture: a preview on a copy,
one `AddNode` on release, and the same cancelling. The new node is then
selected.

- **The figure is `backstage_edit`'s** (`Figure::stretch` and
  `draw_shape`): pure functions of the drag's two ends and the current paint.
- **Both ends snap** to the grid when it's on, before Shift evens them out.
  Both happen in stage space, and the finished outline is then mapped into
  the root's, so a square is square whatever transform the root has.
- **The preview's node is changed in place.** Taking it out and putting it
  back on each move could shift other nodes in memory, and the renderer's
  caches know shapes by their address.
- **The node's origin is the figure's middle,** so it turns and scales about
  its centre.
- **Handles show only with the Select tool,** the one that drags them.

## Alternatives considered
- **A preview that overrides the drawn scene** (offset each moved item's
  transform) instead of cloning the document. It's cheaper, but not exact
  through keys or for nested content, and it would need a second code path
  for every future handle. The clone costs one copy per drag.
- **The editor runs drags** (with the stage sending positions back). ADR
  0002 put on-stage tools in the engine, so that a drag is drawn with no
  round trip. Nothing here argues against that.
- **Separate commits per move** with coalescing. That gives one undo step
  only with a merge rule, and floods the log and the autosave. One commit
  on release is simpler.

## Consequences
- `Scene` has `nodes` (the evaluated composition's own nodes).
  `evaluate` stays pure.
- `backstage_edit` (`At`, `set_values`, `move_nodes`) is the shared
  home for direct-manipulation edits. Step 5's handles will add rotate and
  scale there.
- The editor's Properties panel edits through `set_values` too, so it keys
  animated properties as a drag does (since 2026-12-26; see the addendum).
- Projects are cloned once per drag. If documents grow large enough for
  that to matter, the preview can switch to applying and undoing commands
  on the document itself.

## Addendum (2026-12-23): the pen
The Pen tool (DE-2) draws one path over many presses, so it can't be a gesture
that ends with a release. The path is held beside the gesture, and shown on a
copy of the document as a drawing is.

- **One entry, when it's finished.** An entry a point would leave half-drawn
  paths in the undo history. The cost is that a save leaves the path out and a
  stage crash loses it. New, Open, Close, and Quit would lose it for good, so
  they finish it first, and ask about unsaved changes once it's committed.
- **`CancelGesture` drops only the press held,** putting the points back as
  they were before it.
- **Escape between presses finishes the path** instead of throwing it away:
  it was never in the document, so undo couldn't bring it back. A finished
  path that isn't wanted is one undo away.
- **An edit committed meanwhile doesn't cancel it.** Its points are in stage
  coordinates, so the preview is made again on the new document, and follows
  a root that moves with the playhead. Another tool
  or composition finishes it; in the second case it isn't selected, since the
  editor's selection has moved on.
- **An open path has only the stroke.** The current fill would cover every
  open curve, and curves are what grooves are made from.

## Addendum (2026-12-24): the bucket
The Bucket (DE-6) has no drag to preview, so it isn't a gesture: the press
itself commits one `SetNodeKind`.

- **It paints a path, not a shape.** Imported art can have many paths in one
  node, so the stage looks for the path hit, not only the node.
- **What it can paint differs from what a click picks.** A closed path counts
  without a fill, or an outline could never be filled. An open one without a
  fill doesn't: it's a line, and a fill would cover its curves. Contours are
  judged one by one, and a closed one that encloses nothing is a line too.
- **A path with no paint lets the click through,** as it does for Select:
  filling something unseen would cover what was clicked.
- **Art of another composition is in the way,** rather than let through:
  painting something hidden under what was clicked would surprise. Entering
  the instance paints its art.
- **The selection stays,** so painting several paths in a row doesn't disturb
  what's being worked on.

## Addendum (2026-12-25): carving lines
Relief belongs to one shape, but a line drawn or imported is a node of its
own. Edit → Carve Lines into Shape (DE-21) combines them: `carve_lines` in
`backstage_edit` gives the body the lines' paths and grooves, and removes
their nodes.

- **Combined, rather than one node naming another.** A shape's relief stays
  its own data, so the file format, the bake, and its cache don't change, and
  the brick breaker's own bricks are built this way. The cost: a carved line
  is no longer a node to move, only points to edit.
- **The body is selected, not guessed.** What lies under a line can be several
  shapes, and carving the wrong one would be easy to miss.
- **What a path can't hold is refused** (keys, opacity, a colour transform, a
  blend mode, children), rather than dropped.
- **Relief lines follow by matching too.** A line whose points are its path's
  contour, flattened (`outline::lines`), is flattened again after an edit, and
  goes when the contour does. That flattening is part of what files mean by
  "the same line": changing `LINE_TOLERANCE` would leave the grooves saved
  before it where they are when their paths are edited.

## Addendum (2026-12-25): drawing modes
In a drawing mode (DE-7) a shape drawn joins or cuts those it's over.
`draw_into` in `backstage_edit` turns the `AddNode` a drawing ends with into
one entry of commands that exist already, so it undoes exactly.

- **Decided at the release, not on each move.** Curve work on detailed art
  takes too long to repeat with every move. Until then the shape shows on
  top, which looks nearly the same once merged (a cut shape's stroke runs
  round its new hole, and shows if it's wider than the new shape's); one that
  cuts shows only its edge, since its paint is never used. The stage keeps
  sending heartbeats while it works, or the editor would take it for hung.
- **A failure falls back to what was drawn.** In Merge and Add, curves that
  can't be worked out leave the shape by itself rather than lose it. A cut
  has nothing to fall back to, so it changes nothing.
- **Merge never deletes what it can't give back.** A shape it hides whole
  stays. One it would bridge stays if either has relief or animation, if it
  has children or a name someone gave it (game code finds nodes by name), or
  if something drawn between the two could end up covered.
- **A shape is never joined where it would be hidden.** The new shape was
  drawn on top, but joining puts it at the other's depth. If anything still
  drawn over that one could cover it, it stays a shape of its own. That's
  judged by boxes, strokes included; text and bitmaps have no size here, so
  they always count.
- **A see-through fill cuts nothing in Merge,** since it hides nothing.
- **It grows the topmost match,** where Union grows the lowest: the new shape
  was drawn on top, so its place should change as little as possible.

## Addendum (2026-12-26): Properties edits at the playhead too
Properties showed and edited rest values, even of a keyed property, so an edit
could change nothing on the stage. It now follows this ADR's rule for where
values go (EP-11).

- **What's shown is what's edited:** a keyed property's value at the playhead,
  sampled by the editor (`At::props`), or any other's rest value.
- **◆ is what starts a track.** `set_values` still never does: an edit of a
  property without keys is an edit of its rest value. `key_here` adds a key
  with the value shown, so adding one never moves anything.
- **A key added by ◆ takes the ease of the key before it,** unlike one made by
  an edit or a drag, which is linear. It marks a moment of a motion that's
  there already, which a linear key in a held stretch would change. An eased
  stretch is still reshaped a little, being two curves then.
- **A keyed property's rest value has no field.** It shows only when no
  animation keys the property, so a second field for each would mostly
  confuse. ◆'s tooltip says it, and its menu sets it from the playhead.

## Addendum (2026-12-29): the Text tool asks the editor
Like the Bucket, the Text tool (EP-35) has no drag to preview. Unlike every
other tool, its press doesn't commit on the stage (protocol v28):

- **The stage says what was pressed,** `AddText` with a place or `EditText`
  with the text there, and the editor submits the new text as it does what's
  dropped from the Library. Only the editor has what a new text needs: the
  look of the last one edited, and the default font's bytes, which go to the
  stage before the entry that declares them (ADR 0004).
- **The font and the text are one entry,** so undoing a project's first text
  leaves it as it was. The next one uses the bytes the editor still holds.
- **The words are typed in Properties,** which gets the focus once the stage
  has committed the text.
- **A double-click adds one text.** Its first press adds one, and the grid may
  put that beside the pointer, so the editor takes a second press, by the
  desktop's double-click time and distance, for the text just added.

## Addendum (2027-01-01): Grid Paint
`Tool::Grid` runs `Gesture::GridPaint` using the same cloned-document preview
and single-entry commit pattern as other stage gestures:

- **Live preview on a clone:** on press, `GridPaint::start` clones the
  document and resolves (or auto-creates) the target group; as the pointer
  visits cells during the drag, each cell is painted (replacing the tiles in
  that cell, or retouching one of the same composition) or erased (when erase mode or Alt is held) on the
  preview clone.
- **One `Batch` on release:** releasing commits all commands accumulated across
  the stroke as a single undoable `Batch` entry (or commits nothing if no cells
  changed).
- **`CancelGesture` cancels cleanly:** Escape while held, or a conflicting
  commit, `Load`, or tool change, drops the gesture and its preview clone
  without modifying the document.
- **What counts as a tile:** every instance in a named target group, but in
  the root only those named as the painter names them. The root also holds the
  background, the ball, and the like, which a stroke mustn't take. A tile
  renamed by hand there is no longer the painter's.
