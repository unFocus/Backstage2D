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

- [ ] **2. Make the editor and stage logic testable together.** A refactor
  with no behaviour change, so that step 3 tests the real thing.
  - The stage's document, `DocumentHost` (`backstage_stage/src/host.rs`), is
    pure, but its crate has no library, so the editor's tests can't use it.
    Move it to `backstage_protocol`, which already has the types it needs.
    That changes its licence from `GPL-3.0-only` to `MIT OR Apache-2.0`
    (ADR 0014), which Kevin agreed to on 2026-12-26.
  - Not a library in `backstage_stage`: the editor must never link `wgpu`
    (`dependency_boundaries.rs`). As a dev-dependency that would be allowed,
    but the editor's tests would then build the whole renderer.
  - Part of what protects the editor from stale messages is in
    `backstage_tools/src/app.rs`, not in `WorkingCopy`: events from an old
    session, or with no document open, are dropped (`AppMsg::Stage`), and
    opening a project while a `Load` is unanswered restarts the stage
    (`replace_copy`). `WorkingCopy::awaiting_load` is only a flag, so it
    can't tell which `Load` a `Loaded` answers.
  - Done: those decisions are in a type without GTK that `app.rs` uses, with
    unit tests, and the editor's tests can run a `DocumentHost`.

- [ ] **3. Crashes and restarts never lose an edit.** Needs step 2. The most
  valuable step: losing work is the costliest failure we have. Today it's
  tested by example only (`supervisor.rs`, `ui_smoke.rs`, `recovery.rs`).
  - A proptest over the real `WorkingCopy`, `Recovery`, `Document`, and
    `DocumentHost`, with queues of messages in memory between them. Steps:
    submit, undo, redo, a gesture's commit, `put_assets` then `AddAsset`,
    save, open another project, close the project, deliver a message, stage
    crash, editor crash, and a log whose last line is cut short. After a
    close, no document is open while the old stage's messages still arrive.
  - A crash can fall between any two of them, and what's in flight either
    arrives late or never does.
  - Done, whatever the order: once all is delivered, the editor and the stage
    have the same `seq` and hash; every entry the editor applied and logged
    survives its crash; every asset a recovered log names has its bytes; and
    nothing from an old stage or document reaches the new one.

- [ ] **4. More random edits, weekly.** The proptests in
  `backstage_edit/src/` (`document.rs`, `command.rs`, `region.rs`) set their
  case counts with `ProptestConfig::with_cases`, which overrides
  `PROPTEST_CASES`. Done: the weekly CI run does many more cases than a pull
  request does, step 3's test included, and a failure there prints what's
  needed to repeat it.

- [ ] **5. The frame ring is sound on ARM.**
  `backstage_protocol/src/frame_ring.rs`, a seqlock over shared memory.
  - `write` needs a release fence after it stores 0, and `read` an acquire
    fence before it loads the sequence again. Without them ARM may show a
    torn frame. At worst one preview frame is wrong; the document can't be.
  - Copying pixels another process may be writing is formally a data race, so
    they need relaxed atomic loads and stores. Copy whole words
    (`AtomicU64`, then any bytes left over), not bytes: LLVM generally
    doesn't vectorize atomics, so the word size is most of the speed. Measure
    4K frames before and after, and stop to discuss it if the cost shows.
  - Words must be aligned, and so must each slot's sequence number. That
    holds only while `stride * height` is a multiple of 8, which `FrameRing`
    never checks (wgpu's padded strides make it so today). Check it in
    `create` and `open`; one test uses a 4-byte frame.
  - Done: both fixes, the measurement in the pull request, and a small Loom
    test of the algorithm over an in-memory buffer. The existing stress test
    stays, but on x86 it can't be relied on to catch this.

- [ ] **6. No `unsafe` where there's none.** Only `backstage_protocol` and
  `backstage_uidriver` have any outside tests. Done: `#![forbid(unsafe_code)]`
  in every other crate, libraries and binaries, and the games. Put it in each
  `lib.rs` and `main.rs`, not under `[lints]` in `Cargo.toml`: that would
  cover the integration tests too, and `no_alloc.rs`, `supervisor.rs`, and
  `tests/common/mod.rs` in `backstage_tools` need `unsafe`.

- [ ] **7. Fuzz our own loaders**, if it stays cheap and steady (agreed
  2026-12-26). Movies play on the web, so a hostile file is a real case.
  Targets: movies (`backstage_core::movie`), the sounds they carry
  (`backstage_audio::decode`: WAV, Opus, and Vorbis), project files,
  `Entry::from_line`, and SVG import. Start with movies and sounds.
  - **Cheap:** one weekly Linux job, about 30 minutes for all targets
    together, and never on a pull request or in `scripts/check.sh`.
  - **Steady:** `cargo-fuzz` needs nightly Rust, so pin the version, and
    nothing else may depend on the job passing. Each crash it finds becomes
    an ordinary test with its input checked in, so the fix is guarded without
    the fuzzer.
  - Done: a target each, seeded from `samples/`, with no panic, hang, or
    memory use out of proportion to the file. If the job needs regular care
    without finding bugs, drop it and say so here.

- [ ] **8. Replays agree on every platform** (moved here from the roadmap's
  loose ends). `games/brick_breaker/tests/replay.rs` compares each replay's
  `state_hash`, but it also draws golden frames on lavapipe, so macOS and
  Windows CI skip all of it. Done: the `step` and `state_hash` expectations
  run without a GPU on every platform, macOS and Windows CI run them
  (`macos.yml`, `windows.yml`), and the frames are still drawn on lavapipe
  and local Metal. On `wasm32` too, if it can be done cheaply. A difference
  is a bug in the determinism rule; platform maths functions are the first
  suspects.

- [ ] **9. Try Kani on the integer maths.** `time.rs`, `rate.rs`, and
  `Accumulator` in `backstage_core`, and only those. Done: a decision, kept
  here. It stays, in the weekly run, only if it finds or proves something the
  proptests don't.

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
