# Releases

The way to a stable 1.0.0 (agreed 2026-12-30). Each release makes one claim,
proves it with something made in the editor, and ships on Windows, Linux, and
macOS. The [roadmap](roadmap.md) has the work itself, under the same numbers;
the [specs](specs/README.md) say what each capability does, and name the
release a planned one is for.

## Rules
- **A release is finished when its proof is,** not on a date. There's no
  public build before 0.1.0.
- **Small releases come in between** (0.1.1, 0.1.2, and so on), from `main`,
  whenever it has something worth having. They make no claim and need no
  proof, but are built, checked, and tagged like any other. They can carry
  finished parts of the next numbered release, and `main` stays fit to release.
- **Its scope is a list of spec requirements.** Work without one yet gets its
  requirements when it's planned. A new idea goes to a later release, unless
  the proof fails without it.
- **Loose ends** go under the release that fixes them, or "Later". One that
  loses work or breaks a published game doesn't wait for the next claim: it's
  fixed first, and a small release takes it out.
- **Every release opens projects saved by earlier ones.** Game code may need
  changes before 1.0; the release notes say which.
- **The version** is the workspace's, in `Cargo.toml`, and a release is a tag
  that matches it (`v0.1.0`). The project, movie, and protocol format numbers
  are separate, and move only when a format does.

## The releases

### 0.1.0: make a brick breaker
- **Claim:** a game's art, levels, and data are made in the editor, and its
  logic is Rust that a coding agent can write from what's staged there.
- **In the editor:** scenes and their transitions, input actions, clocks
  (GR-16), synths and songs, level layouts, and reordering and grouping in the
  outliner.
- **Shipping it:** version and build ID, icons, the welcome screen, samples,
  About and notices, user docs, Report a Problem, an update notice, game code
  from a downloaded editor, and builds made from a tag: a Windows zip, a
  Flatpak, and a DMG.
- **Proof:** the brick breaker staged from an empty project, its logic written
  by a coding agent that can't see ours. [How it's run, and what
  passes](#the-proof-of-010).

### 0.2.0: games that create things
- **Claim:** game code makes and removes what it needs as it runs.
- **Scope:** spawning (GR-6), timers and seeded random numbers (GR-57),
  gamepads (GR-34), web builds with game code (PB-14), and importing sound
  files (EP-5).
- **Proof:** the falling-block template, with a sound imported from a file.

### 0.3.0: draw with depth
- **Claim:** high-resolution vector art is drawn, sculpted, and lit in the
  editor. This is what sets Backstage2D apart, so it comes before bitmaps.
- **Scope:** pulling regions up and down (DE-20), relief brushes (DE-22,
  DE-22a) that re-bake as the pen moves (DE-26), relief that stays sharp
  zoomed in, the shape builder (DE-5), the pressure brush (DE-10), surface
  layers (DE-28), shading to normals (DE-29), and repeat, scatter, and shatter
  (DE-70, DE-71).
- **Proof:** the brick breaker's art that's made in code today, redrawn in the
  editor.

### 0.4.0: HD bitmaps, then pixel art
- **Claim:** painted art gets the same relief and light as vector art, at any
  resolution.
- **Scope:** bitmaps, with height and normal maps painted or imported for
  high-resolution art first (DE-27, DE-80, DE-81, ML-33); then sprite sheets,
  pixel mode, render layers (ML-52), and named channels (ML-50). Also sound format options (AU-24).
- **Proof:** a lit, painted HD character beside vector art, and a small
  pixel-art scene.

### 0.5.0: characters that move
- **Claim:** a character is animated in the editor, and its states choose what
  plays.
- **Scope:** animated drawings (DE-60) and deformers (DE-61), state machines
  with their graph panel, blend spaces (CA-27), and the director panel
  (GR-44).
- **Proof:** one character that idles, runs, and jumps.

### 0.6.0: platformers
- **Claim:** a platformer's levels and movement need no engine work.
- **Scope:** tilemaps, authored colliders, and a character controller (GR-62);
  a camera that follows (GR-72).
- **Proof:** the platformer template.

### 0.7.0: worlds
- **Claim:** a game can be a place to explore, and come back to.
- **Scope:** saves (GR-45), room transitions, dialogue and menus, sorting by
  y, and a tile painter.
- **Proof:** the top-down adventure template.

### 0.8.0: fast and small
- **Claim:** games run well on ordinary laptops.
- **Scope:** compiled runtime graphs, baked relief (ML-34), the movie payload
  (PB-6), and lit 1080p on integrated graphics (ML-54). In the editor, one GPU
  for everything, chosen by the user (EP-38), and faster stage frames if
  measuring shows they're worth it.
- **Proof:** all four templates hold 60 Hz on the target laptop (Intel UHD 620
  class).

### 0.9.0: freeze
- **Claim:** what's here is what 1.0 will be. No new features.
- **Scope:** file formats and the game API settled, the docs finished, and
  signed macOS and Windows builds.
- **Proof:** a beta with people outside the project.

### 1.0.0: stable
- **Claim:** projects, movies, and game code written for 1.0 work in every
  1.x.
- **Proof:** all four templates ship, and no known bug loses work.

## The proof of 0.1.0
A new game's code gets the engine through Cargo, which fetches our whole
repository, and the app carries the brick breaker as its sample. An agent
could find the answer in either, so the proof is run without them.

**Set up:**
- The agent works in the new project's folder, with what the editor puts
  there (the guide, the list of names, and the starter code).
- The engine comes from a copy with only the crates a game needs: no
  `games/brick_breaker`, no `samples/brick_breaker.bs2d`, and no git history,
  which has both.
- The app's own brick breaker sample is taken out, Cargo's cache holds no
  other copy of the repository, and the agent has no web access.
- The brief is written before the run: the game's rules as a player would
  describe them, naming none of our code.

**It passes when:**
- The project was made in the editor from an empty one: its art, scenes,
  levels, input actions, clocks, and sounds. Nobody edited its files by hand.
- The agent wrote all the game's code, in the project's `src/`, without
  changing the engine. Nobody edited that code, and what the agent was told
  after the brief is what a player could say, such as "the ball gets stuck in
  the corner".
- The game does everything in the brief: a title screen, three levels, lives
  and a score, bricks of different kinds, drops that widen the paddle and add
  balls, sounds and music, and an ending whether it's won or lost.
- Published from the packaged editor on Windows, Linux, and macOS, it's played
  from start to finish on each.

The brief, what the agent was told, and the finished project are kept, so the
proof can be run again. If it fails, what it was missing is fixed in the
editor, the engine, or the guide, and a new agent starts over.

## Not needed for 1.0
An interpreter for game code
([ADR 0009](adr/0009-game-code.md#addendum-no-interpreter-before-10-2026-12-30)),
a packed project file (projects stay folders), video, the point-and-click
template, a projector, an AppImage, perception modes (ML-51), and dockable
panels.

## Not placed yet
Requirements that no release has claimed. Each is placed, or dropped, by the
time the release nearest to it is planned:
- **Drawing (0.3.0):** live combining (DE-11), the derived base (DE-24), a
  material brush (DE-31), emissive and glass shapes over art (DE-32), shapes
  that filter light (DE-41), side by side views (DE-52).
- **Look (0.3.0 or 0.4.0):** cast shadows (ML-15), custom shaders (ML-26),
  further surfaces (ML-27), art that opts out of
  lights (ML-53).
- **Animation (0.5.0):** relief for each keyframe drawing (DE-25), building
  blend shapes between drawings (DE-62), masks (CA-35).
- **Sound:** hearing a sound in the editor while making it, rather than only
  in Play (AU-47; settled when 0.1.0's synth editing is planned); FLAC, MP3,
  and loop points (AU-25).

## What the older milestones became
Specs, ADRs, and code comments written before this name milestones M0 to M9.
M0 to M6 are done. M7 is 0.2.0; M8 is 0.4.0 (bitmaps, render layers,
channels), 0.5.0 (state machines, the director panel), and 0.6.0 (tiles, the
camera); M9 is 0.7.0.
