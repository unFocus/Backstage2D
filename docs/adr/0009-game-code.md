# ADR 0009: Game code is a value-semantics subset of Rust

**Status:** Accepted for the direction (2026-11-05). The exact subset (which
generics, traits, closures, and library surface) is Proposed, and is fixed
when the checker is built. Replaces the options in
[scripting.md](../scripting.md) (Rhai, Luau, a custom language, WASM).

**Reopened (2026-12-27):** whether to build the interpreter at all. The
subset stands, and game code is compiled by rustc, in development too, until
that's decided. The first release asks people to install Rust.

## Context
Games need code, and [ADR 0008](0008-game-runtime.md) requires that code can
do anything the editor can author. The user expects most game code to be
written by LLMs. That changes what matters in a language:
- **Easy to check matters more than easy to write.** The stricter the
  language, the more of a model's mistakes fail to compile instead of
  shipping.
- **Local reasoning.** Aliasing bugs live between distant pieces of code,
  which is exactly what a model with a finite context, or a person debugging
  a softlock, handles worst. If a function doesn't take the world mutably, it
  provably can't change it.
- **Someone still reads it**, and designers or modders may tweak it.

The user's intuition: a variable is where its value lives. That is Rust's
ownership without its hard part (references with lifetimes). Hylo calls it
**mutable value semantics**: nothing is shared, so changing things is
harmless, and loops are as easy to reason about as pure functions.

## Decision

### Semantics
- **Values are owned.** Assignment moves, as in Rust. Copies are explicit
  (`.clone()`) and cheap: the prelude's containers are copy-on-write.
- **Borrows exist only as parameters.** `&T` reads, `&mut T` is *inout*: the
  callee may change the caller's value for the duration of the call. A
  reference is never stored in a field, returned, or kept in a local. So no
  lifetime annotation is ever needed.
- **No shared ownership or escape hatches:** no `Rc`, `RefCell`, `Cell`,
  `unsafe`, raw pointers, or threads.
- **Anything shared is reached through a handle.** The world owns instances;
  game code holds generational handles (ADR 0008) and asks the world when it
  needs the data. Game-defined collections use the prelude's handle arena.
- Ordinary Rust otherwise: structs, enums, `match`, `if let`, loops,
  iterators and closures (that don't capture references), `Option`,
  `Result`, `Vec`, maps, and strings. Generics and traits are a lighter
  subset, decided with the checker.

### Surface: valid Rust
Game code **is Rust source**, restricted by a checker. It compiles with rustc
as an ordinary crate plus the engine prelude. rustc, clippy, rust-analyzer,
and LLMs' Rust training all work on it unchanged.

### Two backends, one front end
```
source ──► parser (syn) ──► subset and ownership checker ──┬──► interpreter   (development: instant, hot reload)
                                                           └──► rustc         (release: a normal crate)
```
- **Everything before the fork is shared**, so the two modes see the same
  checked program.
- **The interpreter** runs in the player during development. Start with a
  tree-walking interpreter; move to bytecode only if profiling asks for it.
  Game logic is light; rendering, collision, and evaluation stay native.
- **Hot reload is easy here.** With no references, game state is plain data
  plus handles: there are no pointers to fix up when the code changes, and
  the state serializes (save, rewind, replay).
- **Release** compiles the same files natively. Flutter's Dart (a JIT with
  hot reload in development, ahead-of-time for release) is the precedent.

### Rules that keep the backends honest
- **The checker rejects anything rustc would.** Accepted code must always
  compile, so nobody sees rustc errors about code they didn't write. The
  classic case is two `&mut` into one collection
  (`swap_hp(&mut players[a], &mut players[b])`): the checker refuses it, or
  the prelude offers a get-two-mut helper. That's decided in the checker,
  never left to rustc.
- **The engine API is described once**, and both bindings (interpreter
  natives and Rust calls) are generated from that description.
- **Semantics for edge cases are written down once:** integer overflow,
  evaluation order, stale handles. Both backends implement that text.
- **Differential tests:** the same programs run through both backends, and
  the results are compared.

### Staging
1. **M6 (brick breaker):** the template's game code is a plain Rust crate in
   this style, against the engine API, run natively by the player. That
   proves the API and the style before any language work. A lint or a
   simple checker can enforce the subset early. *Done:*
   `backstage_script::subset` (syn, no types) refuses named lifetimes,
   `unsafe`, `static mut`, shared ownership (`Rc`, `Arc`, `RefCell`, `Cell`,
   …), raw pointers, and references stored in fields, returned, or kept in
   a `let`. The brick breaker's tests run it over the crate's `src/`.
   Loop and closure bindings of references are allowed as parameters (see
   scripting.md's open questions).
2. **The language track** (after M7, once `Cx` has settled; moved from
   "after M6" on 2026-12-01): parser, checker, and tree-walking
   interpreter, with hot reload in the player. The brick breaker's game code
   is the first test program, and its native build is the first differential
   test.

## Consequences
- `backstage_script` holds the checker and the interpreter. Game crates and
  the prelude depend on the engine API, never on the tools crate (the
  existing dependency rules apply).
- Shipping a native build needs the Rust toolchain. The interpreted path
  doesn't, so authors without Rust can still make and run games.
- Sandboxing comes from the interpreter (it only calls what the engine
  registers). Native builds are trusted code.
- The handler ideas in scripting.md (`on update`, `await` over time) become
  open questions for the engine API: what events and timers look like in
  plain Rust.
