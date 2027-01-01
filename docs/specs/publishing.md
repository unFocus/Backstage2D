# Spec: publishing

**Status:** Built through M6, except where a requirement says otherwise
(2026-12-14); publishing game code added 2026-12-28. The movie format is [ADR 0007](../adr/0007-movie-format.md)'s
decision (with its byte layout and the alternatives weighed); this spec
says what publishing does.

## Intent
A project becomes something anyone can run, without the editor: one
`.bs2m` movie file for the player, a static folder for the web, or a game
binary built from Rust. What plays is exactly what the editor showed:
published playback and the editor's preview evaluate the same project the
same way. Editor-only data stays behind.

## Requirements

### The movie
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| PB-1 | A **movie** (`.bs2m`) is one file: a versioned header, the project's canonical RON deflated, then the asset files it declares (stored, not deflated). | Built | Movie tests; insta snapshot of the header, payload, and asset section |
| PB-2 | Publishing **drops editor-only data**: editor prefs, node hide/lock/outline flags (editor-hidden nodes still play), the output path, and source assets (imported SVGs) with their links. Names and the publish title stay. | Built | Movie tests (stripped project); `evaluate` gives the same scenes from the project and the movie |
| PB-3 | Publishing is **pure and deterministic**: the same project gives the same bytes, with no GPU, editor, or stage. It validates first and refuses an invalid project, and a declared asset without its file. | Built | Movie tests |
| PB-4 | Reading refuses anything wrong with a clear error before trusting it: not a movie, a newer version, reserved bytes set, lengths over the limit (256 MiB) or not matching, a bad checksum, trailing bytes, a bad asset section, an invalid project. | Built | Movie tests (one refusal each); `a_tiny_movie_cant_reserve_the_largest_payload`; weekly fuzzing |
| PB-5 | **Old movies keep loading:** `samples/bounce.bs2m`, and the version 1 container (before asset files) in `samples/compat/`. A change old readers can't handle bumps `MOVIE_VERSION` (now 2). | Built | `sample_matches` (compared by decoded payload) |
| PB-6 | A smaller or faster payload encoding (CBOR or postcard-safe), if real content needs it, as a new movie version. | Planned (0.8.0) | — |

### Publishing from the editor
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| PB-10 | **Publish settings** (a game title, an output file) are saved with the project only when set, and edited in the Properties panel's document view, undoably. The title names the player's window. | Built | Core I/O tests; `properties.rs` tests |
| PB-11 | **File → Publish (Shift+F12)** writes the movie at once with no dialog, unsaved edits included: to the settings' file (absolute, or relative to the folder holding the project), else `<name>.bs2m` beside the project. An untitled project without an absolute file asks where. The file is replaced atomically. A project with game code becomes a game instead (PB-14). | Built | `movie_paths`; `publish_to` tests |
| PB-12 | **Play (Ctrl+Enter)** publishes the edited project to a temporary movie and runs the player on it (or the project's own game, PB-14), replacing a running one. A player that fails or crashes is reported with its exit code or signal and the end of its stderr; one the user closes isn't. Quitting the editor closes it. | Built | `play` tests; UI smoke (`BACKSTAGE_SMOKE=play`) |
| PB-13 | **File → Publish for Web…** writes a static folder (`index.html`, `backstage_player.js`, `backstage_player_bg.wasm`, `movie.bs2m`) from a prebuilt web runtime, refusing an incomplete or stale runtime. Re-publishing replaces the folder cleanly; a failed publish leaves none behind. It can't include game code yet: for a project with some, it says so first, and goes on only if told to. | Built | `web_publish` tests |
| PB-14 | **Play and Publish with game code:** a project whose folder has a `Cargo.toml` (its code in `src/`) is built and run with the project as edited, into a cache folder outside it. Play asks once per project folder before building, and Save As copies the project's whole folder, without `target/` and `.git`. File → Add Game Code gives a project without code a starter game, built with the editor's own engine version and trusted without asking (unless cargo or rustup settings in a folder above would apply); it saves an untitled project first, and never changes a file that's there. A build shows its progress and can be stopped, and its errors are shown and can be copied (EP-34). **Publish** makes a game that runs on the platform it was published on, without Rust, the editor, or the project: a folder beside the project, `<name>-linux`, `-macos`, or `-windows` (placed and named by the output setting, as the movie would be), with the program, built with `cargo build --release`, and its movie, `game.bs2m`. The movie is the project as it was when Publish was pressed. Publish asks for the same trust, and shows its build the same way. Publishing again replaces those two files only, both or neither; a folder with anything else and no game in it is refused (leftovers of an interrupted publish and a file manager's hidden files don't count), and a build that fails changes nothing. The player's machine needs two things that Publish doesn't add or check: on Windows, the Visual C++ runtime, which the game maker's installer should install; on Linux, a glibc at least as new as the one the game was built with. Play and Publish share one build: starting either stops the other's. A project without one needs no Rust, and a movie never contains the source ([ADR 0009](../adr/0009-game-code.md#addendum-game-code-lives-in-the-project-2026-12-27)). | Built (2026-12-28). Web builds with code are planned (0.2.0) | `game_build`, `game_publish`, `build_view`, `trust`, `project_code`, and `starter` tests; UI smoke (`a_published_game_runs_without_its_project`, `play_builds_and_runs_the_projects_own_code`, `added_code_plays_without_asking`, `a_build_can_be_stopped_and_its_errors_copied`, `a_copy_of_the_brick_breaker_publishes`) |
| PB-15 | **For coding agents,** in the folder of a project with code: `AGENTS.md` (and a `CLAUDE.md` that points to it), a guide to writing the game that Add Game Code leaves and the user then owns; and `NAMES.md`, every name code can use (scenes and what changes them, actions, clocks, sounds, and each composition's animations, instances, texts, and art), with names used twice flagged, since code finds only the first. The editor writes `NAMES.md` when code is added and on each save, and never replaces one it didn't write. | Built | `names` and `starter` tests; `games/starter/tests/guide.rs` |

### Players and game binaries
| ID | Requirement | Status | Verifies |
|---|---|---|---|
| PB-20 | `backstage_player` plays a movie or a project folder; its window is titled from the movie's title, else the file name. | Built | Player tests; player smoke |
| PB-21 | A **game binary** is the player with a game's code and project built in (`run_project`), shipping neither the editor nor the subset lint. | Built | `dependency_boundaries.rs`; game smoke |
| PB-25 | A **project's own game** (`run_folder`) plays the movie named on its command line, else `game.bs2m` beside the program, else the project's folder. Beside the program, its window is titled from the movie's title, else the program's name. With none of them, it says that `game.bs2m` is missing. An error that ends a game with no console (published, on Windows) is shown in a message box. | Built (2026-12-28) | `a_game_plays_the_movie_beside_it_or_else_its_project`; `games/starter/tests/smoke.rs` |
| PB-22 | The **web**: the generic player plays any movie, and a game crate builds into its own static bundle (`scripts/build-web.sh`), WebGPU only. | Built | CI's wasm32 clippy; CI's Web workflow builds the player and the brick breaker and opens both in Chrome (`web-smoke.mjs`, which only warns for now); Firefox and Safari by hand |
| PB-23 | A **projector**: the player with a game appended, as one executable. | Planned (Later) | — |
| PB-24 | Video export. | Planned (Later) | — |

## Authoring
- **Editor:** Play, Publish (a movie, or a game if the project has code), and Publish for Web… in the File menu;
  publish settings in Properties' document view.
- **Command line:** `scripts/build-web.sh player [out-dir] [--movie file.bs2m]`
  and `scripts/build-web.sh game <crate> [out-dir]`; a game binary is
  `cargo run -p <crate>`.

## Review
- **Assets are stored, not deflated.** Right for Opus; fonts and WAV could
  be deflated if movie size matters.
- **Publishing ships sound files as they are** (see [audio](audio.md)'s
  open question on transcoding WAV).

## Open questions
- **Baked output** (ADR 0013): published games ship compiled runtime graphs
  and baked relief, rather than doing that work at load.

## Links
- [ADR 0007](../adr/0007-movie-format.md): the movie format, its byte
  layout, and the alternatives.
- [ADR 0013](../adr/0013-authoring-and-runtime-graphs.md): what publishing
  will compile.
- Roadmap: M5 (done); the web player and the Windows bundle (done);
  Later's projector.
