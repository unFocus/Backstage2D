# Vision

## One-liner
A mostly-2D game engine with a Flash-inspired editor, built in Rust on wgpu.
Build a scene visually, drop the pieces in, enter any piece to animate or
wire it up, and write the game logic in code that can do everything the
editor can ([ADR 0008](adr/0008-game-runtime.md)).

## Where it's going
Four small, original genre templates mark the way, each needing a little
more of the engine: a **brick breaker**, a **falling-block puzzler**, a
**platformer**, and a **top-down action-adventure**, the long-term target. A
point-and-click template follows when convenient.

## What we keep from Flash
- **The stage and the editor around it.** You place things on a stage,
  double-click into one to edit it, and a breadcrumb takes you back.
- **Reusable animated units:** compositions with named clips that blend
  ([ADR 0003](adr/0003-document-model.md)).
- **Vector-first art**: shapes, strokes, gradients, and tweens between them,
  alongside pixel art.
- **A standalone runtime**: published games run without the editor.

## What we change
- **No root timeline.** A project's root is a **director** that changes
  scenes. Timelines are one kind of controller among several: clips,
  Rive-style **state machines**, and sequences. The panel under the stage
  follows what you entered.
- **A runtime world** of instances named by handles. Authored scenes and
  spawned objects are the same thing, and everything the editor builds can
  be built in code.
- **Time, not frames.** Clips play in seconds at any display rate; game
  logic runs on a fixed tick. Everything is deterministic, so replays,
  rewind, and tests come cheap.
- **Independent playback speed.** Named clocks let anything run faster, slower,
  or pause on its own: hit-stops, slow motion, and watching slow plants move.
- **Game code is Rust,** and our template games keep to a value-semantics
  subset of it that isn't imposed on anyone else's
  ([ADR 0009](adr/0009-game-code.md)): no references to keep alive,
  compiled by rustc, perhaps with an interpreter for hot reload while
  developing (undecided). Designed to be easy to check, since LLMs will write much of it.
- **Flexible rendering** ([ADR 0010](adr/0010-render-policies.md)): live GPU
  vectors, vectors cached or baked into atlases, plain bitmaps, and render
  layers that mix a pixel-art world with crisp vector UI. Named channels
  (emission, height, and more) start from the art and can be drawn over, for
  dynamic lighting.
- **Art with relief** ([ADR 0011](adr/0011-art-with-relief.md), proposed):
  draw flat, then sculpt depth and paint materials, so light falls on the form
  an artist intended. Animation keeps a keyframe animator's care: held poses,
  every key considered.
- **Perception as a mechanic.** Clocks, channels, and game state combine so a
  game can change how the player perceives its world, such as seeing as a bee
  does.
- **Data-oriented core.** The document is plain data in a diffable text
  format (for git), edited through an undo/redo command log.
- **Meet authors where they are; compile out what a game doesn't use.** We'd
  rather add a capability than make people convert around its absence:
  assets they already own (audio packs are often sold as Ogg Vorbis), formats
  and tools they already use. What costs a shipped game size or dependencies
  sits behind a Cargo feature, so the game can leave it out of its build.

## Non-goals (for now)
- Opening SWF or FLA files. Maybe later as an importer, never as a
  compatibility promise.
- 3D models. Depth comes from relief sculpted into drawings
  ([ADR 0011](adr/0011-art-with-relief.md)).
- Rigid-body physics or huge entity counts. Kinematic movement and
  box/tile collision cover the games we're aiming at.
