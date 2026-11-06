# ADR 0010: Render policies, render layers, and text

**Status:** Proposed (2026-11-05). Fixed in detail as each part is built:
text in M6, bitmaps, policies, and render layers in M8 (see the roadmap).

## Context
Games made with Backstage2D mix **pixel art and vector art**. Vector art
should run fast: drawn live on the GPU when it has to scale or morph, but
cached or baked into bitmaps when that's cheaper. Pixel art needs exact,
nearest-neighbour sprites and tiles. Text is needed from the first template
(a score). Today the renderer tessellates every shape with lyon each time
the project changes, skips bitmaps, and has one project-wide `pixel_art`
setting ([rendering.md](../rendering.md)).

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

### Render layers
A scene draws through one or more **render layers**, each with its own
resolution and sampling. For example, a pixel-art world drawn at 320×180,
upscaled by a whole number, with vector UI drawn over it at the display's
resolution. The project-wide `pixel_art` setting becomes a per-layer
setting (whole-pixel positions and nearest sampling within that layer).

### Text
- Shaping and layout with a cosmic-text/swash-class library (MIT or Apache).
- Glyphs from an atlas at small sizes, tessellated outlines at large ones.
- Bitmap fonts for pixel art.
- M6 needs only a first path: a score in one font.

## Consequences
- `Scene` items gain a policy (and a layer), and the renderer gains a sprite
  batcher and an atlas manager. Goldens cover each policy.
- Fonts become assets, embedded in published games.
- New dependencies get a licence check (no GPL).
