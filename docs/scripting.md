# Game code

Decided in [ADR 0009](adr/0009-game-code.md): game code is a
**value-semantics subset of Rust**. This page summarizes it and keeps the
open questions.

## In short
- **Valid Rust source**, restricted by a checker: values are owned, `&` and
  `&mut` appear only as parameters (read and inout), and nothing stores or
  returns a reference, so there are no lifetimes. No `Rc`, `RefCell`, or
  `unsafe`.
- **Shared things are reached by handle.** The world owns every instance
  ([ADR 0008](adr/0008-game-runtime.md)); game code holds generational
  handles and asks the world.
- **Two backends:** a tree-walking interpreter in the player during
  development (instant hot reload, serializable state), and rustc for
  release. One parser and checker feed both. *Whether to build the
  interpreter is undecided (2026-12-27); until then rustc does both.*
- **The engine API** is described once and covers everything the editor can
  author (code parity). Both bindings are generated from that description.
- **First step (M6):** the brick breaker's game code is a plain Rust crate
  in this style, run natively. The interpreter, if it's built, is on the
  language track (see the roadmap).

## Open questions
- **References bound by loops and iterators.** `for b in &bricks` binds a
  reference to a local, and iterator adapters pass references to closures.
  The early lint treats both as parameters (they can't outlive the loop
  body or the call). The real checker has to decide whether that's the
  rule, or whether loops bind by value or inout as Hylo does. Promising that
  the checker refuses everything rustc would is the expensive part of the
  language track; using rustc as the referee (`cargo check` in the
  background and in CI) is the cheaper alternative to weigh when it starts.
- **Events and time in plain Rust.** *Answered for now (engine API part 1,
  ADR 0008's implementation notes):* a `Game` value with `start`,
  `scene_started`, and `tick(&mut self, cx: &mut Cx)` hooks. Waiting lives
  in game state. Timers (M7) and state machines (M8) will cover more; a
  small `async`-like facility stays open. The earlier strawman had
  `on marker("land")`, `on click(btn)`, and `await tween(..)`; markers and
  UI listeners don't reach game code yet.
- **How much of generics and traits** the subset keeps, and which closures
  and iterator adapters.
- **Edge-case semantics** both backends must share: integer overflow,
  evaluation order, stale handles.
- **Where game code lives in a project.** For M6 a game is a binary crate
  whose `main` calls `backstage_player::run(game)`. Whether it moves into a
  `code/` folder in the project directory, and how the editor shows a scene
  as code, is still open.
