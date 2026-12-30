# Verification plan

How we make Backstage2D's promises hard to break: edits are never lost, bad
files are refused, and the same input gives the same game everywhere. It
runs beside the [roadmap](roadmap.md), not in it: no milestone waits for a
step here. What tests exist today is in [testing.md](testing.md).

The question began as "what formal verification should we add?" The answer is
very little: a Loom test for the frame ring, and perhaps Kani on the time and
rate maths. Most of the value is in random tests over the real code.

**Choosing a tool.** Ask which bug it would catch that a proptest wouldn't,
and how much that bug would hurt. Test the real types, not a model of them,
which would drift from the code.

## How to work through this
- One step is one pull request, done in a fresh session: read `AGENTS.md`,
  this page, and the files the step names.
- Plan the step and get it approved before building, as for any other.
- Line numbers go stale, so steps name functions. Check that what a step
  says is still true first.
- Prove each new test catches its bug: break the code once and watch it fail.
- A bug a new test finds is fixed in the same pull request if it's small,
  else it goes under the roadmap's "Loose ends".
- Check the step off here in the same pull request, with its date and what
  was learned. Reorder or drop steps when that changes what's worth doing.

## Steps

- [x] **1. Times and rates stop at the ends of their range** (2026-12-26,
  [#68](https://github.com/unFocus/Backstage2D/pull/68)). A file could hold a
  rate that ran a clock backwards, or a time that overflowed while loading.
  Rates have a largest value, `Time` saturates, and proptests make the
  extremes likely (`time.rs`, `rate.rs`). Learned: every bug a file could
  trigger was in our own parsing and maths, not in a dependency. Saturating a
  value isn't enough: what's passed on has to stop too (found in review).

- [x] **2. The editor and stage logic can be tested together** (2026-12-26).
  A refactor with no behaviour change, so that step 3 tests the real thing.
  - The stage's document, `DocumentHost`, moved to `backstage_protocol`
    (`host.rs`), and so from `GPL-3.0-only` to `MIT OR Apache-2.0` (ADR 0014;
    Kevin agreed). It took over the stage's asset bytes too, or step 3 would
    have tested its own copy of the rule that they come before their entry.
  - Which of the stage's messages count, and when edits may be sent, moved
    from `app.rs` to `OpenDocument` (`backstage_tools/src/open_document.rs`).
    Its tests run both ends in memory.
  - Learned: `Load` can be sent twice to one stage (step 3's last point).

- [x] **3. Crashes and restarts never lose an edit** (2026-12-26).
  `backstage_tools/tests/crash.rs`: a proptest over the real `OpenDocument`,
  `WorkingCopy`, `Recovery`, and `DocumentHost`, with messages queued in
  memory between them. It edits, imports, saves, opens, and closes while
  stages and editors crash at any point. `PROPTEST_CASES` sets how many cases.
  - It checks that the editor has exactly the entries it accepted, before and
    after its own crash, with every asset's bytes; that once all is delivered
    the stage has the same document; and that nothing from an old stage or
    document gets through. It fails if some kind of crash never happened.
  - Four bugs, all fixed: a `Load` sent twice; a project opened after the
    stage gave up restarting got no stage; a log cut inside a non-ASCII
    character couldn't be restored at all; and restoring could lose or mix up
    an opened asset's bytes after a save that left it out.
  - Learned: reading the code for the test found all four before it ran. The
    test's first version hardly edited anything between crashes, which only
    counting what happened showed.
  - Not covered: "Two ways to lose an asset's bytes" in the loose ends.

- [x] **4. More random edits, weekly** (2026-12-26). The proptests in
  `backstage_edit/src/` follow `PROPTEST_CASES`, which `with_cases` alone
  ignores. Monday's Linux run (and any manual one) runs
  `scripts/check.sh random`: 20,000 cases of every proptest in the workspace,
  and 5,000 of step 3's. What a failure prints and how to repeat it is in
  [testing.md](testing.md#random-tests).
  - Its first runs failed four ways:
    - **Undo:** a batch that broke a reference partway and mended it was
      accepted, and couldn't be undone. No such batch was found in the editor.
      Undo and redo no longer refuse the states on the way (ADR 0004).
    - **Combining shapes:** a few in 100,000 were refused as wrong at every
      angle the art is turned to. Four more angles fixed the first one found
      and not the next; cutting the curves where they change their bend fixed
      both.
    - **SVG gradients:** the test asked for more than `f32` ends can hold when
      a matrix nearly flattens the art (about 1 case in 100,000). It now
      allows for their rounding.
    - **Collisions:** the tests discard enough inputs to reach proptest's limit
      at about 12,000 cases, so the long run raises it.
  - Learned: the check on combined shapes works, since the wrong ones were
    refused rather than used. A rarer shape may still be refused. The test
    counts that as a failure, so the weekly run would show it. And find out
    why a random case fails before fixing it: the first fix, more angles, only
    made the failure rarer.

- [x] **5. The frame ring is sound on ARM** (2026-12-26). The algorithm is now
  `backstage_protocol/src/seqlock.rs`, and `frame_ring.rs` keeps the mapping.
  - `write` has a release fence after it stores 0, and `read` an acquire fence
    before it loads the sequence again. Without them ARM could show a torn
    preview frame.
  - Pixels are copied as `AtomicU64` words, since a plain copy of memory
    another process is writing is a data race. The mapping is a `MmapRaw`, so
    no `&[u8]` is made over it.
  - `create` and `open` refuse a frame that isn't a multiple of 8 bytes, which
    would misalign the words and the later slots' sequence numbers.
  - `seqlock_loom.rs` runs the same source file with Loom's atomics, in about
    0.2 s. It fails if either fence is removed.
  - Cost of one 4K frame on an Apple M5 Max (median of 60, the same in dev and
    release builds): writing went from 0.46 to 0.62 ms, reading from 0.46 to
    0.74 ms. That needs `backstage_protocol` at `opt-level = 2` in dev builds
    (root `Cargo.toml`): unoptimized word copies took over 50 ms each way.
  - Learned: the stress test passed on the M5 with either fence missing, so only
    Loom catches this. And how the copy loop is written matters: copying each
    word through a slice (`copy_from_slice`) made optimized dev reads 5.6 ms;
    whole arrays (`as_chunks_mut`) don't.
  - Later (2026-12-27): on x86 the word copy is faster than the old one on a
    Ryzen 5700X and slower on a Core i7-8550U. Why, and what was tried:
    ADR 0002, "Faster frame copies".

- [x] **6. No `unsafe` where there's none** (2026-12-27). Every library and
  binary has `#![forbid(unsafe_code)]`, the games included, except
  `backstage_protocol` and `backstage_uidriver`, which map shared memory.
  - `backstage_share`, which calls Vulkan, and `backstage_show`, which gives
    GTK a texture from another process, joined them on 2026-12-30.
  - It's in each `lib.rs` and `main.rs`, not under `[lints]` in `Cargo.toml`:
    that would cover the integration tests too, and `no_alloc.rs`,
    `supervisor.rs`, and `tests/common/mod.rs` in `backstage_tools` need
    `unsafe`.
  - `dependency_boundaries.rs` fails if a crate leaves it out, so a new crate
    or game can't forget it.
  - Learned: no code had to change. The `unsafe impl`s that `bytemuck`'s
    derives write in the renderer don't count: the compiler doesn't report
    this lint in code from another crate's macro.

- [x] **7. Fuzz our own loaders** (2026-12-27). `scripts/fuzz.sh`, and
  `.github/workflows/fuzz.yml` on Mondays: movies, the text inside them, sounds,
  project files, document logs, and SVG import, 5 minutes each. How to use it is
  in [testing.md](testing.md#fuzzing).
  - **Steady:** without a sanitizer (the loaders are safe Rust) it builds on
    stable Rust, so there's no nightly to pin. Nothing depends on it. If it needs
    regular care without finding bugs, drop it and say so here.
  - What it and reading the code for it found:
    - **Movies:** a 24-byte one could reserve 256 MiB. Fixed.
    - **Sounds:** 5 KB of Opus could decode to 88 MB, with no limit on more.
      A project's sounds now share an allowance (ADR 0012).
    - **Vorbis:** Symphonia panics on damaged files, in at least three places.
      Caught, except on the web ("Loose ends").
    - **SVG:** an arc with a radius past an `f32`'s range took all the memory.
      A path closed tens of thousands of times in a row overflowed the stack.
      Such files are refused. It also caught a panic in the first version of
      that check.
    - **In review, not by fuzzing:** Vorbis headers that take gigabytes, more
      Opus than `wasm32` can hold, SVG radii in `em` or enlarged by usvg, a second
      attribute named `d`, and an SVGZ file with no limit. Fixed, and their files
      are now seeds.
    - Movie text, project files, and document logs: nothing in 20 minutes each.
  - Learned: a checksum hides what's behind it, so targets for the inside of a
    movie and an Ogg page have to make it right. Planting a panic behind each
    showed that they get there. Both memory problems of our own were found by
    reading, while planning what a target should check. And 20 quiet minutes don't
    mean a limit holds: ask what the dependency does with the value checked, and
    measure a file made to get past it.

- [x] **8. Replays agree on every platform** (2026-12-27). What happens in
  the brick breaker's replays (`tests/replay.rs`) no longer needs a GPU, so
  macOS and Windows CI run it, and `scripts/check.sh test` runs it on
  `wasm32` too. The golden frames are in `tests/replay_frames.rs`, still for
  lavapipe and local Metal.
  - Each expectation also has the hash every 500 ticks, so a platform that
    can't be debugged here says where it first went differently.
  - On `wasm32` it's the ordinary test binary, run in Node by
    `scripts/wasm-test-runner.mjs` without the `wasm-bindgen` CLI: about a
    minute to build from nothing and seconds to run. A panic's message is
    lost there; the stack names the test.
  - One clock tick made a flick longer, on one target only, failed there and
    nowhere else.
  - Learned: `wasm32` agreed with Linux the first time. `step` calls no
    platform maths function: every `sin`, `tan`, and `powf` is in drawing,
    art, or sound.

- [x] **9. Try Kani on the integer maths** (2026-12-27). It stays, in the
  weekly run: `scripts/kani.sh`, seven proofs in `time.rs` and `rate.rs`, about
  a minute. What they cover, and what to do when one fails, is in
  [testing.md](testing.md#proofs).
  - **It found a bug:** a project file with a time grid of 0 loaded, and
    snapping to it divided by zero. The proptest started at 1. A grid of 0 now
    leaves times alone.
  - **It proved** for every input what the proptests sample: `Time` stops at the
    ends of its range, and `Accumulator::scale` never panics, even on a damaged
    accumulator, never carries a whole flick, and never runs time backwards.
  - **Too much for it:** `Rate::new` (the loop in `gcd`), that snapping lands
    within half a tick, and that `scale` is exact (not done in 10 minutes with
    either of two solvers). Those stay with the proptests.
  - Learned: asking for every input makes you write down which ones you leave
    out. The bug was in the one the proptest had left out without saying why.

## Not planned
- **Miri across the workspace:** the crates it could run have no `unsafe`.
- **Kani on commands or `Project`:** maps, strings, and floats are too much
  for it. More random edits (step 4) are the better use of the time.
- **TLA+ or Stateright models of the editor and stage:** a separate model
  drifts from the code. Step 3 tests the code itself.
- **`no-panic` on the audio callback:** it depends on what the optimizer
  removes, so unrelated changes break it.
- **Proofs about the game-code subset or the runtime graph** (ADRs 0009 and
  0013): differential tests first, once both sides exist.
