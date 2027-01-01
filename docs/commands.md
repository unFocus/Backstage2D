# Commands

Every command worth knowing, from running the editor to re-blessing reference
data. [testing.md](testing.md) explains the tests, and
[dev-setup.md](dev-setup.md) the setup.

```sh
scripts/check.sh                                   # everything CI runs; must pass before committing
scripts/check.sh lint|test|smoke                   # one part of it (CI runs the three in parallel)
scripts/check.sh random                            # the random tests with many more cases (about 10 minutes; CI runs it weekly)
scripts/kani.sh [--install]                        # prove the time and rate maths for every input (about a minute; CI runs it weekly; needs Kani)
scripts/fuzz.sh [target] [seconds]                 # fuzz the loaders (about 30 minutes; CI runs it weekly; needs cargo-fuzz)
cargo run -p backstage_tools [-- project.bs2d]     # editor (builds, then starts, backstage_stage and backstage_player)
cargo run -p backstage_player -- samples/bounce.bs2m      # a movie, or a project folder
cargo run -p backstage_player -- samples/scenes.bs2d --input-log   # the director: Enter or click starts; back after 10 s
cargo run -p backstage_player -- samples/lit.bs2d          # lighting: glowing balls, relief, bloom, glass panes (also opens in the editor)
cargo run -p backstage_player -- samples/remade.bs2d       # the game's paddle and stone brick, remade in the editor
scripts/build-web.sh player [out-dir] [--movie samples/bounce.bs2m]  # generic .bs2m WebGPU web player bundle
scripts/build-web.sh game brick_breaker [out-dir]                    # static WebGPU web bundle for a Rust game crate
node scripts/web-smoke.mjs target/web/player --moves                 # open a bundle in headless Chrome, and check that it draws (CHROME names the browser)
powershell -ExecutionPolicy Bypass -File scripts/bundle-windows.ps1  # Windows x64 editor + stage + player bundle (target/windows/editor)
scripts/bundle-macos.sh                            # Backstage2D.app and its zip, for Apple Silicon (in target/macos; needs brew's adwaita-icon-theme and librsvg too)
(cd samples/brick_breaker.bs2d && cargo run)              # the brick breaker as a project with code (its own workspace; also Play in the editor)
cargo run -p brick_breaker                                # the M6 template game (arrows or pointer; Enter/Up launches)
BACKSTAGE_BLESS=1 cargo test -p brick_breaker checked_in  # rewrite samples/brick_breaker.bs2d from its code
cargo run -p brick_breaker -- --record out.ron             # record play as an input log (also --replay in.ron)
cargo run -p brick_breaker --example autopilot -- clear games/brick_breaker/tests/replays/clear.ron   # or lose
BACKSTAGE_BLESS=1 cargo test -p brick_breaker --test replay --test replay_frames   # re-bless replay expectations and frames (look first)
cargo run -p backstage_core --example scene_dump -- samples/bounce.bs2d 0.5s [--crossfade squash@1s/0.2s]
BACKSTAGE_BLESS=1 cargo test -p backstage_render --test golden        # re-bless golden images
BACKSTAGE_BLESS=1 cargo test -p backstage_svg --test render brick_golden   # re-bless the SVG import golden (BACKSTAGE_SVG_KEEP=1 keeps ours and resvg's images)
BACKSTAGE_BLESS=1 cargo test -p backstage_core sample_matches        # re-bless the sample projects and movie
BACKSTAGE_BLESS=1 cargo test -p backstage_audio --test golden         # re-bless golden audio (listen first)
OPUS_TESTVECTORS_DIR=<unpacked RFC 8251 vectors> cargo test -p backstage_audio --lib rfc8251 -- --ignored   # Opus conformance (CI runs it)
cargo test -p backstage_stage --test stage_protocol -- --ignored --nocapture latency
cargo run --release -p backstage_core --example world_bench -- 500   # evaluate over ~1,500 world instances
cargo run --release -p backstage_render --example lit_vectors    # ADR 0010's experiment; also --shot out.png, --bench N
cargo run --release -p backstage_render --example lit_vectors -- --scene character    # with a matching normal map; also --export-normals out.png, --normals in.png
# lit_vectors keys: I stats overlay (FPS, CPU/GPU ms per pass, memory), P vsync; --low-power picks the integrated GPU
```
