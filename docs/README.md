# Planning docs

- [vision.md](vision.md): what Backstage2D is (a 2D game engine with a Flash-inspired editor), and what it isn't
- [architecture.md](architecture.md): crate layout and core data model
- [rendering.md](rendering.md): the renderer (what's implemented, what's next)
- [scripting.md](scripting.md): game code (ADR 0009 in short) and its open questions
- [platforms.md](platforms.md): supported platforms (modern only, Wayland first)
- [dev-setup.md](dev-setup.md): building on the dev host (GTK via Homebrew)
- [commands.md](commands.md): every command, including re-blessing reference data
- [testing.md](testing.md): automated tests: tiers, goldens, snapshots, `scripts/check.sh`
- [releases.md](releases.md): the releases from 0.1.0 to 1.0.0: what each claims, its scope, and its proof
- [roadmap.md](roadmap.md): the work, done and to come, by release
- [verification.md](verification.md): the plan for hardening what's built, beside the roadmap
- [specs/](specs/): what each capability should do, and its status (living documents)
  - [Materials and lighting](specs/materials-and-lighting.md) (proposed)
  - [Drawing and relief editing](specs/drawing-and-relief-editing.md) (proposed)
  - [Editor panels](specs/editor-panels.md) (proposed)
  - [Compositions and animation](specs/compositions-and-animation.md)
  - [Game runtime](specs/game-runtime.md)
  - [Audio](specs/audio.md)
  - [Publishing](specs/publishing.md)
- [musings/](musings/): exploratory notes, not decisions or plans
  - [Mobile and tablet platforms](musings/mobile.md)
- [adr/](adr/): architecture decision records (one file per decision)
  - [ADR 0001](adr/0001-gui-framework.md): GTK 4 + Relm4.
  - [ADR 0002](adr/0002-stage-process-isolation.md): the stage and tools process split.
  - [ADR 0003](adr/0003-document-model.md): the document model, the evaluated scene, and time.
  - [ADR 0004](adr/0004-commands-and-document-authority.md): edit commands, the document log, and document authority.
  - [ADR 0005](adr/0005-edit-state.md): edit state (selection, playhead) lives in the editor; the
    stage mirrors it.
  - [ADR 0006](adr/0006-on-stage-editing.md): on-stage drags are stage gestures. They preview on a copy, and
    the stage commits one command. Animated properties get keys at the
    playhead, and so do edits in Properties. The Points tool's drags work the same way; the points selected
    are stage state (its 2026-12-22 addendum).
  - [ADR 0007](adr/0007-movie-format.md): published movies (`.bs2m`) are deflated RON in a versioned
    container, without editor-only data. Revisit before shipping output.
  - [ADR 0008](adr/0008-game-runtime.md): a 2D game engine: compositions are templates; a world of
    instances named by generational handles; `step` on a fixed tick,
    `evaluate` pure; a director of scenes; controllers; code parity; named
    clocks; four genre templates.
  - [ADR 0009](adr/0009-game-code.md): game code is Rust compiled by rustc. Our template games keep to
    a value-semantics subset (borrows only as parameters, no lifetimes,
    handles for sharing); people's projects are regular Rust, with no subset
    imposed. There is no interpreter before 1.0 (its 2026-12-30 addendum). A project
    with code is a Rust project: `Cargo.toml` in its folder, code in `src/`.
    Play builds and runs it, asking once per folder (its 2026-12-27 addendum).
  - [ADR 0010](adr/0010-render-policies.md) (proposed): render policies (live vector, cached, baked, bitmap),
    render layers, named channels and channel layers, materials, lighting and a
    final remapping pass, and text.
  - [ADR 0011](adr/0011-art-with-relief.md) (proposed): art with relief: draw flat, sculpt depth as a height
    field, paint materials; no 3D models. Its editing
    decisions (2026-12-10 and 2026-12-18: separate shapes combined on request,
    paths in groups as storage, channel layers) steer the editor work.
  - [ADR 0012](adr/0012-audio.md): audio. WAV, Opus, and Vorbis files; synths (sound as math)
    baked at load; sequences whose tempo follows a clock. Sounds are named
    project data; `step` emits one-shots as events, and music is world state.
    Our own mixer on cpal, in the player only.
  - [ADR 0013](adr/0013-authoring-and-runtime-graphs.md) (proposed): the authoring graph is compiled at publish into a
    runtime graph: identity opt-in, static subtrees fold, features expand.
    Games never get renderer APIs for performance.
  - [ADR 0014](adr/0014-licensing-and-cla.md): split licensing (`MIT OR Apache-2.0` for runtime crates, games,
    samples, and test tooling; `GPL-3.0-only` for editor crates
    `backstage_tools`, `backstage_stage`, `backstage_svg`, `backstage_share`,
    `backstage_show`) and a path-scoped
    inbound CLA (Harmony's HA-CLA-I, verbatim) for editor contributions only.
