# Rendering (wgpu)

## Phase 1: tessellated vectors *(implemented, M1)*
- **Input:** `backstage_core::evaluate`'s `Scene`. `Renderer::render` takes
  a `Frame` holding the project, the scene, the scale, the pointer, the
  `Presentation` (editor or player), and two editor-only extras: an
  outline colour per item (`outlines`) and the edited composition's origin
  mark (`origin_marker`). The player passes neither.
- **Tessellation:** lyon turns each `Shape` into one mesh. Fills use the
  non-zero rule; strokes use their width, caps, joins, and miter limit. The
  tolerance is 0.05 local units.
- **Mesh cache:** each mesh is built once, keyed by the shape's address in
  the loaded project (or a glyph, below) and its outline colour (if drawn
  as an outline). The
  cache clears when the project changes and after every commit.
- **Paints:** solid, linear, and radial gradients (up to 8 stops),
  evaluated per fragment from local coordinates, with clamped spread.
- **Per item:** world transform, opacity, and color transform
  (`c·multiply + add`), all instanced.
- **Color:** authored sRGB, blended in sRGB space (like Flash and the CSS
  default). Straight alpha.
- **Anti-aliasing:** 4× MSAA, resolved into the caller's texture view.
- **Framing** (`Presentation`):
  - **Editor:** the project's stage, fitted into the viewport with a margin,
    a drop shadow, and the background color. It's never enlarged past 1
    stage unit per logical pixel. The pointer crosshair is drawn on top as
    an engine-side editor overlay (ADR 0002), and so is a small dark cross
    at the origin of a composition entered from the Library or the timeline's outliner.
  - **Editor outline view:** items the editor outlines (a node's outline
    flag) are drawn as 1-unit strokes of every path in the node's colour,
    with no fills (`tessellate_outline`). Hidden items never reach the
    renderer: the stage drops them first.
  - **Player:** the stage fills the window, keeping its aspect ratio,
    between black bars. In pixel-art mode it scales by whole numbers once
    the window is big enough.
- **Text** (ADR 0010's first path): `text::Typesetter` shapes a line with
  harfrust and reads each glyph's outline with skrifa, from the font in
  `Frame.assets`. Each glyph is tessellated like a shape and cached (keyed
  by font, glyph, size, weight, and colour), then drawn as an instance at
  its place on the line. Hit testing uses the line's box (advance by the
  font's ascent and descent). A font that's missing or unreadable draws
  nothing and logs once.
- **Pixel-art mode:** item translations are rounded to whole physical
  pixels.
- **Not yet:**
  - bitmaps (skipped)
  - blend modes other than Normal
  - masks (skipped by `evaluate`)
  - isolated group opacity: overlapping children of a half-transparent
    group each blend on their own, as in Flash without "cache as bitmap"

## Lit frames *(implemented, M6; ADR 0010's first slice)*
A project with `settings.lighting` draws through `backstage_render::lit`:
- **Art pass:** each item into four multisampled channels: albedo (as
  authored, sRGB), normal and height (stage space), surface (emission
  strength, gloss, shininess), and glass (coverage, refraction). Normals come from the shape's relief map
  (`relief.rs`, baked from `Shape.relief` when first drawn lit) and turn
  with the item; materials come per paint, from the path that made it.
- **Lighting pass:** ambient plus `Scene.lights` (diffuse with a
  `1 / (1 + (d/r)²)` falloff, Blinn-Phong highlights), in linear light, times
  the exposure. Emission is the brighter of it and the lit colour.
- **Glass:** with glass in the frame, the items before the first glass are
  drawn and lit first into the backdrop; glass shows it bent by its normals
  and filtered by its colour.
- **Bloom:** light past the threshold, halved until it reaches the radius,
  then added back up with a tent filter.
- **Final pass:** light plus glow, tone-mapped (a hue-keeping knee at 0.8),
  sRGB-encoded, inside the stage. The editor's shadow, grid, and marks and
  the player's bars are drawn around it, unlit.

## Phase 2: options to evaluate
- **Vello** (compute-based vector rendering on wgpu): high quality, no
  tessellation cache. It needs compute shaders, which every target has
  (WebGPU on the web; there is no WebGL fallback, see
  [platforms](platforms.md)).
- Analytic AA or SDF for text.
- Declared channels, custom materials, render layers, and a final remapping
  pass: [ADR 0010](adr/0010-render-policies.md) (proposed). Lighting's first
  slice is above.

## Render targets
The renderer draws into a caller-provided `wgpu::TextureView`. The player
passes the swapchain view. In editor mode, the stage process renders
offscreen and streams frames to the editor
([ADR 0002](adr/0002-stage-process-isolation.md)).
