# Games

Rules for the crates in `games/`, beside the game runtime conventions in the
root `AGENTS.md`.

- **Games live in `games/`**, one crate each: a library (code and a project
  built in code) plus a binary calling `backstage_player::run_project`
  (`run_web` on `wasm32`). Nothing depends on a game. Their tests run
  `backstage_script::subset` over `src/`, so game code keeps to the subset.
  The brick breaker's code is in `samples/brick_breaker.bs2d/src/`, the only
  copy, since that's a complete project that builds from a copy anywhere: it
  depends on nothing else here, and is a workspace of its own, and names
  the engine by GitHub's `main` (`.cargo/config.toml` patches in this
  checkout's). `games/brick_breaker` draws its
  art and holds its tests.
- `games/starter` isn't a template: it's the code File → Add Game Code copies
  into a project (`backstage_tools/src/starter.rs`), kept as a crate so it's
  compiled and tested. Everything in its `src/` ends up in people's games, and
  `guide.md` as their `AGENTS.md`: a new or changed `Cx` method goes in it
  (`tests/guide.rs` checks, and holds its examples).
- Templates are original games in each genre (our own names, art, and
  levels), not copies of existing games.
