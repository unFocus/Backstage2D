# Spec: materials and lighting

**Status:** Proposed (2026-12-04). This describes what's built through M6's
"A look that shows off the engine", parts 1 to 4, and the editing of
materials and scene lighting (2026-12-13), and marks what was
built quickly so it can be reviewed. Editing these things is
[Drawing and relief editing](drawing-and-relief-editing.md).

## Intent
Vector art that light falls on the way an illustrator would intend: form
inside a shape (folds, straps, hewn bricks), not one puffy dome per shape.
Things that **glow** past white, **glass** that shows and bends what's
behind it, and surfaces that are matte, glossy, or self-lit. It should look
like nothing else, and never like a dated emboss filter.

Lighting is **opt-in per project**, and a scene can be lit its own way. An
unlit project draws exactly as before, and plain art needs no extra
authoring to be lit sensibly.

What we can look at now:
- `cargo run -p backstage_player -- samples/lit.bs2d`: glowing balls
  carrying lights, a glossy grooved ground, pulsing stripes, and glass
  panes. It also opens in the editor.
- `cargo run --release -p backstage_render --example lit_vectors -- --scene character`:
  the experiment's hooded wanderer with authored relief (its own passes,
  not the engine's).
- Goldens: `lit_400x300_1x.png`, `glass_400x300_1x.png`,
  `lit_sample_550x400_1x.png`, `lit_editor_500x400_1x.png`.

## Effects catalogue
The looks asked for so far, one row each. "Engine" means the renderer can
draw it from project data. "Editor" means a person can make it without
writing Rust or RON.

| Effect | Asked for | Engine | Editor | Seen in |
|---|---|---|---|---|
| Glow: colour past white blooms | M6 look | Built | Yes: a material's emission in Properties (whole nodes) | `samples/lit.bs2d` |
| Pulses: emission animated brighter and back | M6 look | Built (a colour transform past 1) | Partly: an emissive material in Properties; the colour transform's keys are Rust or RON until the timeline edits keys | `samples/lit.bs2d` stripes |
| Pulses that **travel along** a strand | M6 look (tapestry) | Not yet: needs a gradient or a mask that moves along a path | No | — |
| A light riding a moving thing (ball, paddle) | M6 look | Built (light nodes) | Yes: the Light tool places one (DE-40), Properties edits it, and the outliner moves it under what it rides | `samples/lit.bs2d` balls |
| Glossy surfaces (walls, paddle) | M6 look | Built | Yes: a material's gloss in Properties (whole nodes) | `samples/lit.bs2d` ground |
| Glass blocks, tinted, showing what's behind | M6 look | Built, but glass doesn't show other glass | Partly: a glass material in Properties; the relief that bends it is Rust or RON | `glass_400x300_1x.png` |
| A knotwork backdrop generated from a seed: interlaced strands with relief, a few self-lit groups | M6 look, part 3 | Built in game code (`brick_breaker::project::backdrop`): one weave tile instanced in a `Weave`, and two groups of white fibres (`Fibres A`, `Fibres B`), each scene placing all three turned and tinted | Partly: the tile is one composition, so editing it changes the whole weave; the tints are instance colour transforms | `cargo run -p brick_breaker`, `clear_title.png` |
| A colour story per level, told like stage lighting: the scene's own lighting, coloured lights over the field, and tints on neutral art | M6 look, part 3 | Built: per-scene lighting (ML-5) and the brick breaker's three levels (`brick_breaker::project::levels()`: Solas, Muir, Tine) | Partly: a scene's lighting and the materials are edited in Properties, and lights, tints, and layouts show in the editor, but there's no light tool | `clear_mid_play.png`, `clear_muir.png`, `clear_tine.png` |
| Brick materials: reeded glass, hammered bronze, carved stone, ogham tech inlay | M6 look, part 3 | Built in game code (`brick_breaker::project::bricks`) from glass, gloss, emission, relief, and lights | Partly: the materials in the Library and Properties; relief and lights are Rust | `bricks_2x.png` |
| A backdrop that answers game events (a tech brick's surge lights its strands) | M6 look, part 3 | Built: game code plays each fibre group's `surge` clip (a colour multiply past 1 on emissive fibres), then crossfades them to `idle` | The clips are on the timeline | `clear_surge.png` |
| A brick that flashes and shatters | M6 look, part 3 | Built in game code (`brick_breaker::project::bricks`): a `break` clip per kind, a colour multiply past 1 for the flash, then pre-cut shards hidden at rest, kept in the brick's own footprint | The clips are on the timeline; the shards are Rust | `bricks_breaking_2x.png`, `clear_mid_play.png` |
| A bomb's blast lighting what's around it, with the screen shaking | M6 look, part 4 | Built: the bomb brick's `break` clip shows a hidden `blast` light, scales it up (a light's reach follows its node's scale), and fades it by opacity, which reaches past the brick where its shards can't; the shake is the world's camera (ADR 0008's notes) | The clip is on the timeline; the shake is game code | `bricks_breaking_2x.png`, `clear_blast.png` |
| Form inside a shape: folds, straps, bricks | Experiment round 2 | Built (relief layers) | No | `lit_vectors --scene character` |
| A sky that ignores lights | Experiment round 1 | No: the background is lit like a wall | No | — |
| Seeing as a bee does (a perception mode) | ADR 0008 addendum | No: experiment only | No | `lit_vectors` |

## Requirements

### A project is lit or it isn't
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| ML-1 | A project without lighting settings draws exactly as before lighting existed. Lights, materials, and relief in it are ignored. | Built | Every earlier golden unchanged |
| ML-2 | A lit project has an ambient colour, an exposure, and optional bloom. | Built | Core round-trip tests |
| ML-3 | The editor's stage shows a lit project lit. The pasteboard, grid, selection marks, and the player's bars stay unlit around it. | Built | `lit_editor_500x400_1x.png` |
| ML-4 | Lighting never changes `step`. It's visual only, so determinism holds. | Built | Architecture (the renderer draws `Scene`) |
| ML-5 | A director scene can have its own lighting, which replaces the project's while that scene runs (an unlit project can have lit scenes). The editor shows a scene's composition in that scene's lighting. Files without it load as before. | Built | Core tests (files, movies, validation, which lighting applies); `a_scene_lit_its_own_way_draws_by_its_lighting`; the brick breaker's levels |

### Lights
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| ML-10 | A light is a node with a colour, an intensity (past 1 is HDR), a radius where it has dimmed to half, and a height above the stage. | Built | Core tests |
| ML-11 | A light moves, scales, and animates with its node. Opacity scales its intensity, the colour transform tints it, and hiding its subtree turns it off. | Built | Core tests |
| ML-12 | Game code moves a light by moving its instance (code parity). | Built: lights are ordinary nodes | Core tests (lights riding their nodes); the brick breaker: the ball's light, and the tech bricks' lights going out when game code hides a broken brick |
| ML-13 | A low light rakes across relief and a high one lights it evenly. | Built | `lit_400x300_1x.png` |
| ML-14 | Lights draw nothing in a game. On the editor's stage they show as markers, with their radius and height as rings, and pick like art (DE-40). | Built | Core tests; golden `light_markers`; `a_light_is_picked_by_its_marker_over_the_art` |
| ML-15 | Lights cast shadows from relief (self-shadowing) or from other art. | Proposed | — |

### Materials
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| ML-20 | A project has a **palette** of named materials. Art names one, and without one it's matte. | Built | Core tests |
| ML-21 | A material assigns per **painted region** of a drawing, not only per whole path. | Partial: per path and per text | — |
| ML-22 | **Gloss:** highlights of a strength and a tightness. | Built | `lit_400x300_1x.png` |
| ML-23 | **Emission:** the art shines on its own, unlit; past 1 it glows. It lights nothing else (add a light for that). | Built | `lit_400x300_1x.png` |
| ML-24 | **Glass:** shows the lit backdrop, bent by its relief and filtered by its fill (white is clear), with its own highlights and emission. | Built | `glass_400x300_1x.png` |
| ML-25 | Glass shows glass behind it. | Partial: glass shows only what was drawn before the first glass item. Render layers (M8) would make the backdrop "the layers below". | — |
| ML-26 | A material can be a **custom shader** with parameters (water, heat shimmer), visual only. | Planned (not placed yet, ADR 0010) | — |
| ML-27 | Further surface kinds: metal, cloth sheen, soft skin, reflective (ADR 0011). | Proposed | — |

### Relief (rendering)
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| ML-30 | A drawing's relief is a **height field** over it, from which normals come. It moves, turns, scales, and mirrors with the art. | Built | `lit_400x300_1x.png` (a turned copy) |
| ML-31 | Relief is built from layers in painter's order: **cover** (a new surface over what's beneath), **add** (a strap, or a dent), **swell** (no rim at its edge), and **line** (a fold or a groove). | Built | Golden; experiment round 2 |
| ML-32 | Relief has no visible stair-steps or streaks at ordinary light angles. | Partial: `Soft` over a rectangle creases along its diagonals, and a steep dome streaks under a low light | Look at it |
| ML-33 | Imported normal maps (bitmaps' `_n` companions) light the same way. | Planned (0.4.0) | Experiment round 2 showed the path works |
| ML-34 | Published games ship baked relief rather than baking at load (loading is about 40 times faster). | Planned (0.8.0) | — |

### Glow and the tone map
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| ML-40 | Light past a threshold blooms around it, over a radius in stage units. | Built | `lit_400x300_1x.png` |
| ML-41 | Bright light keeps its hue: an orange surface under a strong light stays orange, then burns towards white. | Built (a knee at 0.8) | Look at it |
| ML-42 | Animating a colour transform past 1 on emissive art makes it glow brighter, so a pulse reaches the bloom. | Built | `samples/lit.bs2d` |

### Later
| ID | Requirement | Status |
|---|---|---|
| ML-50 | The project declares named channels beyond colour. Only declared ones cost memory, and some can run at lower resolution. | Planned (0.4.0, ADR 0010) |
| ML-51 | A final pass remaps channels to visible colour (perception modes), blending over time and within masks. | Planned (Later, ADR 0010) |
| ML-52 | Render layers, each with its own resolution and sampling (a pixel-art world under vector UI). | Planned (0.4.0, ADR 0010) |
| ML-53 | Art can opt out of lights (a sky, UI). | Proposed |
| ML-54 | A lit 1080p frame fits in a 60 Hz budget on integrated graphics (the Intel UHD 620 class). | Planned (0.8.0): the experiment measured 18 ms at 1080p, fitting at 720p |

## Authoring
Most of the above is authored **in Rust** (`sample::lit()`, the brick
breaker's `project.rs`) or **by hand in RON**. The editor shows lit projects
correctly. Its Properties panel turns lighting on and edits it, for the
project or for the edited scene (DE-42), edits the material palette, and
gives a shape's paths or a text a material (whole nodes, not yet regions).
Its Light tool places lights, which Properties edits (DE-40), and
Properties edits a shape's relief layers (EP-15); sculpting relief by
drawing comes later.

| Feature | Today | Planned |
|---|---|---|
| Lighting settings | The Properties panel's document view: the project's, or the edited scene's own (ML-5) | — |
| Lights | The Light tool places them; Properties edits colour, intensity, radius, and height (DE-40) | Shapes that filter or shape a light (DE-41) |
| Materials palette | The Library's Materials section and Properties (DE-30): add, edit, remove unused | — |
| Which material art uses | Properties, per shape (all its paths) or text; Rust and RON per path | A material brush over regions (DE-31) |
| Relief | Properties edits a shape's layers, adding them from its paths (EP-15); lines carve into a shape (DE-21); Rust, RON | Sculpting (DE-20 to DE-27) |
| Animated glow | Keys on the colour transform, in Rust or RON (the timeline shows keys but doesn't edit them yet) | Key editing (deferred from M3) |

## Review
These were built quickly for the brick breaker's look and should be settled
deliberately. Each one names the choice made and the question to answer.

1. **Material: a palette or a shader?** ADR 0010 says a material is "a shader
   plus its parameters, assigned per asset or node"; ADR 0011 says a palette
   painted onto regions. What's built is a palette assigned per whole path.
   *Are these two layers (painted surface materials, plus per-node custom
   shaders on top), and should ADR 0010 say so?*
2. **Emission is a strength, not a colour.** It's emission times the art's
   own colour, because of WebGPU's 32-byte limit on a pass's targets. A
   white thread can't glow red. *Is "glows in its own colour" enough, or do
   we need an emission colour (a channel of its own, or the colour
   transform)?*
3. **The lighting model is Blinn-Phong point lights** with a
   `1 / (1 + (d/r)²)` falloff and no shadows. *Enough for the four
   templates? Do we want spot or directional lights, shaped light (DE-41),
   and self-shadowing from relief?*
4. **Glass shows only the backdrop** (what's drawn before the first glass
   item). Glass bricks in front of glass would look wrong. *Acceptable until
   render layers, or does the brick breaker need glass behind glass?*
5. **The background is lit like a wall.** *Should it be, or should the
   background and some art opt out (ML-53)?*
6. **The tone map is fixed** (a knee at 0.8). *Should it be a project
   setting, along with a colour grade?*
7. **HDR through the colour transform:** a multiply past 1 on emissive art
   glows. It's clever, but it overloads the colour transform. *Keep it, or
   animate an emission property instead?*
8. **Memory:** about 290 MB of targets at 1080p (four multisampled
   channels). *Try lower-resolution or non-multisampled channels before M8?*
9. **Relief is vector layers baked to a raster at load,** at two texels a
   unit, at most 512 on a side. This settles ADR 0011's storage question for
   now. *Should it stay vector layers once there's a sculpting tool (DE-20),
   or become raster height, or both?*
10. **Layering shards.** A brick's shards live inside the brick, so in
    painter's order they'd fly *under* every brick drawn after it, and glass
    shards over a glass brick hit ML-25. *Keep shards within the brick's own
    footprint until render layers (M8) or a draw-order override settle it?*

## Open questions
- **Does perception depend on lighting?** In the experiment, lit UV went dim
  away from lights. That's a gameplay choice per mode (ADR 0010's findings).
- **A UV channel, or shapes visible only in a perception mode?** Undecided;
  add a channel only if a game needs one.

## Links
- [ADR 0010](../adr/0010-render-policies.md): channels, materials, lighting,
  and the experiment's findings
- [ADR 0011](../adr/0011-art-with-relief.md): relief and painted materials
- [rendering.md](../rendering.md#lit-frames-implemented-m6-adr-0010s-first-slice):
  the passes as built
- Roadmap: M6 "A look that shows off the engine"; 0.4.0's render
  layers
