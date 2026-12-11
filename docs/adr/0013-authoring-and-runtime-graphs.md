# ADR 0013: The authoring graph and the runtime graph

**Status:** Proposed (2026-12-10). A principle for the editor work that starts
before M7 (drawing, SVG import, generators) and for publishing. It refines
[ADR 0003](0003-document-model.md)'s nodes and [ADR 0008](0008-game-runtime.md)'s
world, and works with [ADR 0010](0010-render-policies.md)'s render policies.
Each part gets its own plan, and the open questions are settled then.

## Context
**An author's tree isn't a good thing to render.** Artists organize with
layers, groups, and nested compositions for their own sake: to keep shapes
apart, to name things, to hide and lock. If every one of those is a full node
at runtime, with a transform to resolve, bounds to keep, and a slot to look
up, a scene costs what its authoring structure costs, not what it draws.

**Other engines ended up exposing the renderer.**
- **Flash** drew every display object in its display list. Games with many
  objects moved to blitting by hand into one bitmap, then to Stage3D and
  frameworks such as Starling, which bypassed the display list.
- **Godot** makes every node a full object. Scenes with many things move to
  the `RenderingServer` and `MultiMeshInstance`, below the scene tree.

In both, good performance came to mean leaving the authoring model, so game
code had to know about draw calls and batches.

**Flash's renderer was fast for its time,** all on the CPU: Flash 8 ran
vector games on 2005 machines, at low resolutions and frame rates. On a GPU,
at 4K, HDR, and 120 Hz, we should clear that bar easily, as long as we never
pay a per-node cost for nodes that don't need one.

**What already points this way:**
- `evaluate` turns the evaluated composition into a `Scene`: a flat list of
  `DrawItem`s, lights, and lighting. The renderer never sees nodes
  (`AGENTS.md`'s architecture rules).
- Only `Instance` nodes get runtime handles in the world (ADR 0008). Shapes
  and groups inside a composition have no identity of their own at runtime.
- Publishing already strips editor-only data (`movie::strip_for_publishing`,
  ADR 0007).

**Flash had a way to mark what mattered:** an instance name on the stage, or
"Export for ActionScript" on a library symbol, told it which objects code
would reach. Everything else was just drawing.

## Decision (proposed)

### Two graphs
- **The authoring graph** is the project file: the hierarchy the author
  built, with every group, layer, and nested composition, kept exactly. The
  editor always works on it, because picking, the Layers panel, and the
  breadcrumb need every node.
- **The runtime graph** is what the player runs: compiled from the authoring
  graph at publish (and by the editor's Play, which publishes). The hierarchy
  is kept where something needs it and folded away where nothing does.
- **Both draw the same picture.** Compiling is an optimization, never a
  change in what's seen: a test renders a project compiled and uncompiled
  and compares them.

### Runtime identity is opt-in
A node is a full runtime node only when something needs to reach it or move
it on its own:
- game code addresses it by name: an **exposed name**, marked explicitly on
  an `Instance` node in a composition (or on the root), like Flash's
  instance names (see "Who decides" below for why this one is the author's
  choice). Only instances get exposed names; something code must reach on
  its own is made a composition and placed as an instance,
- it's animated or driven by a controller (a clip, a state machine),
- it has interaction (bounds, listeners),
- it's an `Instance` spawned or handled by game code (ADR 0008).

Everything else is **static content** of its nearest runtime ancestor.

### Folding at publish
- Static subtrees fold into their runtime ancestor: transforms multiplied
  in, groups and layers removed, opacity and visibility applied.
- Nested compositions with no identity of their own are inlined. Many copies
  of the same static composition become instanced draws rather than copies.
- Consecutive static items with the same material and texture are batched
  into one mesh, within the limits of draw order. ADR 0010's cached and baked
  policies apply to the folded result.
- Names that code can't reach are dropped from release builds. Development
  builds keep a table from runtime items back to authoring paths, for
  debugging and for picking in the editor's stage.

### What an object compiles to
A composition placed by an `Instance` is the object (Flash's symbol). What it
uses decides its runtime form:

| The object uses | It compiles to |
|---|---|
| Nothing beyond static art: no exposed name, no clip, no channel layers | Folded into its parent, like Flash's Graphic symbol |
| Channel layers (relief, normals, materials), but no identity | Its channels baked once in its own space; drawn as a plain textured item, instanced when repeated |
| An exposed name, a clip or controller, interaction, or spawning by code | A full runtime instance with a handle, like a MovieClip |

Inside a full instance, the same rules apply again to its children.

### Who decides: the publisher, not the author (evaluated 2026-12-10)
Flash made authors choose a symbol's kind (Graphic, MovieClip, Button), and
Godot makes them choose a node type, which fixes its cost. Letting the
publisher choose instead was checked against what could go wrong.

**Why the others let authors choose:** behaviour lived on the nodes. Godot's
nodes carry scripts, and ActionScript could reach any named child at runtime
(`getChildByName`), so the engine couldn't know what code would touch. Here,
behaviour lives in game code that reaches the scene only through `Cx`, by
name and handle (ADRs 0008 and 0009), and nodes are data. What code can reach
is knowable, as long as names are declared.

**Risks, and what answers them:**
1. **Names that code builds at runtime** (`format!("brick {row}-{column}")`,
   as the brick breaker does) can't be found by reading the code. So
   *identity* stays the author's choice: an exposed name, set on an
   instance. The subset lint warns about name literals
   in `Cx` calls that no node exposes, and about exposed names nothing
   reads. Looking up a name that isn't exposed is an error in development
   builds, never a silent miss.
2. **Performance cliffs:** one change (a key on one property, a new exposed
   name) can turn a folded subtree into full instances without the author
   noticing. The editor shows what each node compiles to (a mark in the
   Layers panel, and a view of the compiled graph), and publishing writes a
   report of the counts, which diffs between builds.
3. **Authors who know better:** pins override the publisher (keep as an
   object, bake as a bitmap). ADR 0010's render policies are already this
   kind of pin. They're an escape hatch, not the default.
4. **The editor and the player disagreeing:** the editor's stage draws the
   uncompiled graph, and Play draws the compiled one, so differences show
   while developing. A golden test compares them, and any difference is a
   bug.
5. **Debugging folded things:** development builds keep the table from
   runtime items back to authoring paths.
6. **Code spawning an object** (M7): a composition that code spawns stays a
   template whose root is an instance; its insides fold as usual.

**Verdict:** the split works, and it's better than an author-chosen type.
The author decides *what code can reach* (exposed names), which Flash's
instance names did too. The publisher decides *what it costs*, which Flash
and Godot left to the author. If the marks and reports aren't enough in
practice, the fallback is to make pins more prominent, which is Flash's
model again, so this can't end up worse than Flash.

### No renderer APIs for games
Performance is the engine's job. Game code works with handles, names, and
properties (ADR 0009), never with draw calls, batches, or GPU buffers. When a
game is slow because of how the engine draws its scene, that's an engine bug
or a missing optimization, not a reason to expose the renderer. Batching,
instancing, caching, and culling happen inside `evaluate`, the compiled graph,
and the renderer.

### Generators: features, or code
Art that's generated (the brick breaker's seeded hammer dents, its shards cut
by a seed, a weave tiled in a grid) comes in two kinds:
- **Features:** a closed, versioned set of generators stored as data: a token
  and its parameters (repeat in a grid, scatter, shatter, a procedural
  surface pattern). Each is a pure, deterministic function of its parameters
  and seed, expanded by `evaluate` or the bake, so the editor shows it live
  and the runtime needs no code. Adding one is a format change, like a node
  kind.
- **Code:** anything open-ended is game code (ADR 0009).

Both run the same functions: game code calls a feature's generator through
`Cx`, which keeps code parity (ADR 0008). In the editor, an **expand**
command bakes a feature into ordinary nodes, for hand-editing one piece of
its output; that gives up re-rolling it.

### Planar editing is a tool, not a node kind
[ADR 0011](0011-art-with-relief.md)'s planar drawing (strokes that merge and
cut) is how a group is edited, not how it's stored: entering a group builds a
planar map of its shapes, and leaving it saves paths back into the group, in
an SVG-like hierarchy. Groups are what keep shapes apart. There's no separate
"drawing object" kind (Flash's later addition beside merge drawing). The
runtime graph never sees the planar map.

## Consequences
- A node's cost at runtime depends on whether it needs identity, not on how
  the author organized the art. Layers and nested compositions are free to
  use for organization.
- Publishing gets a compile step, with its own tests: the same picture
  compiled and uncompiled, the folded counts on the samples, and determinism.
- The editor's stage keeps drawing the uncompiled graph, so picking and
  editing stay simple. Play uses the compiled one, so differences show up
  while developing.
- Game code can't reach a node that wasn't marked, so a typo or an unmarked
  name becomes a publish-time error rather than a runtime surprise, if names
  in code can be checked (see the open questions).
- Features need careful versioning: their output is part of what a project
  looks like, so changing a generator changes old projects. A feature's
  algorithm is frozen per version, as file formats are.

## Open questions
- ~~How is identity marked?~~ Settled 2026-12-10: an exposed name on the
  node, with the subset lint checking literals against it ("Who decides").
- ~~Where exposed names live?~~ Settled 2026-12-10: on `Instance` nodes in
  a composition, or on the root. Nested exposed instances are reached by path
  from their parent (`"paddle/strip"`), as `Cx` finds names today.
- **Elements inside an instance that code changes:** the brick breaker sets
  `"score"` and `"headline"` text in the root and shows `"crack 2"` or hides
  `"light"` inside a brick (`set_text`, `set_node`), and none of those are
  instances. The lean: an exposed instance's elements stay reachable for
  property overrides by name, and the publisher keeps a property slot for
  each one code names (a visibility bit, a text), not a full node. Names
  built at runtime (`"crack {n}"`) then need the composition to list its
  settable elements, or the slot kept for every named element of an exposed
  instance. Decide with the first compile step.
- **Draw order and batching:** how far can batching reorder items without
  changing the picture? Only within runs of the same material, or across
  items that don't overlap?
- **Lit art:** relief and materials are per shape today. Folding has to keep
  each shape's relief map, or bake folded shapes' relief into one map.
- **Hot reload** (the language track): a changed project recompiles the
  runtime graph, and live handles must survive it.
- **Where compiling lives:** in core (pure, testable, usable by the editor's
  Play and the web publish alike) is the lean.
