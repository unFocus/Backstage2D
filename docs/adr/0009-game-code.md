# ADR 0009: Game code is a value-semantics subset of Rust

**Status:** Accepted for the direction (2026-11-05). The exact subset (which
generics, traits, closures, and library surface) is Proposed, and is fixed
when the checker is built. Replaces the options in
[scripting.md](../scripting.md) (Rhai, Luau, a custom language, WASM).

**Settled (2026-12-30):** no interpreter before 1.0
([addendum](#addendum-no-interpreter-before-10-2026-12-30)).

**Reopened (2026-12-27):** whether to build the interpreter at all, and
whether to hold people's games to the subset. Until that's decided, a
project's game code is regular Rust, compiled by rustc, in development too,
and nothing checks it against the subset. The first release asks people to
install Rust.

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

## Addendum: game code lives in the project (2026-12-27)
A project's code is in its folder, which is a Rust project: `my_game.bs2d/`
has the `Cargo.toml` and `Cargo.lock`, and the code is in `src/`. A project
stays one folder to copy, commit, or hand to a coding agent, and `cargo run`,
rust-analyzer, and agents work there as in any crate. (Changed 2026-12-28:
the addendum first put the manifest and the code in `scripts/`.) Rejected:
- **A crate beside the project,** which keeps build output out of the folder
  but makes a project two things to keep together.
- **A crate in `scripts/`,** which Save As could copy as one folder, but
  which `cargo` and agents have to be pointed at. The editor says `src` too,
  not "Scripts", so one thing has one name.

- **It's regular Rust.** No subset is imposed or checked: any Rust that
  compiles against the engine API is fine, crates from elsewhere included.
  The subset was an idea for the interpreter's sake and can come later if it
  proves worth having. Our own template games keep to it for now.
- **The files on disk are the truth.** Script edits aren't `Entry`s in the
  document log ([ADR 0004](0004-commands-and-document-authority.md)): other
  editors and agents change them too. So undoing in the document never
  touches a script, and crash recovery doesn't cover them.
- **Saving leaves them alone, and Save As copies the whole folder** of a
  project with code, except build output (`target/`), Git's data (`.git`),
  and what the save writes itself. Code can need any file there (a helper
  crate, data it includes), and a list of what to copy would leave some out
  without a word (decided 2026-12-28). The cost: stray files go along too,
  large ones and secrets included. Code is saved only to a new or empty
  folder, and nothing is saved over a project with code: cargo finds files by
  where they are, so what was there could become part of a trusted project.
- **The editor builds into a cache folder** outside the project, because
  Rust's build output can run to gigabytes.
  Running `cargo` by hand in the project still makes a `target/` there.
- **The game gets the edited project as a movie,** the temporary one Play
  already writes, so unsaved edits play. `cargo run` by hand plays the
  folder, as last saved (`backstage_player::run_folder`).
- **Play asks once per project folder** (decided 2026-12-28) before running
  `cargo` at all: building runs the project's build scripts, so building is
  running its code. The editor can't tell who wrote a project, so it asks
  about your own too. The answer is kept in the editor's configuration by
  the folder's full path, never in the project, which could vouch for
  itself. A moved project asks again; a Save As of a trusted one is trusted;
  code that changes in a trusted folder isn't asked about. Code that Add Game
  Code writes is trusted without asking. Neither that nor Save As trusts a
  folder with cargo's or rustup's settings somewhere above it (the user's own
  in cargo's home aside): they can name a compiler to run, and may have come
  with the project, so Play asks.
- **Published movies never contain the source.**
- **A published game is a folder: its program, and its movie beside it**
  (decided 2026-12-28), `game.bs2m`, which `run_folder` looks for before the
  project's folder. So a project's `main.rs` is the same for Play, `cargo run`,
  and Publish. Rejected for now: one file, with the movie appended to the
  program. macOS and Windows sign programs, and bytes added after signing
  break that, or have to go in before it. The single file stays under "Later"
  (PB-23). Also rejected: compiling the movie in, which would need a build
  script in people's projects. The program does hold the path of its project's
  folder, from the `CARGO_MANIFEST_DIR` in `main.rs`.
- **What a published game needs from a player's system** (decided 2026-12-29).
  On Windows, the Visual C++ runtime is left to the game maker's installer, as
  is usual there, and documented: Publish neither ships it nor links it in,
  which would make every game bigger. On Linux, Publish will build against an
  older glibc, with what that takes included in the editor's Flatpak.
- **Add Game Code pins the engine to the editor's own version** (decided
  2026-12-28), so the game reads the movies that editor writes. An editor
  built for other machines has its commit compiled in
  (`BACKSTAGE_ENGINE_REV`), and the starter's `Cargo.toml` names our GitHub
  repository at that commit. Any other editor names the checkout it was built
  from by path, so engine changes that aren't pushed work; such a project
  builds only on that machine, and its `Cargo.toml` says so. The starter's
  `Cargo.lock` begins as the engine's, so a game gets the versions of
  everything else that we test with. Publishing the crates, or vendoring them
  in the bundle, can still replace the git dependency.
- **The brick breaker sample is a complete project** (2026-12-29), with the
  only copy of its game code in its `src/`, so that people can copy it to
  start from. It names the engine by GitHub's `main`, and a `[patch]` in our
  `.cargo/config.toml` swaps in the checkout's crates. It's a workspace of its
  own (`[workspace]` in its `Cargo.toml`), or a copy inside another Rust
  project, this repository included, wouldn't build; so it isn't in ours. So the sample and the
  engine on `main` are always a pair that CI has tested together. A commit, as
  Add Game Code names, would have to be moved by hand after each engine change
  the sample needs, with no test failing until then. The cost: a copy first
  built long after it was made gets a newer engine than it was tested with, so
  a release's sample should name that release's tag.
  `games/brick_breaker`, which makes its art and holds its tests, depends on
  it. Rejected: a script that writes a standalone copy, since the folder in
  the repository would still not be one.
- **The editor writes a list of names, not Rust constants** (decided
  2026-12-28): `NAMES.md`, from the project as last saved. A generated module
  would catch a wrong name when compiling, but every rename in the editor
  would then break the build, and code would mix with files that aren't
  its author's. The guide for agents is written once, and is the user's
  from then on.
- **There's no code editor in ours** (decided 2026-12-28). The Library lists
  the files in `src/`, and one opens in the user's own code editor, chosen
  once and kept in the preferences. We had planned a small one, on
  GtkSourceView, for quick changes. Against it:
  - Whoever has game code has installed Rust, and most have an editor or a
    coding agent too. Ours would lack rust-analyzer, so it would be the worse
    place to write Rust, even for small changes.
  - Code open in two editors needs answers for unsaved text and for files that
    change underneath it, in Play, Save As, and closing. With none of ours, the
    files on disk are simply the truth: Play builds what was last saved in the
    code editor.
  - It's a native library more to package on three systems.

  The cost: changing one number means leaving the app, and someone without a
  code editor has to get one. If the first release's proof, or people starting
  out, get stuck on that, this is worth another look.
- **Opening code asks for the same trust as Play.** A code editor may run a
  project's code as soon as it opens a file of it: rust-analyzer runs build
  scripts, as a build does. Trusting the project gives the code editor the
  folder too, so it finds the whole crate. The other answer, only the file, is
  for reading code to decide, and holds until the editor quits. It's no
  guarantee, and the dialog says so: some code editors (Kate, for one) look for
  a `Cargo.toml` above the file by themselves.
- **The system's default app gets only kinds of files that are shown,** such
  as `.rs` and `.toml`: Windows and macOS would run some others.

## Addendum: no interpreter before 1.0 (2026-12-30)
Game code is compiled by rustc in development too. Play already runs cargo's
unoptimized dev build, and Publish a release build, so there's one meaning of
the language and nothing to keep in step with it.
- **What we give up:** hot reload that keeps a running game's state, and
  making games with code without installing Rust.
- **What would reopen it:** rebuilds too slow to work with. 0.1.0 times Play
  after a one-line change on each platform, and first tries less debug
  information and a faster linker.
- **The subset** doesn't need an interpreter. It could come as an optional
  check, and stays something only our template games keep to.
