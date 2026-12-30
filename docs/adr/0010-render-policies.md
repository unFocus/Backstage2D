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
- [ADR 0011](0011-art-with-relief.md) (proposed) develops two channel layers
  further: relief sculpted as height, and painted materials.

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

#### Implementation notes: lighting, the first slice (M6)
Pulled forward for the brick breaker's look (the roadmap's "A look that shows
off the engine"), as general features driven by project data, not a game hook:
- **A project is lit or it isn't.** `ProjectSettings.lighting` (`Lighting`:
  an ambient colour, an exposure, and optional `Bloom` with a threshold,
  strength, and radius in stage units). With none, nothing changes: lights,
  materials, and relief are ignored, and every earlier golden stays the same.
- **Lights are nodes** (`NodeKind::Light`: a colour, an intensity that can pass
  1, a radius where it has dimmed to half, and a height above the stage). They
  sit anywhere in the tree, so a light rides the ball or the paddle, is
  animated like anything else (opacity scales its intensity, the colour
  transform tints it), and game code moves it by moving its instance (code
  parity). `evaluate` lists them in `Scene.lights` in stage space; they draw
  nothing and aren't picked.
- **Materials are a project palette** (`project.materials`, ADR 0011), named
  per path by `StyledPath.material` and per text by `Text.material`:
  `emission` (the fill shines at that multiple of its colour, unlit, HDR past
  1), and `gloss` and `shininess` (Blinn-Phong highlights). Without one a
  path is matte. An emissive material of 1 shows text in its own colour
  whatever the light. Materials don't light other things: a light does.
- **HDR colour:** in a lit frame the colour transform isn't clamped, so a
  multiply above 1 on something emissive makes it glow brighter. That's how
  an animated pulse reaches the bloom.
- **Glass** (`Material.glass`, with a `refraction` in stage units): a glass
  path shows the **backdrop**, everything drawn before the first glass item
  in the frame, lit, bent by the glass's own normals (relief) and filtered by
  its fill colour (white is clear), with its own highlights and emission.
  When a frame has glass, the art pass stops at the first glass item, the
  backdrop is lit into its own target, and the rest is drawn on. So glass
  doesn't show other glass behind it, only the backdrop. Render layers (M8)
  would make the backdrop "the layers below" instead.
- **Not yet channels in general.** The four targets are fixed (albedo,
  normal and height, surface, glass), not the declared channels above,
  and there's no final remap or perception mode. Those, render layers, and
  custom materials stay M8 work.
- **WebGPU allows 32 bytes a sample** across a pass's colour targets, and
  each target costs 8 whatever its format. So emission isn't its own colour:
  it's a strength in the surface target (with gloss and shininess), times the
  albedo. A colour transform past 1 scales the albedo back into range,
  keeping its hue, and adds the excess to that strength.
- **Passes:** art (multisampled channels, resolved), lighting (ambient plus
  every light, diffuse and highlights, in linear light, then exposure;
  emission is the brighter of lit colour and emission, as the experiment
  found), bloom (a dual filter: threshold, halvings to reach the radius, a
  tent back up), and a final pass. **The tone map** is a knee at 0.8: below
  it light shows as it is, above it the brightest channel rolls off towards
  1 with the others keeping their share (hues hold), and light far past
  white burns towards white. Inside the stage only: the pasteboard, the
  player's bars, the grid, and the editor's marks stay unlit, drawn around
  the final pass. The stage's background colour is lit like a wall.
- **Lit and unlit frames share** tessellation, the mesh cache, the
  instance transforms, pixel-art snapping, and the editor's overlays
  (`backstage_render::lit`). The editor's stage shows a lit project lit.
- **Memory:** 24 bytes a pixel of channels, five times over (multisampled and
  resolved), plus the light, backdrop, and bloom targets: about 290 MB at
  1080p.
  Lower-resolution or non-multisampled channels remain the saving to try.

#### Addendum: per-scene lighting (2026-12-08)
The brick breaker's three levels each tell a colour story the way stage
lighting does: neutral art, coloured lights, tints, and **their own lighting
settings**. Lighting settings were project-wide, so:
- **A director scene can carry lighting** (`project::Scene.lighting`, a whole
  `Lighting`). Lighting is part of what a scene is, beside the world settings
  ADR 0008 gives scenes (camera, bounds), not a property of a composition: a
  composition is a template that can be instanced anywhere, and a lighting
  setting on a nested one would mean nothing.
- **Which lighting applies** (`Project::lighting_for`): the running scene's,
  if it shows the composition being drawn; else the first scene showing it
  that has lighting (the editor shows a composition with no scene running,
  so it shows a level in its own light); else the project's. A scene's
  lighting replaces the project's whole, and lights an unlit project.
  Turning lighting off for one scene of a lit project isn't expressible yet.
- **`evaluate` resolves it** into `Scene.lighting`, and the renderer reads only
  that, so the renderer still draws only what `evaluate` gives it.
- **No format bump.** The field is optional and left out when absent, so older
  files and movies load unchanged and are written byte for byte as before.
  Older readers ignore it (serde skips unknown fields), drawing such a scene
  in the project's lighting.

### Text
- Layout past one line with **Parley** (see
  [below](#several-lines-parley-2026-12-30)).
- Glyphs from an atlas at small sizes, tessellated outlines at large ones.
- Bitmap fonts for pixel art.
- M6 needs only a first path: a score in one font.

#### Implementation notes: the first path (M6)
- **Fonts are project assets** (`AssetKind::Font`, any OpenType font the
  user has the right to embed), never an engine built-in. They travel as
  `AssetFiles` (movie version 2, ADR 0007). Our examples use Atkinson
  Hyperlegible Next (OFL), kept once under `assets/fonts/` with its licence.
- **A text node** (`NodeKind::Text`): one line, a font, an em size in stage
  pixels, a `wght` weight, a colour, an alignment (start, centre, end on
  the origin, which sits on the baseline), and proportional or tabular
  figures. Size changes by scale and colour by the colour transform, as for
  shapes. Game code shows another string with `Cx::set_text` (a world
  override like `set_node`, which doesn't interpolate).
- **Shaping with harfrust** (HarfBuzz's official Rust port; MIT) and
  **outlines with skrifa** (Google's fontations, as in Chrome; MIT/Apache).
  Both pure Rust on one `read-fonts`. The layout is cached per font,
  string, size, weight, and figures.
- **Each glyph is a tessellated outline**, cached as a mesh per font,
  glyph, size, weight, and colour, and drawn as its own instance. The
  editor's outline view and hit testing (the line's box, so the gaps
  between letters select it) work as for shapes. No atlas yet: fine for a
  score and titles; small text and lots of it want the atlas above.
- `evaluate` emits `DrawContent::Text { text, string }`, the string a
  `Cow` (borrowed from the node, owned when game code set one), so
  `evaluate`'s signature didn't change.
- In the editor, the Text tool places a text, and Properties edits its fields
  with `SetNodeKind` (EP-35, EP-6). A project with no font gets Atkinson
  Hyperlegible Next with its first text, in the same entry. It's a project
  asset like any other from then on, not a built-in, and its licence is
  saved beside it.
- Not yet: typing on the stage, several lines, and bitmap fonts.

#### Several lines: Parley (2026-12-30)
When text needs more than one line (dialogue, 0.7.0), lay it out with
[Parley](https://github.com/linebender/parley) (MIT or Apache; found by way of
Blitz, which builds on it). Not built yet; checked with 0.14:
- **It does what's missing:** wrapping, alignment over several lines, mixed
  styles in one text, and right-to-left scripts. Its editing model (cursor,
  selection, input methods) could also serve typing on the stage.
- **It fits what we have.** It shapes with harfrust and reads fonts with
  skrifa, in the versions we use, so glyph outlines, their cached meshes, and
  picking can stay. On one test line it chose the same glyphs as harfrust
  alone, within 0.06 px at 32 px.
- **Fonts stay project assets:** its `system` feature, which finds installed
  fonts, stays off, so text looks the same on every machine.
- **It costs** about 170 KB gzipped in a web game (estimated with a small
  size-optimized test; the web player was 1.7 MB before `wasm-opt`). Measure
  it in the player when it goes in, and decide then whether a Cargo feature
  should leave it out.
- **Parley, skrifa, and harfrust are upgraded together** from then on, and
  Parley still makes breaking changes between releases.

**Menus may want [Taffy](https://github.com/DioxusLabs/taffy)** (MIT), the
flexbox and grid layout library Blitz also builds on. It's worth having if
menus resize around their text or adapt to the screen; menus placed by hand
don't need it. It added about 83 KB gzipped in the same test (0.17). Undecided
until menus are designed (0.7.0).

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
  - ~~The WebGL fallback may not support everything here.~~ There is no
    WebGL fallback: the web target is WebGPU only (2026-12-14,
    [platforms](../platforms.md)).
- Fonts become assets, embedded in published games.
- New dependencies get a licence check (no GPL).

## Findings: the lit vectors experiment (2026-11-07)
`crates/backstage_render/examples/lit_vectors/` is a throwaway example with its
own passes, separate from `Renderer`. It draws an original garden of 89 items
from 15 shapes.

**Verdict (the user, after running it):** worth pursuing. It looks good, though
inflating every shape the same way gives a soft, toy-like style that won't suit
every game. The clocks work and make sense. The final remap stays. A dedicated
UV channel is undecided: the alternative is ordinary shapes visible only in a
perception mode (ADR 0008's addendum), with a channel added only if a game needs
one. Nothing here has to be settled before M8.

**Open: richer normals.** The user wants to consider normal maps with form inside
a shape (straps, buckles, folds, bricks), not one dome per drawing. The passes
already take any normal, so the question is where normals come from:
- layered vector paths, each adding height, derived at bake time
- authored height shapes, as in "Channel layers" above
- imported normal map images, as for bitmaps (the `_n` convention)

Height composes across layers where normals don't, so height is the better source
form for vector art. Round 2 below tries it.

### Look
- **Bevel width decides whether it looks dated.** With a dome only 5 units wide,
  it's the old emboss effect: hard rims around flat tops. At 14 units, small
  shapes (petals, leaves) read as soft and rounded, but a large boulder still
  has a flat top and a rim. At 40, the boulder looks sculpted too.
- **So one fixed width is the wrong default.** The width should probably follow
  each shape's size, such as a share of its deepest interior distance, rather
  than being set in absolute units. Not tried yet.
- Blurring the height kept the medial axis from creasing. On leaves, the
  remaining ridge reads as a midrib.
- **Emission needs glow.** Without bloom the lantern is a flat, unshaded disc.
  A second light placed on it helps by spilling onto its surroundings, but the
  disc itself still looks like a sticker. Plan on bloom.
- **Lighting needs a tone map.** Channels clip one at a time, so a bright light
  turns an orange surface yellow. Taking the brighter of lit colour and emission
  fixes this only up to a light level of 1.
- **Flat backgrounds act like a wall under a spotlight.** It looks atmospheric
  here, but a sky should be able to opt out of lights.

### Mechanics
- **Channels and channel layers held up.** Four targets, and a UV-only shape that
  reaches its one channel through a pipeline write mask, were simple. Nectar
  guides stay invisible in human colour.
- **The final remap is a few lines,** and blending modes over time is one mix.
- **Lit UV goes dim away from lights.** Whether perception should depend on
  lighting is a gameplay decision for each mode.
- **Clocks:** integer ratio rates accumulating in flicks stayed exact, including a
  rate of 1/7, and a rate change can't jump. This drove transforms directly; a
  mixer reading a clock is still unproven until M6.
- **Normals:** rotated and mirrored shapes light correctly, tested by pixels.
  Non-uniform scale is implemented but wasn't exercised.
- **Transparency:** one translucent shape over art showed no artifacts when
  normals blended by alpha. Stacks of translucent layers weren't tried, so the
  named risk is only partly checked.

### Costs
Measured on the machine at hand (Kaby Lake-R, GTX 1050 Mobile), release build.
Frame times wait for the GPU and exclude presenting.

| | 960×540 | 1920×1080 |
|---|---|---|
| GTX 1050 Mobile | 2.5 ms | 7.9 ms |
| lavapipe | 39 ms | 111 ms |
| Target memory | 46 MB | 184 MB |

- **Memory is the sharp cost:** 93 bytes a pixel, of which 68 are the multisampled
  copies of the channels. Lower-resolution or non-multisampled channels are the
  obvious saving, and weren't measured here.
- **Baking** 13 shapes takes about 90–130 ms on one thread, so 7–10 ms a shape,
  brute force. That's fine at load or publish time. It's too slow to run per frame
  on art that morphs, which would need a GPU distance field.
- **Baked in each shape's own space,** relief rotates and scales with the art, as
  "attached to nodes" asks.

## Findings: round 2, a character with a matching normal map (2026-11-07)
`--scene character` in the same example: an original hooded wanderer in front of a
brick wall, with 340 paths, written by hand as coordinates. It's lit by one warm and
one cool light, with no shadows, bloom, specular, or tone map.

**Verdict (the user, after running it):** it looks really cool, and the custom
normal map is worth the cost. Software rendering isn't a target, so lavapipe's
frame time doesn't count against it.

### Look
- **Authored relief is the difference.** Compared on the same art with `F`, the
  silhouette-only bake reads flat and inflated. The authored map gives cloak folds,
  chest, boots, and hewn brick faces that respond to each light.
- **The art itself is a clean, stiff, symmetric cartoon,** not painterly. That's a
  limit of writing coordinates by hand, not of the pipeline. A real test of the
  style needs an artist's SVG.
- **A dome alone looks like a sticker on broad forms.** A face or a brick swell
  needs a rise with no rim at its edge, so the layers gained `Soft`, a smooth swell.
  An authoring tool needs both kinds.
- **8-bit normals showed no banding** in a 3× crop of the chest. A PNG-loaded map
  and the baked map differ by a mean of 0.06 levels in the lit image, and at most 9.
  Smoother art could show more.

### Mechanics
- **Height layers worked as the source:** about 980 layers in painter's order
  (covers, additions, swells, folds), with the colour and relief of a part declared
  together so they can't drift apart.
- **Hard height steps alias.** Steep edges made jagged dashes in the normals until
  layer edges blended over 1.5 texels.
- **PNG in and out:** RGB with green up. Nothing else had to change for an imported
  map, so bitmaps with `_n` companions can use the same path.
- **One map for the whole scene** suits a static test. Moving parts would need a map
  per part, which this round didn't try.
- **A bug that round 1 hid:** the box blur's running sum was wrong at the edges of
  its range, which zero margins concealed. On a full-scene map it drew streaks. It's
  fixed in the example, with regression tests.

### Costs
Release build, same machine as round 1.

| | |
|---|---|
| Normal map | 1280×1600, 16 MB as RGBA16F |
| Building the art and baking the authored map | about 1.6 s on one thread |
| Silhouette-only bake, for comparison | 0.9 s |
| PNG | 1.5 MB, 37 ms to load |

- **The art pass is nearly all of the GPU time.** The window's overlay (`I`) times
  each pass with timestamp queries. For the character in a 640×800 window, the art
  pass takes 3.9 of 4.2 ms on the GTX 1050 Mobile and 8.5 of 9.4 ms on the Intel
  UHD 620, while lighting and the final pass take under 1 ms. So the four
  multisampled channels, not the lighting, are where to save.
- **Loading beats baking** by about 40 times, so publish should ship the map rather
  than bake at load. The bake is fine as an authoring step, if it's incremental.
- **The character costs little more than the garden on real GPUs.** The slower one
  misses a 60 Hz budget (16.7 ms) at 1080p with either scene, but fits at 720p. Frame
  times wait for the GPU and exclude presenting.

| Lit view, ms a frame | Character, 720p | Character, 1080p | Garden, 720p | Garden, 1080p |
|---|---|---|---|---|
| GTX 1050 Mobile | 4.3 | 8.4 | | 8.0 |
| Intel UHD 620 | 9.2 | 18.1 | 8.5 | 14.9 |

- **Lavapipe is much slower on the character** (183 ms at 640×800, against the
  garden's 39 ms at 960×540). The cause wasn't investigated, because software
  rendering isn't a target; it only runs the tests.
