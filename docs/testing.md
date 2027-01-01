# Testing

Run everything with:

```sh
scripts/check.sh
```

It runs `cargo fmt --check`, clippy with `-D warnings` (native, plus
`--target wasm32-unknown-unknown` over the runtime crates, `backstage_web`, and
`brick_breaker` whenever the target is installed — required in CI), `cargo test
--workspace`, the replays and the sound limits on `wasm32` (when that target and Node are
installed; also required in CI), and the headless smoke tests (the editor, the player, and
`brick_breaker`).
It takes about 1.5 minutes on the dev host with a warm build cache. On Linux, tests need **no GPU and no display**:
- Rendering uses wgpu's software fallback adapter (Mesa **lavapipe**):
  `BACKSTAGE_WGPU_FALLBACK=1` for processes (the stage, the player), and
  `HeadlessGpu::software` in tests. In-process GPU tests share one device a
  process and take turns on it (`backstage_render::golden::gpu()`, a mutex):
  each making its own device in parallel crashed lavapipe now and then in CI.
  Tests never `set_var` the environment, which races C code reading it.
- The UI runs inside a **headless `cage`** Wayland compositor.
- **Real input** comes from `backstage_uidriver`, a test-only Wayland
  client. It drives cage's virtual pointer and keyboard
  (`zwlr_virtual_pointer_v1`, `zwp_virtual_keyboard_v1`) and captures the
  screen (`zwlr_screencopy_v1`). GTK sees real input, so the path from a
  press to a `Pointer` message is covered too. See "Headless sessions"
  below.

On **macOS** (local Apple hardware), `BACKSTAGE_WGPU_FALLBACK=1` is ignored because Metal has no software adapter, so GPU tests run against the real Metal adapter. Golden tests still render every frame and diff every pixel against the lavapipe reference using a loose `0.1%` budget (`golden::max_bad_pixels`), while tight `MAX_BAD_PIXELS` checks and `BACKSTAGE_BLESS=1` remain Linux/lavapipe-only; `scripts/check.sh` skips the `cage` UI smoke tests on non-Linux hosts.

## Tiers
Each tier says where its tests live and what kind of thing they check. The
tests' names say what each one checks, and the specs' "Verifies" columns
link requirements to tests. Put a new test in the tier that matches what it
checks.

| Tier | Where | What it covers |
|---|---|---|
| Unit | `#[cfg(test)]` in each crate | Pure logic, without processes or a display. **Core:** time, IDs, validation (one test per error), project and movie I/O and every refusal, a save cut off at every step, easing, blending and the mixer, the world, clocks and rates (exact over long runs), `step` and the director, `Game`/`Cx`, script overrides and interpolation, collision (with proptests against tunnelling), input, lighting data, sounds and songs, and the checked-in samples. **Edit:** commands (each undo and redo; a proptest of random edit sequences that must stay valid, undo exactly, and publish), the document log, on-stage edits, path points. **Render:** tessellation, paints, hit testing, relief bakes, text layout. **Protocol:** round trips (proptest), garbage never panicking, the stage link's token, platform folders, runtime-file cleanup, the frame ring's seqlock, the stage's document (`DocumentHost`: loads, commits, rejections, asset bytes). **Stage:** handles, the Points tool, the pen, the editor's view of a scene, the transport's clock. **Tools:** each panel's pure model and edit helpers (`None` for no-op edits), the `WorkingCopy` and recovery, `OpenDocument` (which stage messages count and when edits may be sent, also run in memory against a real `DocumentHost`, through a stage crash), picking and marquees, Play and Publish for Web, argument parsing, menu layout on each platform. **Player:** `--record`/`--replay`, window-to-stage mapping, touch, web key filtering |
| Integration | `crates/backstage_stage/tests/`, `crates/backstage_tools/tests/supervisor.rs`, `crates/backstage_tools/tests/player.rs`, `crates/backstage_tools/tests/game_build.rs` | The real stage binary over the real protocol: handshake and tokens, frames, pointer, picking, handles, snapping, cursors, marquees, drags committed by the stage, the light tool placing a light, the drawing tools and modes, the pen's path from its first press to its one entry, the Points tool's drags, clicks, and buttons, the document (`Load`, replay and its hash, `PutAssets`), and the transport. The real `Supervisor` spawning, killing, restarting, and cleaning up stages, and M2's acceptance test: edits survive a stage kill, replay into an identical document, and keep their undo history. Play's `Player` with stand-in player scripts, and its builds of game code: the real cargo on a tiny program, on what Add Game Code writes, an optimized build to publish, a compile error, and a build stopped with its processes |
| Shared textures | `crates/backstage_share/tests/share.rs` (Linux), `share_windows.rs`, and `iosurface.rs` / `mach_ports.rs` unit tests (macOS), plus `share` tests in `stage_protocol.rs`, in `supervisor.rs`, and on Linux in `ui_smoke.rs` | What one device draws, another reads from the descriptor/handle/Mach port alone, on lavapipe, in every layout it can share, on WARP, and on Metal/IOSurface; the pixels outlive the texture, and announced textures survive a burst of resizes. In the real stage: shared frames equal the ring's, a texture in use is left alone, and a stage that can't share copies and says why. On macOS, unit tests check that a refused or lost Mach port still leaves a working stage, and that another process can't open a surface by its ID (it can open a global one). The editor's supervisor gives textures back (on Windows, once GTK has read them), and goes over to copying when told to; the real editor shows shared frames when GTK draws with OpenGL, and copies them when it draws with Cairo, as in the other smoke tests. lavapipe needs `/dev/udmabuf` for this; without it the tests are skipped, except in CI, which passes it to the container. CI on Windows has no Vulkan, so GTK drawing with it is only checked by hand, in the real editor. To check a real GPU: `cargo test -p backstage_share -- --ignored --nocapture` |
| Crashes | `crates/backstage_tools/tests/crash.rs` | A proptest of the editor's and the stage's real documents, in memory: edits, imports, saves, opening, and closing, with stage and editor crashes between any two messages. No accepted edit or asset is lost, both ends agree once all is delivered, and nothing from an old stage or document gets through. See [Random tests](#random-tests) for running more cases |
| Game | `games/brick_breaker/tests/`, `src/project.rs` | The brick breaker through `step` with scripted input: serving, the paddle, bounces, brick kinds, hit-stops, levels, Over, sounds on the right ticks, the backdrop and brick art (seeded the same every time; shards inside each brick's footprint), and the project matching `samples/brick_breaker.bs2d/`. `tests/subset.rs` runs the subset lint (`backstage_script`) over `src/` and the game's code, in the sample's `src/`. `games/starter/tests/`: the code and guide that Add Game Code leaves; every example in the guide is compiled and run, and it names every method of `Cx` |
| Audio | `crates/backstage_audio/` (unit tests and `tests/`) | Decoding WAV, Opus (exact frame counts, pre-skip trimmed), and Vorbis, and damaged files never panicking; RFC 8251's Opus conformance vectors (ignored; CI fetches them into `OPUS_TESTVECTORS_DIR`); synths and songs against their formulas; the mixer offline (`tests/mixer.rs`: clocks changing speed and pitch, songs keeping pitch); the feed from `step`; the device adapter's resampling; and `tests/no_alloc.rs`, a counting allocator proving the mixer never allocates |
| Regression: golden audio | `crates/backstage_audio/tests/golden.rs`, `tests/golden/scene.wav`, `song.wav` | Scripted games rendered offline through `step`, the feed, and the mixer; each sample within 2/1000 |
| SVG import | `crates/backstage_svg/tests/` (`import.rs`, `render.rs`; fixtures in `tests/fixtures/`) | Each fixture's tree, styles, transforms, and gradients, and every dropped feature counted. Every fixture drawn by our renderer and by resvg must match (`BACKSTAGE_SVG_KEEP=1` keeps both images in `target/golden-failures/`); the artist-style `brick.svg` has a golden (`tests/golden/brick.png`) |
| Regression: golden images | `crates/backstage_render/tests/golden.rs`, `tests/golden/*.png` | The sample project on lavapipe at fixed times, the editor's overlays (outlines, selection, handles, marquee, grid, light markers, a path's points, zoomed in), text, lighting, glass, the editor's views and preview light, and `samples/remade.bs2d`, art made in the editor |
| Regression: project format | `samples/bounce.bs2d/` + `sample_matches_checked_in_files` in `backstage_core`; `samples/compat/` | The on-disk project format, byte for byte. `samples/compat/bounce-v1.bs2d` and `.bs2m` are the sample in format 1 (before the director): both must keep loading as today's sample |
| Regression: movie format | `crates/backstage_core/src/snapshots/` (insta) + `samples/bounce.bs2m` + `samples/compat/bounce-movie-v1.bs2m` | The movie header, payload text, and asset section (ADR 0007), and the checked-in sample movie, which every build must read (compared by decoded payload, not bytes). The version 1 container (before asset files) must keep loading |
| Regression: wire format | `crates/backstage_protocol/src/snapshots/` (insta) | Byte encoding of every protocol message |
| Proofs | `mod proofs` in `backstage_core`'s `time.rs` and `rate.rs` | The time and rate maths for every input, by Kani, weekly. See [Proofs](#proofs) |
| Concurrency | `crates/backstage_protocol/src/seqlock_loom.rs` | The frame ring's seqlock, the real source file run under [Loom](https://docs.rs/loom) with its atomics in place of std's: a frame overwritten while it's read is never accepted torn, in the thread orders and stale reads Loom explores. Needs no `--cfg loom`. The stress test in `frame_ring.rs` runs the real ring, but still passed on an Apple M5 Max with either fence missing |
| Regression: architecture | `crates/backstage_tools/tests/dependency_boundaries.rs` | The crate rules in AGENTS.md: runtime crates never link GTK/Relm4; the tools crate never links wgpu, lyon, the renderer, or the VM; core stays free of GPU/GUI crates; only the player and the stage link audio; nothing ships the UI test driver; nothing depends on a game, and a game ships neither the editor, the driver, nor the subset lint; only the stage links `backstage_share`, and only the editor `backstage_show`; every crate but four forbids `unsafe`. Also that the weekly run covers every random test |
| Regression: docs | `crates/backstage_core/tests/spec_references.rs` | Spec requirement rows use a known status, and every name in backticks in a Verifies cell still exists in the repo |
| Regression: replays | `games/brick_breaker/tests/replay.rs`, `tests/replays/*.ron` and `*.expect.ron` | Recorded input logs played through `step` from the game's start, each matching its expectation: the tick count, every scene change with its tick, the score, lives, outcome, and `state_hash` of the world and game every 500 ticks and at the end. `clear` (the autopilot clearing all three levels, about 9,400 ticks) and `lose` (every ball lost). Each checked-in log has a test, and a log played twice gives the same hash every tick. Needs no GPU: it runs on Linux, macOS, Windows, and `wasm32` (in Node), which must all agree |
| Regression: memory | `crates/backstage_core/tests/movie_memory.rs` | A tiny movie with a false length doesn't make the reader reserve 256 MiB (an allocator that records the largest request) |
| Regression: sound limits | `crates/backstage_audio/tests/limits.rs` | Small files that would take gigabytes are refused. Also runs on `wasm32` (in Node), where memory is 32-bit |
| Regression: replay frames | `games/brick_breaker/tests/replay_frames.rs`, `tests/golden/*.png` | Golden frames on lavapipe along the way through the same replays, and the bricks up close |
| Game smoke | `games/brick_breaker/tests/smoke.rs` (ignored by default) | The brick breaker binary runs 30 frames in headless cage |
| Published game smoke | `games/starter/tests/smoke.rs` (ignored by default) | The starter's program, copied to a folder with a `game.bs2m`, plays it for 30 frames in headless cage, and plays nothing without one |
| Sample smoke | `crates/backstage_tools/tests/smoke.rs` (ignored by default) | A copy of the brick breaker sample outside the repository, inside another Rust workspace, is built (with this checkout's engine) and published, and plays for 30 frames in headless cage with the copy gone |
| Player smoke | `crates/backstage_player/tests/player_smoke.rs` (ignored by default) | The player opens a Wayland window in headless cage and plays `samples/bounce.bs2m` for 30 frames |
| UI smoke | `crates/backstage_tools/tests/ui_smoke.rs` (ignored by default) | The real editor in headless cage under `backstage_uidriver`, driven by `src/smoke.rs` through the user's paths: real clicks, a marquee, and a drag on the stage; the timeline, outliner, and Library; a stage kill and replay; Save and Undo. Screenshots go to `target/tmp/ui-*-shots/`. More modes, by `BACKSTAGE_SMOKE`: `restore` (the first run exits like a crash; this one restores its unsaved undo with its history), `files` (Ctrl+N, Ctrl+W, open again), `welcome` (no project given: the welcome screen, then its Open Sample clicked, and Enter on it after Close), `play` (Ctrl+Enter starts the real player; playing again replaces it; run again on a project with a tiny game of its own, which is built first), `build` (a slow build stopped from its strip, then one that fails, its errors copied from their window and the first one's place clicked), `publish` (a project with a tiny game published, then run from another folder with the project gone), `norust` (the same project where there's no cargo), `editcode` (a code file opened from the Library, in a stand-in code editor), `import` (`brick.svg`, then a stage kill replaying the import with its bytes), and `fields` (the wheel over a Properties number, Enter and Escape leaving a field, cut and paste inside one, Grid Paint's tags typed and a cell clicked straight after, and Ctrl+S saving one still being typed in, also while the stage restarts). Each session runs isolated from any session D-Bus and with its own `XDG_RUNTIME_DIR`, so the modes run in parallel without handing over to one another or touching the desktop |
| Experiment | `crates/backstage_render/examples/lit_vectors/` (`test = true` in its `[[example]]`) | The lit vectors experiment (ADR 0010's findings), run by `cargo test --workspace`, comparing pixels on lavapipe without goldens. Deleted with the example |
| Web smoke | `scripts/web-smoke.mjs` (CI's Web workflow) | The web bundles in headless Chrome, with software WebGPU (SwiftShader): no page error or panic, no error card, and a page that isn't one flat colour; the sample movie must also move. Screenshots go to `target/web-smoke/`. Chrome only: Firefox and Safari have their own WebGPU, and are checked by hand |
| Probe | `latency_probe` in `stage_protocol.rs` (ignored) | Pointer → published frame latency on a paused stage (prints numbers, asserts nothing) |

What to add next, and which formal methods we passed over and why, is in the
[verification plan](verification.md).

## Updating reference data
- **Golden images:** when a rendering change is intended, look at the
  failure output in `target/golden-failures/` (`*.actual.png`,
  `*.diff.png`, with magenta marking bad pixels), then re-bless:
  ```sh
  BACKSTAGE_BLESS=1 cargo test -p backstage_render --test golden
  BACKSTAGE_BLESS=1 cargo test -p backstage_svg --test render brick_golden
  ```
  At most 16 pixels may differ by more than 2 per channel. The budget is
  small on purpose: a 1 px line moving changes only about 100 pixels.
  Goldens are tied to lavapipe, so after a Mesa upgrade, review the diffs
  and re-bless.
- **Golden audio:** when a mixer change is intended, re-bless and listen to
  `crates/backstage_audio/tests/golden/scene.wav` and `song.wav` (or look
  at them:
  `ffmpeg -i scene.wav -filter_complex showwavespic=s=1600x300 -frames:v 1 wave.png`):
  ```sh
  BACKSTAGE_BLESS=1 cargo test -p backstage_audio --test golden
  ```
  To hear a project's sounds one by one (synths baked, files decoded,
  songs played once):
  `cargo run -p backstage_audio --example bake -- samples/brick_breaker.bs2d <folder>`.
- **Replays:** when a game change is meant to change how a replay goes,
  look at the frames (`target/golden-failures/` on a mismatch), then
  re-bless the expectations (on any platform) and the frames (on Linux only,
  with lavapipe):
  ```sh
  BACKSTAGE_BLESS=1 cargo test -p brick_breaker --test replay --test replay_frames
  ```
  If a replay differs on one platform only, never bless it: that's a bug in
  `step`'s determinism (a platform maths function, `usize`, or the order of
  a hash map are the first suspects).
  The inputs in `tests/replays/*.ron` stay as recorded. If a replay no
  longer does what its name says, record it again
  (`cargo run -p brick_breaker -- --record <file>`) or rerun the autopilot
  (`cargo run -p brick_breaker --example autopilot -- clear <file>`).
- **Project format (sample project):** `samples/bounce.bs2d/` is
  `backstage_core::sample::bounce()` saved to disk. When a format change is
  intended, re-bless it and review the diff of the `.ron` files:
  ```sh
  BACKSTAGE_BLESS=1 cargo test -p backstage_core sample_matches
  ```
  A format change that breaks old files also needs a `FORMAT_VERSION` bump.
- **Movie format:** the same bless also rewrites `samples/bounce.bs2m`.
  Review the insta snapshot of the header and payload text
  (`cargo insta review`) before accepting it. A change that old readers
  can't handle bumps `MOVIE_VERSION`, and the old sample movie must still
  load: keep a copy of it as a fixture rather than only re-blessing.
- **Wire-format snapshot:** a diff here means old and new processes can no
  longer talk. Bump `PROTOCOL_VERSION`, then accept the new snapshot:
  ```sh
  INSTA_UPDATE=always cargo test -p backstage_protocol wire_format
  ```
  `cargo install cargo-insta` adds an interactive `cargo insta review`.

## Useful single runs
```sh
cargo test -p backstage_protocol                     # fast, pure
cargo test -p backstage_stage                        # real stage process
cargo test -p backstage_tools --test ui_smoke -- --ignored
cargo test -p backstage_player --test player_smoke -- --ignored
cargo test -p backstage_stage --test stage_protocol -- --ignored --nocapture latency
cargo run --release -p backstage_core --example world_bench -- 500   # evaluate over ~1,500 instances
```
The latency probe uses the real GPU unless `BACKSTAGE_WGPU_FALLBACK=1` is
set.

A paused stage only draws when something changes. A stage test that waits
for a frame has to change something first. The `transport`/`show` helpers
end with a pointer `Leave` for that reason.

## Headless sessions
`backstage_uidriver` runs an app in a headless compositor and feeds it
commands. That's how to look at interactive states (hover, selection,
drags) without touching the desktop:
```sh
cargo build -p backstage_tools -p backstage_stage -p backstage_uidriver
cat > /tmp/s.txt <<'END'
wait 3000                 # let the editor start
move 625 510              # output pixels; the output is 1280 × 720
shot /tmp/hover.png
click 750 259 shift       # also: ctrl, alt
shot /tmp/clicked.png
END
env -u WAYLAND_DISPLAY WLR_BACKENDS=headless WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 \
  GSK_RENDERER=cairo BACKSTAGE_WGPU_FALLBACK=1 XDG_STATE_HOME=/tmp/s-state \
  cage -- target/debug/backstage_uidriver --script /tmp/s.txt -- target/debug/backstage_tools
```
- **Commands:** `move X Y`, `down`, `up`, `scroll N` (wheel notches,
  positive down), `click X Y [shift] [ctrl] [alt]`, `rightclick` (the same, secondary button),
  `key NAME down|up` (shift, ctrl, alt, escape, enter, delete, the arrows,
  tab, backspace, space, apostrophe, equal, minus, bracketleft, bracketright, f2, f8, f10, f12, a letter, or a digit), `type TEXT` (the
  rest of the line, into whatever has the focus), `shot PATH`, and
  `wait MS`. A drag and drop (the Library onto the stage) needs a `wait 100`
  between its moves: GTK starts one a moment after the pointer has moved.
- **From the app:** without `--script`, the app gets a socket in
  `BACKSTAGE_UI_DRIVER` and sends the same commands itself. The smoke test
  does this. It finds its targets from `ToTools::Framing`, which tells the
  editor where the stage sits, and after entering a composition waits for
  the framing that answers the fit (by its zoom id) before clicking.
- **File dialogs** work too: `GDK_DEBUG=no-portals` with
  `dbus-run-session` before `cage` keeps them (and the editor's
  single-instance check) out of your desktop, and typing a full path picks
  the file. Add `GIO_USE_VFS=local` and a scratch `XDG_DATA_HOME`, or the
  private bus starts GVFS helpers that outlive the session.
- **Recovery directories:** a session killed when the script ends leaves
  its autosave behind, and the next editor offers to restore it. Point
  `XDG_STATE_HOME` at a scratch folder, as above, so that stays out of
  your real one.
- **Xwayland noise:** cage starts Xwayland, which prints xkbcomp warnings
  about the virtual keyboard's keymap. They're harmless.

## Requirements
- Mesa lavapipe (`lvp_icd`). It ships with the system Mesa on Bazzite.
- `cage` for the UI smoke test (system package on Bazzite, and in CI's
  Fedora image). The test skips itself if `cage` is missing. The UI driver
  needs no system libraries: its Wayland client is pure Rust.
- GTK 4 dev files, as described in [dev-setup.md](dev-setup.md).
- A C compiler, and the ALSA dev files for cpal ([dev-setup.md](dev-setup.md)).
- No audio device: `scripts/check.sh` and the smoke tests set
  `BACKSTAGE_AUDIO=off`, so nothing plays through the speakers. The mixer is
  tested offline.

## Random tests
The proptests make new random inputs every run. An ordinary run is short: 256
cases each, or fewer for slow ones. On Mondays CI runs many more, 20,000 of
each and 5,000 of the crash test. The same by hand:

```sh
scripts/check.sh random                                             # about 10 minutes
RANDOM_CASES=2000 RANDOM_CRASH_CASES=500 scripts/check.sh random    # a shorter one
PROPTEST_CASES=5000 cargo test -p backstage_edit --lib areas_add_up # one test
```

- **To repeat a failure from CI:** the log has a line starting `cc`, under
  "proptest: If this test was run on a CI system", and the smallest input that
  still fails, under "minimal failing input". Add the `cc` line to the file the
  log names (make it if need be), and run that test: the cases in the file go
  first. Commit the line with the fix.
- **A new random test** that needs its own number of cases takes it as
  `ProptestConfig::with_cases(cases(64))`, with `cases` from
  `backstage_edit::test_util`: a bare number ignores `PROPTEST_CASES`. One in a
  crate's `tests/` folder also goes in `check.sh`'s `random` part.
  `dependency_boundaries.rs` checks both.
- A test that discards inputs (`prop_assume!`) fails with "Too many global
  rejects" when it runs very many cases. `check.sh random` raises that limit;
  by hand, set `PROPTEST_MAX_GLOBAL_REJECTS`.

## Proofs
[Kani](https://model-checking.github.io/kani/) checks a function for every
input at once, where a proptest samples them. It covers the integer maths in
`time.rs` and `rate.rs`: sums and products stop at the ends of the range, no
ratio, grid, or saved accumulator makes it panic, what a clock carries stays
under a flick, and forward time never runs backwards. CI runs it on Mondays; it
isn't part of `scripts/check.sh`. By hand, about a minute:

```sh
scripts/kani.sh --install                            # once: installs Kani, then proves
scripts/kani.sh                                      # every proof
scripts/kani.sh --harness products_stop_at_the_ends  # one
```

- **When one fails**, the log names the check and its line. Add
  `-Z concrete-playback --concrete-playback=print` to get the input as a test.
- **A proof that takes minutes** is usually dividing by, or multiplying, two
  unknown numbers. Leave it to a proptest: each has five minutes, then fails.
- **To move to a new Kani**, change `version` in `scripts/kani.sh`.

## Fuzzing
[cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) feeds our loaders changed
copies of real files, keeping the ones that reach new code. It looks for panics,
hangs (over 10 s), and memory (over 2 GB) from files of at most 64 KiB. CI runs
it on Mondays for about 30 minutes; it isn't part of `scripts/check.sh`, and
nothing depends on it. It runs on stable Rust. By hand:

```sh
cargo install --locked cargo-fuzz@0.13.2   # once
scripts/fuzz.sh                            # every target, 5 minutes each
scripts/fuzz.sh sound 60                   # one target, 60 seconds
```

| Target | What it loads | What else it checks |
|---|---|---|
| `movie` | A `.bs2m` file | |
| `movie_project` | A movie's text and asset section, in a container that's always right (a changed file rarely has the right checksum) | One that loads can be published again |
| `sound` | A WAV or Ogg file, then again with its Ogg checksums made right | It stays within the memory it was given |
| `project` | A project folder's files | One that loads saves and loads the same |
| `entry` | A document log | Edits keep the project valid, and undo exactly |
| `svg` | An SVG import | |

The targets are in `fuzz/`, and `svg` in `crates/backstage_svg/fuzz/`, since
linking the import makes it GPL. Both are outside the workspace. The seeds are
made from `samples/`, the test fixtures, and the hostile sounds in
`backstage_audio/tests/common/ogg.rs` by `fuzz/src/seeds.rs`. Integer
overflow is a failure in our crates but not in dependencies, where shipped builds
wrap it.

When it finds something:
1. The input is in `target/fuzz/failures/<target>/`, or in the CI run's
   `fuzz-failures` artifact. Repeat it by passing it to the target:
   `target/fuzz/build/<host>/release/<target> <input>`. (On Bazzite, with
   `LD_LIBRARY_PATH=/home/linuxbrew/.linuxbrew/opt/llvm/lib`.)
2. Make it an ordinary test that loads the input, from the crate's
   `tests/fixtures/fuzz/`. An Ogg file needs its checksums made right first, as
   `repair` in `fuzz_targets/sound.rs` does.
3. Fix it. If it's in a dependency and can't be contained, add it to the
   roadmap's "Loose ends".

Panics in Symphonia's Vorbis code are known and caught, so `sound` lets those
pass (`CAUGHT` in the target).

## CI
Five workflows:
- **`ci.yml`, `scripts/check.sh` (`fedora:45` container, `.github/ci-container/`):**
  runs on every push to `main`, on pull requests, weekly on Mondays, and on
  demand. It matches the primary dev host's GTK 4, `cage`, and Mesa lavapipe, so
  golden images rendered on lavapipe match. `Linux: container` resolves a
  prebuilt image in GHCR (`ghcr.io/<owner>/backstage2d/ci:fedora45-<hash>`,
  hashed over `.github/ci-container/{Dockerfile,install.sh}` and
  `rust-toolchain.toml`), building and pushing it only when those inputs change
  or on the weekly refresh (make the GHCR package public once in GitHub's
  Package settings if external unauthenticated pulls are wanted; CI authenticates
  with `GITHUB_TOKEN`, and runs without GHCR write access — fork PRs, or an
  organization with package creation disabled — fall back to `:fedora45` or bare
  `fedora:45` plus `install.sh --ensure`). When the dev host moves
  to a new Fedora, bump `FROM fedora:<N>` in `.github/ci-container/Dockerfile`
  along with `AGENTS.md` and this file (`ci.yml` derives its `rust-cache` key
  from `Dockerfile` automatically, and `dependency_boundaries.rs` checks that
  all three match). The workflow is named Linux, and `check.sh`'s three parts
  run as parallel jobs (`Linux: lint`, `Linux: test`, `Linux: smoke`), each with
  its own build cache, and the Opus conformance vectors run in the `test` job. The weekly run and
  manual ones also run `scripts/check.sh random` there (see
  [Random tests](#random-tests)), and prove the time and rate maths in a job of
  their own on `ubuntu-latest` (`Linux: proofs`; see [Proofs](#proofs)).
  Changes to Markdown or `docs/` alone skip it, except `docs/specs/`
  (`spec_references.rs` checks it against the code) and `AGENTS.md`,
  `docs/dev-setup.md`, and `docs/testing.md` (`dependency_boundaries.rs` checks
  their version pins; `LICENSE`, which isn't Markdown, still runs it too). If CI
  ever becomes a required check, a skipped run
  never reports, so docs-only pull requests would need a stand-in job that
  passes.
- **`macos.yml` (`macos-15`):** installs `gtk4` and `pkgconf` via
  Homebrew, then runs a unified `--workspace` build, all non-GPU test targets
  (checked against `tests/*.rs` by `dependency_boundaries.rs`), and
  `cargo clippy --workspace --all-targets --locked`, even when a test fails.
  It is one job (`macOS: test and lint`), because GitHub is often short of
  macOS runners and two parallel jobs often got only one. Linux checks the
  formatting.
  Hosted macOS VMs have no Metal GPU, so the GPU, stage, and golden tests need
  `scripts/check.sh` on Mac hardware.
- **`windows.yml` (`windows-2025`):** `Windows: GTK 4 cache` checks the cached
  `gvsbuild` GTK 4 prefix (building it once — about an hour — on a cache miss,
  and downloading it weekly so it isn't evicted; only a cache saved on `main`
  reaches every pull request), then runs `cargo fmt --all --check` and
  `cargo clippy --workspace --all-targets --locked` (`Windows: lint`) in
  parallel with a unified `--workspace` MSVC build and tests (`Windows: test`,
  each with its own build cache), including `stage_protocol` and `supervisor` on
  DX12 WARP.
- **`web.yml` (`ubuntu-latest`):** builds the generic player and the brick
  breaker with `scripts/build-web.sh` (`Web: bundles`), then opens both in
  Chrome with `scripts/web-smoke.mjs`. That last step only warns for now, and
  uploads its screenshots when it fails.
- **`fuzz.yml` (`ubuntu-latest`):** [fuzzing](#fuzzing), weekly on Mondays and
  by hand only. Its corpus is cached from week to week when GitHub keeps it.
- **When the other four run:** on every push to `main` and every pull
  request, except changes to Markdown or `docs/` alone (outside
  `docs/specs/`, plus `AGENTS.md`, `docs/dev-setup.md`, and `docs/testing.md` on
  Linux), and by hand (Actions → the workflow → Run workflow, or
  `gh workflow run <file> --ref <branch>`). Standard runners are free for
  public repositories, so macOS and Windows no longer wait for changes to
  their own crates (they did while the repository was private).
- **Caches:** a repository gets 10 GB of Actions cache, and GitHub evicts
  the least recently used past that. Only `main` saves build caches
  (`rust-cache`'s `save-if`); pull requests restore main's. Otherwise each
  branch's Linux, macOS, and Windows caches (about 0.4 to 1.1 GB each) would
  push out the ones every pull request needs, the GTK 4 build among them.
- **Toolchain:** `rust-toolchain.toml` says `stable`, so CI gets the newest
  stable Rust while a local rustup may lag behind. Rust 1.100 moved test
  binaries under `target/<profile>/build/`, which broke a test helper that
  located binaries from its own path; the tools tests now ask cargo where
  it built them. To reproduce CI's toolchain without changing the default:
  `rustup toolchain install <version>`, then
  `RUSTUP_TOOLCHAIN=<version> scripts/check.sh`.
- **Disk:** the runner's disk ran out once `scripts/check.sh`'s
  per-package smoke steps rebuilt the wgpu tree with other feature sets
  (the brick breaker's `golden` dev-dependency). So CI builds with
  `CARGO_PROFILE_DEV_DEBUG=line-tables-only`, which still gives backtraces
  with line numbers but leaves out most of the debug info, the bulk of
  `target/`.
- **On failure:** golden-image diffs are uploaded as the `golden-failures`
  artifact.
- **If lavapipe output differs between CI and local:** re-bless from CI's
  `*.actual.png` files, after reviewing them.
