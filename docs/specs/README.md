# Specs

A spec says **what a capability should do**: what it looks and feels like,
what exactly it promises, how it's authored, and how we know it works. It sits
between the other planning docs:

| Doc | Answers | Changes when |
|---|---|---|
| [vision.md](../vision.md) | what Backstage2D is | rarely |
| [ADRs](../adr/) | **why** we chose a design | a decision is made or reversed |
| **Specs** | **what** a capability does, and its status | its behaviour changes, or we decide what it should be |
| [releases.md](../releases.md) | **which release** claims what, and its proof | a release's scope changes |
| [roadmap.md](../roadmap.md) | **when**, in what order | work is planned or done |

Specs are **living**: one per capability area, kept current, not one per
change. A change that alters behaviour updates its spec in the same commit,
as it checks off the roadmap. We borrowed this pattern from spec-driven tools
(GitHub's Spec Kit, OpenSpec) without adopting the tools.

## The specs
- [Materials and lighting](materials-and-lighting.md): how lit art looks,
  the effects catalogue, and what the engine renders.
- [Drawing and relief editing](drawing-and-relief-editing.md): how art,
  relief, and materials are made in the editor.
- [Editor panels](editor-panels.md): what each panel is for: the timeline
  with its outliner, the Library's production items, Imports' files, and
  Properties.
- [Compositions and animation](compositions-and-animation.md): the node
  tree, animations, nesting and the mixer, blending, and how a scene is
  evaluated.
- [Game runtime](game-runtime.md): the world and handles, clocks, the fixed
  tick, input, the director, game code and `Cx`, collision, the camera, and
  replays.
- [Audio](audio.md): sounds, formats, synths and songs, the mixer, and
  output.
- [Publishing](publishing.md): movies, Play and Publish, the web, and game
  binaries.

## Format
Each spec has these sections, in this order:

1. **Intent:** what it's for, and what it should look or feel like. Reference
   images or samples where words fall short.
2. **Requirements:** numbered (`ML-3`, `DE-12`), so commits, plans, and tests
   can cite them. Each one is a single, checkable statement with a
   **status** and what **verifies** it (a sample, a golden, a test, or "look
   at it").
3. **Authoring:** for each feature, how a person makes it today: in Rust,
   in project files (RON), or with an editor tool. A feature the engine
   renders but nobody can author in the editor isn't finished.
4. **Review:** decisions made quickly that should be revisited, each with
   the question to settle. Items leave this section by becoming
   requirements, by being dropped, or by moving into an ADR.
5. **Open questions:** what must be decided before work can start, with the
   criteria for deciding.
6. **Links:** the ADRs behind it and the roadmap items that deliver it.

### Statuses
- **Built:** in the engine, tested, on `main`.
- **Partial:** built in a narrower form than the requirement; the note says
  what's missing.
- **Planned:** agreed, not started, with the release it's for
  (`Planned (0.3.0)`), or "Later".
- **Proposed:** written down for review, not agreed yet.
- **Dropped:** kept a short while with the reason, then removed.

### Rules
- **Names in backticks in a Verifies cell must exist:** a path names a file
  in the repo, and anything else (a test, a function) appears in the source.
  Statuses start with one of the five above. `spec_references` in
  `backstage_core` checks both, so renaming a test means updating the spec
  in the same commit. Prose ("director tests") isn't checked, so prefer
  names.
- **Requirements describe behaviour, not code.** "A glass pane shows what's
  behind it, bent by its relief" belongs here. A struct's fields belong in
  the code's doc comments.
- **Visual requirements cite something you can look at:** a sample project,
  a golden image, or an example with a command line.
- **The "how" of building something goes in the plan for that step** (plan
  mode), not here. Notes on how something was built, which used to be added
  to ADRs, go in the spec next to the requirement they explain.
