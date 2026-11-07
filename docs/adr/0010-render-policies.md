# ADR 0010: Render policies, channels, materials, and text

**Status:** Proposed (2026-11-05). Fixed in detail as each part is built:
text in M6, bitmaps, policies, render layers, channels, materials, and
lighting in M8 (see the roadmap). An experiment comes first, and its result
can change the channel and lighting sections.

## Context
Games made with Backstage2D mix **pixel art and vector art**. Vector art
should run fast: drawn live on the GPU when it has to scale or morph, but
cached or baked into bitmaps when that's cheaper. Pixel art needs exact,
nearest-neighbour sprites and tiles. Text is needed from the first template
(a score). Today the renderer tessellates every shape with lyon each time
the project changes, skips bitmaps, and has one project-wide `pixel_art`
setting ([rendering.md](../rendering.md)).

We also want dynamic lighting, glow, and perception mechanics such as seeing
as a bee does ([ADR 0008](0008-game-runtime.md)). Lighting shouldn't have to
use the complex art directly: a simple layer, starting from the art and drawn
over, can do the job. This is the user's old RGBAEB idea (colour and alpha,
plus emission and bump), generalized.

## Decision

### The scene stays the contract
The renderer still draws `evaluate`'s `Scene` and never samples animations
(architecture rule 2). What changes is that each draw item says **how** it's
drawn.

### Policies
| Policy | How | Good for |
|---|---|---|
| **Live vector** | tessellated on the GPU path (lyon today; GPU compute rasterization later) | scalable art, UI, art that zooms or morphs |
| **Cached** | rasterized once into an atlas at the scale it's drawn, and re-rasterized when the scale changes enough (Flash's `cacheAsBitmap`) | many copies of the same vector art |
| **Baked** | rasterized at publish time into sprite sheets; a CPU rasterizer (tiny-skia class) is allowed | vector-authored art shipped as sprites, low-end targets |
| **Bitmap** | sprites, sprite sheets, and tiles straight from images, with nearest or linear sampling | pixel art, tilemaps |

- A policy is set on a composition or node and inherited; live vector is the
  default.
- Cached and bitmap items share one batched sprite path with atlases.
- **Atlases carry every declared channel** (see below), so they're designed
  for that from the start.

### Render layers
A scene draws through one or more **render layers**, each with its own
resolution and sampling. For example, a pixel-art world drawn at 320×180,
upscaled by a whole number, with vector UI drawn over it at the display's
resolution. The project-wide `pixel_art` setting becomes a per-layer
setting (whole-pixel positions and nearest sampling within that layer).

### Channels
- **The project declares named channels** beyond colour (for example
  `emission`, `height`, `uv`), not a fixed set.
- A render pass's targets are those channels, and only declared ones are
  allocated. A channel can run at lower resolution, which lighting usually
  tolerates.
- Anything without a channel gets its default: no emission, flat. A plain
  asset needs no extra authoring.

### Channel layers
- **Attached to nodes,** and per drawing on flipbooks, so they move with what
  they belong to. Lighting on an arm follows the arm.
- **Non-destructive:** a **derived base** from the art (for example height
  from distance to the edge, or no emission) plus authored shapes drawn on
  top. The base updates when the art changes, and the overrides survive.
- A simple drawn layer can replace the base, so lighting needn't use the
  complex art at all.
- Bitmaps use companion images (the `_n` convention for normals).
- The stage gets a view per channel, edited with the same drawing tools.

### Materials
- A **material** is a shader plus its parameters and textures, assigned per
  asset or node, with a default for everything.
- Custom shaders (water, wind, heat shimmer) are **visual only** and never
  affect `step`, so determinism holds.
- Each distinct material interrupts batching, so they're meant to be few.

### Lighting and the final pass
1. Passes write the channels.
2. A lighting pass combines them with the lights and a global ambient or
   colour grade (time of day). Emission ignores the darkness.
3. A final pass **remaps channels to visible colour**. Perception modes live
   here, blending over time and within masks.

Normals rotate with the item's transform, including flips.

### Text
- Shaping and layout with a cosmic-text/swash-class library (MIT or Apache).
- Glyphs from an atlas at small sizes, tessellated outlines at large ones.
- Bitmap fonts for pixel art.
- M6 needs only a first path: a score in one font.

## Consequences
- `Scene` items gain a policy, a layer, a material, and channel data, and the
  renderer gains a sprite batcher and an atlas manager. Goldens cover each
  policy.
- New shape and node fields default to off, so existing files should load
  unchanged.
- **Known risks:**
  - Transparency: normals don't blend cleanly through semi-transparent layers.
  - Memory: extra targets are multiplied by MSAA.
  - Style: this can look like a dated bevel effect. The experiment checks that.
  - The WebGL fallback may not support everything here.
- Fonts become assets, embedded in published games.
- New dependencies get a licence check (no GPL).
