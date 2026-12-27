# ADR 0011: Art with relief: drawings, depth, materials, and animation

**Status:** Proposed (2026-11-23); the editing decisions of 2026-12-10
and 2026-12-18 below settle several open questions. A direction, recorded so that drawing tools
and M8's channels and lighting start from it. It builds on
[ADR 0010](0010-render-policies.md)'s channel layers and materials, and when
built it changes [ADR 0003](0003-document-model.md)'s node kinds. Each part gets
its own plan, and the open questions below are settled then.

## Context
**The experiment showed that authored relief is what makes lit vector art work**
([ADR 0010's findings](0010-render-policies.md#findings-round-2-a-character-with-a-matching-normal-map-2026-11-07)).
Inflating every shape from its outline looks soft and toy-like. A character
with folds, straps, and hewn bricks drawn into its height looks like an
illustration. But that relief was written by hand as code, and nothing in the
editor can make it yet.

**Art should be a "thing" whose format can change.** Vector art can be drawn
live or baked into bitmaps (ADR 0010's policies), and a piece of art might
start as vectors and end as a bitmap. ADR 0003, though, has separate node kinds
for shapes, flipbooks, and bitmaps.

**Formats differ in how they animate.** Blending is reliable when what's
blended keeps its structure: transforms, colours, bone rotations, and points
that move without being added or removed. It's fragile when structure changes.
Flash's shape tweens between two drawings worked much of the time but not
always: it had to guess which edge became which, and shape hints were the
manual fix. Swapping frames (a flipbook, a sprite sheet) can't blend at all.

**What others do:**
- **Flash's drawing model** came from SmartSketch (FutureWave, early 1990s),
  a drawing program made for pen computers. Shapes on a layer merge or cut
  where they overlap, you bend an edge by dragging it rather than with Bézier
  handles, and you select regions. Underneath is a planar map: edges that know
  the fill on each side. Illustrator's Live Paint and Shape Builder, Affinity
  Designer's and Inkscape's shape builders, and Figma's vector networks borrow
  parts of it.
- **Rive** animates vertices of paths with fixed structure, and drives
  animations with state machines. **Spine** deforms bitmap meshes with bones.
  **Live2D** deforms flat art to fake turns in depth.
- **Blender's Grease Pencil** draws 2D strokes that live in 3D space.
- **ZBrush's canvas** is 2.5D: each pixel has colour, depth, and material, and
  you sculpt on it.
- **Normal-map tools for 2D** (Sprite Lamp, SpriteIlluminator, Laigter, and
  Krita's normal brush) all work on bitmaps. None treats relief as part of
  vector art that moves and changes with it.
- **Guilty Gear Xrd** made 3D models read as hand-drawn animation: mostly held
  poses, each pose hand-adjusted, and normals edited so shading falls where an
  illustrator would put it. The care is in the keys, not the format.

**3D was considered.** The GPU only draws triangles, so "3D used in a 2D way"
is mostly a content question. Full 3D would give animation that always blends,
real normals and depth, and mature tools. But it means modelling instead of
drawing, makes the hand-drawn look harder, and adds a lot of engine. What we
want from it, depth that responds to light, can come from the drawing itself.

## Decision (proposed)

### A drawing is the unit of art
- A **drawing** holds art in one format: vector paths or a bitmap. Formats can be swapped, and converted where that makes sense (vector
  to bitmap always; bitmap to vector by tracing, later).
- Every format produces the same thing for the renderer: a mesh plus
  **channels** (colour, relief, materials, emission, and whatever the project
  declares). Render policies (ADR 0010) decide whether it's drawn live,
  cached, or baked.
- Flipbooks become a list of drawings, and an instance stays an instance.

### Relief: sculpted depth
- **Draw flat, then sculpt depth.** A drawing's relief is a height field over
  it: like a coin, a carved panel, or clay pressed onto a board. It isn't a 3D
  object and doesn't turn.
- **Height is the source; normals come from it.** Heights stack (a strap on a
  torso), and normals don't. Painting normals directly is still offered, for
  fine detail and for imported maps (the `_n` convention).
- **Profiles** the experiment found necessary: a dome (rounded edge, flat top),
  a soft swell (no rim at its edge), a bevel, and a crease or fold.
- **Relief belongs to the drawing** (made precise by "Objects carry their
  channels" below), so it moves and deforms with the art, and
  each keyframe drawing can have its own, as Xrd adjusted each pose.
- **What depth unlocks later:** self-shadowing and ambient occlusion from the
  height, parts passing in front of or behind each other by depth, depth fog,
  and depth of field.
- **Where it shows its limits:** silhouettes stay flat, and a very low light
  shows it's a relief. A head turn is a new drawing or a deformation, which a
  keyframe animator draws anyway.

### Painting with materials
- **Materials are painted onto a drawing** like any channel layer. A material
  says how light responds: matte, glossy, metal, cloth sheen, soft skin,
  glowing (emission), and later reflective.
- **A project has a palette** of materials, and drawings paint regions from it.
- ADR 0010's per-node material (a shader plus parameters) stays, for custom
  effects such as water or heat shimmer.

### Animation with care
- **Every key can be considered.** Stepped playback (ADR 0003's `step`, "on
  twos") and hold keys are first-class. A pose can be adjusted at its key,
  including its relief.
- **Deformers** change a drawing without changing its structure: bones, blend
  shapes (weighted variations of one drawing), and moving points. They're keyed
  like any property.
- **What blends and what cuts.** State machines (ADR 0008) blend animations, so
  the kind of art decides what a transition can do:

| Animated | Blends | Notes |
|---|---|---|
| Transforms, colour | yes | already in ADR 0003 |
| Bones, blend-shape weights, moving points | yes | structure stays fixed |
| Relief and materials of one drawing, through deformers | yes | they deform with it |
| Flipbook frame, sprite-sheet frame, drawing swap | no, cuts | or crossfades, which ghosts and costs overdraw |
| A tween between unrelated drawings | not at runtime | an authoring tool that builds blend shapes, with Flash-style hints |

  A pixel-art platformer cutting between sprite animations is fine. A game
  wanting smooth transitions needs rigged art, so choosing a format is partly
  choosing how a character animates.

### 3D models: not now
- "Flat meshes in 3D space" was considered and set aside. Relief, z-order, and
  parallax give depth without a modelling tool.
- 3D models stay a non-goal ([vision.md](../vision.md)). They remain possible
  later, because rendered into our passes they'd produce the same channels:
  colour, normals, and depth.

### Editing direction (follow-ups)
Each gets its own plan:
- **Planar drawing, Flash-style, designed for pen and touch** (the planar
  part replaced 2026-12-18, below): draw a stroke
  and it merges, draw over to cut, pull an edge to bend it. The pen draws, and
  fingers pan, zoom, and rotate the canvas. Modifiers need on-screen or
  pen-button equivalents.
- **Relief sculpting:** pick a region and pull it up (pressure or a drag sets
  height, with a profile), brushes to raise, lower, smooth, and pinch, and
  lines as folds. A **live lit preview** with a light that follows the pen's
  hover, and the experiment's side-by-side and normal views.
- **A material brush** over the same regions.

### Editing decisions (2026-12-10)
Taken while planning the editor work that comes before M7. Its guide: the
editor must be able to make everything the brick breaker has, which is
written in Rust today (the [drawing spec](../specs/drawing-and-relief-editing.md)'s
acceptance table).
- **Planar editing is a tool; paths in groups are the storage.** (Planar
  editing was replaced on 2026-12-18, below; the storage stands.) Entering a
  group builds a planar map of its shapes: strokes merge and cut, and edges
  bend. Leaving it saves paths back into the group, in an SVG-like hierarchy.
  Groups keep shapes apart, so there's one model, without Flash's two (merge
  drawing, then drawing objects added beside it). This answers the open
  question of planar map or paths. See [ADR 0013](0013-authoring-and-runtime-graphs.md).
  Two neighbouring paths that share an edge can show a hairline seam when
  drawn (Flash's "conflation"); drawing a group as one mesh is the expected
  fix, checked by the planar experiment.
- **Relief stays vector for vector art, brushes included.** A brush stroke
  is stored as data: its path, its pressure along the path, and what it does.
  The bake replays the stack in order. Raise and lower are lines whose
  width and height follow the pressure (a `ReliefLayer::Line` that varies).
  Smooth and pinch act on the field beneath them, so they're operations
  replayed at bake time. Every stroke stays editable, and the source stays
  sharp at any scale and deforms with the art. The cost is bake time growing
  with the strokes, so bakes are incremental (DE-26).
- **Shading to normals, on vectors.** Sprite Lamp computes normals from a
  sprite shaded by hand from a few light directions: left minus right gives
  the normal's x, top minus bottom its y. Here the shading passes are drawn
  as vector regions and gradients, and the bake computes the normals, with no
  bitmap in the authoring.
- **Surface layers:** a procedural pattern over a region (ripple, pits,
  hammered, reeded, wavy, noise) with a scale, a strength, a direction, and
  a seed, adding to the relief. Textured glass (the wavy and pitted glass of
  bathroom glass blocks) bends what's behind it through the glass material's
  refraction (ML-24), and gloss puts highlights on it. They're features in
  ADR 0013's sense. The brick breaker's hammered bronze and reeded glass,
  written in code today, are the first to become authored.
- **Raster channel layers come with bitmap and pixel art,** though any
  layer can be either (see "Layers" below). A bitmap drawing's relief and
  materials are usually rasters at the bitmap's resolution: height painted
  pixel by pixel (a pixel mode where sculpting is a one-pixel pencil), or
  maps imported from other tools. Bitmaps sit beside vector art, as they did
  in Flash.
- **Compatible by files with Sprite Lamp and SpriteIlluminator,** which work
  on bitmaps: their normal, height, gloss, and occlusion maps import as
  raster channel layers, and our relief bakes export to PNG maps. Normal
  maps come in two conventions, green meaning up or down (named after OpenGL
  and DirectX, but unrelated to the graphics API we draw with), so each
  imported map has a flip setting.
- **Materials: one per region or pixel,** blending only at antialiased
  edges. Mixing several per pixel waits for a need. ADR 0010's custom-shader
  materials stay the way to transparency effects past glass.

### Separate shapes, combined on request (2026-12-18)
This replaces planar editing, before any of it was built. The question was
whether a model better than Flash's exists for this engine.
- **Shapes stay separate.** Overlapping never changes either one.
- **Editing is direct:** drag an edge to bend it (the part of Flash's model
  worth keeping, and it doesn't need a planar map) or a point to move it,
  with curve handles for precision.
- **Combining is deliberate:** union, subtract, intersect, and a shape
  builder. Results are ordinary paths; live, re-editable combining can come
  later.
- **Storage doesn't change:** paths in groups.

**Why:**
- A shape here carries relief, materials, and animation. Merging on overlap
  would have to decide whose survive each time.
- Merging is destructive: move a shape off another and it has taken a bite
  out.
- It matches SVG and today's files, so imported and drawn art edit alike.
- Curve intersection, the numerically fragile part, runs only when shapes
  are combined, not on every stroke.

**What it costs:**
- Loose sketching (scribble, fill the gaps, erase) takes more steps.
- Touching shapes don't share an edge: moving the border means moving two,
  and a hairline seam can show. Overlapping them avoids it.
- Covered art is still drawn, and a drawing split over more nodes takes more
  draw calls. Publishing folds static nodes together (ADR 0013), and could
  trim covered art too. This is reasoned from the renderer, not measured.

**Also considered:** Figma's vector networks (points that join any number
of edges) share edges without merging, but need a new storage format, and
make relief and SVG import harder. Toon Boom's centre lines with fills suit
character line art more than solid, lit objects.

### Cutting out, and drawing modes (2026-12-25)
What was most useful in Flash's merging was cutting: put a shape on another,
delete it, and its hole is left. This brings that back without the planar map
and without cutting by accident.
- **Cut Out is a command** (DE-3), so it works on shapes that were moved into
  place too, where Flash cut whatever a shape was dropped on.
- **Merging comes back as drawing modes** (DE-7), Merge by default, changing
  "overlapping never changes either one" above for a shape as it's drawn.
  Moving a shape still never changes another. Material is part of the look
  (new shapes have none), so Merge cuts a stone brick of the same colour, and
  Add grows it.
- **Groups do what Flash's layers did:** shapes in different groups never
  touch each other, so art is kept apart by grouping it.
- **Whose look survives** is settled the same way everywhere: the shape
  underneath keeps its paint, material, relief, and animation, and only its
  outline changes.
- **A hole is another contour** of the same path. The solver writes it so
  that either fill rule leaves it empty: no compound paths to make, and no
  directions to mind.
- **`linesweeper` does the curve work** (MIT/Apache, on `kurbo`), compared
  with `flo_curves` and `i_overlay` over about 10,000 joins and cuts of random
  shapes, each made on the last one's result. `flo_curves` got 226 wrong, mostly outlines
  that cross themselves. `i_overlay` got none wrong but flattens curves into
  hundreds of points. `linesweeper` keeps curves, and now and then puts a
  crossing in the wrong place, so `region.rs` checks every result against
  what went in and solves a wrong one again with the art turned. In 9,000
  random cases 13 needed that, once each. A few in 100,000 are wrong at every
  angle, where a crossing is beside a tight S. So if turning fails, the curves
  are cut where they change which way they bend, and it's tried again
  (2026-12-26). One that never comes out right is refused. It takes edges a
  rounding error apart for a gap, so touching edges are put together first.

**What it costs an artist:** covered art still draws, and more shapes mean
more draw calls. Flattening on request and a view of what art costs to draw
were planned, and dropped on 2026-12-25: that work is the publisher's
([ADR 0013](0013-authoring-and-runtime-graphs.md)), and the cost worth
measuring is the published game's, in the player or a test tool.

### Layers: content, target, and blend (2026-12-10)
A refinement of ADR 0010's channel layers, from the same planning.
- **A layer is three things:** its **content** (vector paths, a
  bitmap, or a feature), its **target** (the channel it draws into:
  colour, height, normals, material, emission), and its **blend** (how it
  combines with what's beneath). Today's `ReliefLayer`s are one case:
  vector content targeting height, with `Solid` and `Over` as blends.
- **Content and target are independent,** so formats mix: vector relief
  over a bitmap sprite (a bevel on pixel art's outline, creases for folds),
  a bitmap normal map over vector art (a scanned stone or woven cloth), and
  the classic `_n` bitmap over bitmap.
- **The rules that make mixing work:**
  1. **Heights, then normals.** Height layers stack among themselves; the
     bake turns their sum into normals; normal layers then blend over that
     as detail (a detail-normal blend). A normal layer can't sit under a
     height layer: normals don't sum with heights, and turning them back
     into height is lossy.
  2. **Material layers cut;** a material is an index, so a layer replaces
     what's beneath it inside its shape. **Emission adds.** Colour blends by
     alpha.
  3. **A bitmap layer stretches and deforms with the art,** like a texture,
     and goes soft when the art is scaled far up.
  4. **On pixel art, vector layers bake at the sprite's pixel size** with
     nearest sampling, so a vector bevel lands on whole pixels.

### Objects carry their channels (2026-12-10)
- **The object is the composition** (Flash's symbol; a MovieClip when it
  has a timeline). It already nests through `Instance` nodes, to any depth,
  with its own clips. No new "sprite" kind is needed.
- **A channel layer applies to the whole composition it's in:** every
  element, nested instances included (decided 2026-12-10). One stone normal
  layer covers a wall made of many shapes and parts. To keep something out
  of its effect, compose one level up: put that thing beside the composition
  in the parent, with its own layer if it needs one. The author controls the
  cost here, which is fine because they're also choosing the behaviour.
  Relief on a single drawing stays where it is today (`Shape.relief`), so
  "relief belongs to the drawing" still holds; a channel layer is the
  composition-wide version.
- **Nested compositions stack:** an instance's own channel layers apply to
  it first, in its space, and the parent's apply over the whole, child
  included (heights add, normals blend as detail, materials cut).
- **An outer layer stays in its composition's space.** When a child
  instance moves inside a composition with a channel layer, the layer
  doesn't move with the child: the child slides under it, like a gel over a
  stage. That keeps children from re-baking: the outer layer is drawn into
  the channels as its own item, clipped to the composition's coverage, not
  baked into each child. To make a texture move with a child, put the layer
  in the child's composition.
- **Channel layers never leak out of their object.** One inside a
  composition never touches what's behind the instance, so an object looks
  the same wherever it's dropped, and it can be baked on its own.
- **An object's channels bake in its own space.** Moving, turning, scaling,
  and fading an instance never re-bakes them (lit normals already turn and
  mirror with their item, ADR 0010's implementation notes); only a change to
  the content does, such as a deformer or an edit. This is the trap Flash's
  filters fell into: a filter forced a clip into a cached bitmap, which was
  re-rendered whenever the clip was turned or scaled (moving it was free),
  so animating a filtered clip was slow.
- **Lights inside an object move with it** (built: the brick breaker's balls
  carry their lights).
- What an object compiles to (folded, baked, or a full instance) is
  [ADR 0013](0013-authoring-and-runtime-graphs.md)'s job, not the author's.

### Implementation notes: the first slice (M6)
- **Relief is shape data:** `Shape.relief`, a list of `ReliefLayer`s in the
  shape's space, applied in painter's order: `Solid` (covers what's beneath),
  `Over` (adds, domed), `Soft` (a swell with no rim), and `Line` (a ridge or a
  groove). These are round 2's layers, which answers the open question on
  relief storage for now: vector height layers, baked to a raster.
- **Baked at load, on the CPU** (`backstage_render::relief`), when a shape is
  first drawn lit: two texels a local unit, at most 512 on a side, with a
  margin for the blur. Edges blend over 1.5 texels and two light box blurs
  soften steps. The map is cached with the shape's mesh. Shipping baked maps
  in movies waits until baking is slow enough to matter.
- **Materials are a palette** (`project.materials`), named per path, as
  "Painting with materials" proposes, but whole paths rather than painted
  regions. A path's material covers its fill and stroke.
- **Seen so far:** `Soft` over a rectangle creases along its diagonals (the
  distance to the edge has a ridge there); rounded corners soften it. A
  steep `Over` dome shows faint streaks at its rim under a low light.

### Materials belong to the art (2026-12-13)
A material is part of a drawing, like a fill: each path (and each text)
names one. It is not an effect on a container. An instance has no material
of its own: you enter its composition and give its art one, and every
instance shows it, as a symbol's fill does in Flash. A container-level
effect (a custom shader on a node, ADR 0010) would sit on top of this, not
replace it. In the editor, a shape's material is set with `SetNodeKind`,
which replaces a node's art but never changes its kind (so its tracks and
children stay valid). `SetMaterial` edits the palette, and removing a
material is refused while any art paints with it.

## Consequences
- ADR 0003's `Shape`, `Flipbook`, and `Bitmap` node kinds become one
  drawing-based kind. That changes the file format and bumps
  `FORMAT_VERSION`, with old projects loading unchanged.
- Each channel layer costs memory and bake time. Bakes have to be incremental
  while editing, and shipped baked in published games (loading a map was about
  40 times faster than baking it).
- It fits ADR 0010: channels, channel layers, atlases that carry every
  channel, and the lighting and final passes.
- The editor work is large: drawing tools, sculpting, a material brush, and
  deformers. "Next: the brick breaker, made in the editor" in the roadmap is
  where it starts (moved ahead of M7 on 2026-12-10).

## Open questions
- ~~A channel layer's reach?~~ Settled 2026-12-10: the whole composition
  it's in, nested instances included.
- **Clipping to a composition's coverage:** an outer channel layer needs
  the composition's coverage as a mask each frame its children move. A
  stencil pass, or the coverage the channel buffers already hold; measure
  when it's built.
- ~~Planar map, or paths with boolean operations?~~ Settled 2026-12-18:
  separate paths, combined on request (and as they're drawn, by mode, since
  2026-12-25), with paths in groups as storage (above).
- ~~Relief storage?~~ Settled 2026-12-10 for the direction: vector layers and
  brush stacks for vector art, rasters for bitmap art. The bake resolution
  relative to the art is still open.
- **Material encoding:** settled as one material per region or pixel for
  now. How the index packs into channels is decided with M8's channels.
- **Shading to normals:** how many shading passes an author draws (two or
  four), and how it combines with height layers (added as detail, or
  replacing them in a region).
- **Blend shapes on vector paths:** they move path points, not triangles, so the
  path has to be re-tessellated or deformed after tessellation. Which one, and
  when?
- **Depth across nodes:** do parts composite by z-order, as now, or by a depth
  test against their relief? A depth test would also cut overdraw.
- **Pen input:** GTK 4 reports stylus pressure and tilt to the editor, which
  forwards pointer input to the stage. Untested on real hardware.
