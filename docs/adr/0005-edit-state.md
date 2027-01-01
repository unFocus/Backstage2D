# ADR 0005: Edit state lives in the editor; the stage mirrors it

**Status:** Accepted (2026-10-02). Amends
[ADR 0002](0002-stage-process-isolation.md) Decision 1, which had the stage
owning the selection.

## Context
ADR 0002 put the selection in the stage, next to the document and the
in-progress gesture. M3 built the panels (timeline, Layers, Properties,
Library), and the selection ended up in the editor, where every panel
lives. Before M4 adds on-stage picking and transform handles, both sides
need to know the selection, and one of them has to own it.

The stage doesn't write files. It decides the order of commits to the
document. The editor saves from its own copy, which is hash-checked to
match the stage's (ADR 0004). Exports will also come from the document.
So neither saving nor exporting needs the stage to own editor state.

## Decision

### Three kinds of state
1. **The document.** Content, plus the editor settings saved with it
   (hide/lock/outline flags, the time grid).
   - It changes only through commands, and the stage decides their order
     (ADR 0004).
   - It's saved and exported.
2. **Edit state.** The selection, the playhead, the edited composition (the
   breadcrumb), and the expanded tree nodes.
   - It's per session: never saved and never undone.
   - **The editor owns it.**
   - The stage gets a mirror of what it needs: `ToStage::Transport` (the
     edited composition and the playhead) and `ToStage::Selection`. Both
     are sent on every change and again on every connect, so a restarted
     stage comes back with them.
3. **Stage state.** Hover, and the gesture in progress (a drag).
   - It's short-lived and owned by the stage.
   - It's lost if the stage crashes, as ADR 0002 §3 already allows.

### The selection
- `{ comp, nodes }`: an ordered list of nodes in the edited composition. The
  last entry is the **primary**.
  - Properties shows the primary.
  - Multi-select UI comes with M4 (marquee, shift-click). The protocol
    carries a list from the start.
- The stage's mirror ignores a selection for a composition other than the
  one it shows, and nodes that no longer exist (`Selection::shown`).
- Commands stay addressed by explicit IDs. An operation on "the selection"
  is turned into node IDs by the editor before it's submitted.

### Picking on the stage (M4)
Decided before M4, and built in its second step (protocol v7):
1. The stage hit-tests the click or marquee, since it has the geometry.
2. It applies the result to its mirror **immediately**, so handles appear
   on its next frame with no added latency.
3. It reports `ToTools::Picked { comp, nodes, mode: Replace | Add | Toggle }`.
   `PickMode::apply` (in the protocol crate) is the one rule both sides
   use. The editor ignores a pick for a composition it has since left.
4. The editor applies that to its selection and sends `Selection` back.
   The echo matches what the stage already shows.

What a click picks:
- **Normally:** the outermost group, meaning the child of the composition
  root that holds the hit.
- **Ctrl:** the deepest node.
- **Inside an instance:** always the instance.
- **Locked nodes:** skipped, so the click reaches what's under them.

How a press changes the selection:
- **On a node:** it replaces the selection. If the node is already
  selected, nothing changes, so a drag can move a whole multi-selection.
  Shift toggles the node.
- **On empty space:** the selection is cleared. Shift leaves it alone.

Picks happen on the press, not the release, so a drag starts from the same
press.

The marquee (M4 step 3):
- **Starting one:** a press on empty space, after it has cleared the
  selection (or not, with Shift).
- **Becoming live:** once the pointer has moved 3 logical pixels. Until
  then, the press is a plain click.
- **What it selects:** every unlocked node whose bounds touch the
  rectangle, by the same rules as a click (Ctrl for the deepest nodes).
  They come in painter's order, so the topmost is the primary.
- **On release:** `Picked { Replace }`, or `{ Add }` with Shift. Nothing is
  sent if the selection wouldn't change.
- **While dragging:** what the marquee would select gets hover boxes.
- **Cancelling:** `CancelGesture` drops it.

If both sides change the selection at the same time, the editor's
`Selection` wins, because the editor is the authority. A drag acts on the
nodes the stage showed as selected when it started.

## Alternative considered: the stage owns the selection
**For:**
- One hub for any future clients in several processes.
- Commands on "the selection" could be worked out at commit time, in
  commit order.
- On-stage drags are always in step with the authority, with no echo.
- It matches ADR 0002 as first written.

**Against:**
- Every panel click waits for the stage. The stage reads messages once per
  tick, so panels would lag by up to a frame plus the reply.
- Nothing can be selected while the stage is down, restarting, or never
  started (a project that failed to load).
- The selection dies with the stage, unless the editor keeps a copy. That
  is this decision again, with the authority on the side that crashes.
- Session state ends up next to the document, which deliberately excludes
  it.

All panels live in the editor process, so a single owner there already
reaches every panel (`refresh_panels`). Stage ownership wouldn't add
listeners, only a hop before them.

**Revisit if** panels in several processes, or collaborative editing,
become a goal. The stage would then probably be the hub for both the
document and the selection. The messages are symmetric (`Selection` one
way, `Picked` the other), so moving the authority would stay a local
change.

## Consequences
- **Protocol v5** adds `ToStage::Selection`. **v7** adds `ToTools::Picked`.
- **Editor:** `App.selection` is a `Vec<NodeId>`. `SelectionSync` sends it
  when it changes, and again after a stage connects.
- **Stage:** `selection::Selection` holds the mirror, drawn as selection
  boxes. Hover is stage state: a lighter box around what a click would pick.
- The arrangement matches `Transport`. Both are mirrors of edit state, so
  a restarted stage needs nothing beyond `Load`, `Transport`, and
  `Selection` (and `Prefs`, below).

## Addendum (2026-12-15): editor prefs are view state, not edits
`EditorPrefs` (the time grid and its snap, the spatial grid and snapping,
the timeline's hidden keys) were a field of `Project`, changed through a
logged `SetEditorPrefs` command. So Ctrl+Z could undo a view toggle instead
of an edit, and a toggle marked an unedited project as changed. DE-50 and
DE-51 add more view toggles, so this was settled first.

- **The editor owns the prefs**, beside the document in its `WorkingCopy`,
  not in it: `Project` has no `editor` field, and `SetEditorPrefs` is gone.
  Changing them takes no sequence number, adds nothing to undo, and doesn't
  make the project dirty.
- **The stage mirrors them** with `ToStage::Prefs` (protocol v14), sent on
  every change and after every `Load`, like `Selection`. The stage uses
  them for the grid it draws and the spacing drags snap to.
- **They're still saved in `project.ron`**, so the file format doesn't
  change. `save_with_prefs` writes them and `load_editor_prefs` reads them,
  while `save` and `load` deal only in the document (and `to_files`, which
  the document hash covers, writes the defaults). A change to prefs alone
  is saved by the next Save; closing without saving drops it, with no
  prompt.
- Old recovery logs holding a `SetEditorPrefs` entry no longer replay.
  Accepted: they're local and short-lived.

## Addendum (2026-12-17): the tool is edit state too
The tool strip's tool (Select, Light, and since 2026-12-22 Points; DE-40, DE-4) decides what a press on the
stage does, so the stage needs it, like the selection. The editor owns it
and the stage mirrors it with `ToStage::Tool` (protocol v16), sent on each
change and after every `Load`. Unlike prefs it's session state: never
saved, and every session starts with Select. A gesture belongs to the tool
that started it: switching tools drops one in progress.

Since 2026-12-22 the drawing tools (DE-2) join the strip, and the fill and
stroke they give new shapes are edit state in the same way: the editor owns
them and the stage mirrors them with `ToStage::Paint` (protocol v19), sent on
each change and after every `Load`. They're session state too, and selecting
a shape doesn't change them. They're solid colours only: a gradient's ends
are in the shape's own units, so it's given one in Properties once drawn.

Since 2026-12-23 a path being drawn with the Pen tool is stage state, as the
selected points are: never saved, and lost with the stage. The stage reports
how far along it is with `ToTools::Pen` (protocol v20), because some keys
belong to the path while there is one (Enter, Escape, Backspace, undo, and
redo). The editor turns those, and the options bar's buttons, into
`ToStage::Pen`.

Since 2026-12-24 the Bucket (DE-6) paints with the same current fill.
`ToStage::Paint` therefore carries the fill's colour and, apart from it,
whether new shapes get one (protocol v21): the Bucket has a colour also when
they don't.

Since 2026-12-25 the drawing mode (DE-7) is edit state in the same way,
mirrored with `ToStage::DrawMode` (protocol v23), and starts as Merge. The
stage works out what a drawn shape joins or cuts, so it says what came of it
with `ToTools::Notice`, which the editor shows on the status line.

## Addendum (2026-12-19): the zoom is edit state, and the stage fits it
What of the stage the section shows (EP-18) is session state like the tool:
the editor owns it and the stage mirrors it with `ToStage::Zoom` (protocol
v17), sent on each change and after every `Load`. It's `Fit`, or `At` a
centre (a stage point) and a scale (logical pixels per stage unit), so a
resize keeps the middle in the middle.

- **The editor does the arithmetic** of zooming at the pointer and panning,
  starting from its own last `At`, so a burst of wheel events never waits
  for the stage.
- **The stage resolves `Fit`**, since only it has the art's geometry, and
  answers every `Zoom` with `Framing`, even one that moves nothing. Each
  `Zoom` carries a new id and each `Framing` echoes the last one's, so the
  editor takes only framings of its latest zoom: one still on its way from
  an earlier zoom, or from the composition just left, is ignored. After a
  `Fit` the editor ignores zooming until that answer. Entering a
  composition sends the transport before the fit, so the answer is the new
  composition's.
- **A pan belongs to the button that started it** (Space+primary, or
  middle). The other button neither ends it nor reaches the stage, and a
  stage drag in progress can't be taken over by a pan.
- **A composition's fit is held** once measured. Fitting on every frame
  would move the view under a drag, or while the art plays. The home
  composition fits the stage itself, which doesn't move, so it follows
  resizes.

## Addendum (2026-12-24): the stage asks to enter, the editor enters
Double-clicking an instance on the stage enters its composition, as in the
outliner (EP-9). The editor owns which composition is edited, and only the
stage knows what's under the pointer, so it takes a round trip (protocol
v22): the editor sends `ToStage::DoubleClick`, since GTK knows the desktop's
double-click time and distance; the stage answers `ToTools::Enter` with the
instance there, if any; and the editor enters it, sending `Transport` as
ever. What's entered is the instance the second press was on, noted then:
playback may have moved it by the release. A press that took a handle, became
a drag, or was cancelled enters nothing, except that a selected instance's
own handles, which can cover it, still enter it. An `Enter` for a composition it has since left is ignored, as a
`Picked` is.

## Addendum (2026-12-25): commands wait for the stage to be done
The editor works out most edits from its copy of the document and its
selection, and the stage may be about to change both: by committing an entry,
or by finishing a drag, a drawing, or a pick the editor doesn't know the
result of. Duplicate pressed twice would copy the original twice, and Cut
pressed while a drawing is still being merged would take what was selected
before it.

So after an entry, a release, or a Points or Pen action the editor sends
`ToStage::Sync` with a new number (protocol v24). The stage handles messages
in order, so its `ToTools::Synced` comes after everything it had to report.
Until the last one is answered, whatever acts on the document or the selection
(the Edit menu, undo, Delete, nudges, the outliner) waits in the order it was
pressed. Presses on the stage don't wait: the stage has them in order already.
A stage that's restarted, or a document that's replaced, drops what waited.

## Addendum (2026-12-25): a right-click picks on the stage, the editor shows the menu
The right-click menu (EP-25) is for what's under the pointer, which only the
stage knows, and lists what can be done to the selection, which the editor
owns. So it takes a round trip, as entering does (protocol v25): the editor
sends `ToStage::Menu`; the stage picks as a plain press would, with any tool
and starting nothing, except that one on a selected node, or inside one, keeps
the whole selection; then it answers `ToTools::Menu`, after any `Picked`, with the
instance there, if any. The editor opens the menu for its selection.
- **It waits like a command:** `Menu` is sent once the stage is done with
  earlier edits, and what's picked from the menu waits for the stage too.
- **Only the last thing asked for gets a menu.** By the time the stage
  answers, the user may have clicked elsewhere, and the menu's Delete would
  take that. A later press drops a right-click still waiting, since presses
  don't wait and would be picked first; after anything else, the right-click
  still picks but opens nothing.
- **Nothing during a drag or a path:** the stage ignores it then, as well as
  the editor, which may not know of one yet.
- **What's off is found by trying:** the menu runs each edit on the document
  when it opens and drops the result, so it can't disagree with the command.

## Addendum (2026-12-26): picked keys are the editor's alone
The keys picked on the timeline (EP-28) are edit state, as the selected nodes
are: never saved, never undone. The stage doesn't show keys, so unlike the
selection it isn't told of them, and the protocol doesn't change.
- **A pick names keys by node, property, and time,** within one animation.
  A moved key is a new name, so the editor picks the moved ones once the
  stage commits that request, as it selects what was pasted. Deleting a
  key, or its node, drops it from the pick. An undo or redo that changes the
  animation clears the pick, since another key may be at that time then.
- **A drag previews on the timeline only.** The diamonds move; the stage
  gets one entry when they're let go. Previewing it on the stage would send
  it an edit that isn't one for every move of the pointer.
- **Keys and nodes are picked separately,** and Delete goes by the focus:
  pressing a key gives it to the key area, and pressing the stage or a row
  takes it back. The Edit menu names its commands for keys as such.
- **Picks wait for the stage** with the moves, eases, and deletes, so each
  command is for what was picked when it was asked for. The timeline shows a
  pick at once, and scrubbing doesn't wait. If a commit takes a key that's
  being dragged, the drag ends and the others go back.

## Addendum (2026-12-26): an edit in Properties carries its playhead
Properties shows keyed values at the playhead (EP-11), and the playhead can
move between an edit being made and being carried out: its edits wait for the
stage like the others, but scrubbing and playback don't.
- **Each edit names the playhead its field showed,** and the key goes there.
  Pressing the timeline takes the focus from a field first, so a number
  typed before a scrub is for the time it was typed at.
- **Editing stops playback.** A keyed field that takes the focus or is
  pressed or edited, or a ◆ that's pressed, stops it at the moment shown. Otherwise the field would
  change under the user.
- **◆ asks for what its button showed,** a key added or removed, rather than
  the other of whatever is there by then. A number typed and then ◆ pressed
  makes one key with that number: the edit makes it, and adding it again does
  nothing.

## Addendum (2027-01-01): the level grid and stamp brush
Grid Paint (EP-44) separates what belongs to the project's layout from what
belongs to the active painting session (`PROTOCOL_VERSION` 37):

- **`ToStage::Stamp(StampBrush)` is session edit state.** The editor owns the
  brush (composition, tags, and erase mode) and sends it on every change and
  after every `Load`, like `Tool` and `Paint`. Every session starts with no
  tags, erase mode off, and a default composition picked from the project.
  The editor keeps what the user chose apart from what it sends: inside a
  composition the brush can't go in, the stage gets a stand-in.
- **`EditorPrefs.level_grid` (`LevelGrid`) is view/editor state.** Cell W×H,
  origin X/Y, name prefix, and optional target group live on `EditorPrefs` in
  `WorkingCopy`, save in `project.ron`, and mirror to the stage via
  `ToStage::Prefs` without entering undo history or marking the document
  dirty.
