# Testing

Run everything with:

```sh
scripts/check.sh
```

It runs `cargo fmt --check`, clippy with `-D warnings`, `cargo test
--workspace`, and the two headless smoke tests (the editor and the player).
It takes about 1.5 minutes on the dev host with a warm build cache. Tests need **no GPU and no display**:
- Rendering uses wgpu's software fallback adapter (Mesa **lavapipe**) through
  `BACKSTAGE_WGPU_FALLBACK=1`.
- The UI runs inside a **headless `cage`** Wayland compositor.
- **Real input** comes from `backstage_uidriver`, a test-only Wayland
  client. It drives cage's virtual pointer and keyboard
  (`zwlr_virtual_pointer_v1`, `zwp_virtual_keyboard_v1`) and captures the
  screen (`zwlr_screencopy_v1`). GTK sees real input, so the path from a
  press to a `Pointer` message is covered too. See "Headless sessions"
  below.

## Tiers

| Tier | Where | What it covers |
|---|---|---|
| Unit | `#[cfg(test)]` in each crate | **Core:** exact time strings and grids, IDs, colors, validation (one test per error), project I/O, `Project::blank` (valid, empty, its own IDs, surviving a save), movies (a round trip giving the stripped project, editor prefs and node flags dropped, scenes from the movie equal to the project's at several times, deterministic bytes, a proptest of random edits round-tripping, and one refusal each: not a movie, a newer or zero version, reserved bytes set, a length over the limit or not matching, truncated, a bad checksum, trailing bytes, another project format, a composition twice, unreadable and invalid payloads; publishing refuses an invalid project; the publish title kept and the output path stripped; `movie_path` (beside the project by default, relative, absolute, untitled); `publish_to` writing a readable movie over an old one with no temporary file left, and an unwritable path refused), publish settings in `project.ron` (written only when set, and round-tripping), clocks in `project.ron` and on instance nodes (written only when set, round-tripping, and travelling in movies), edit commands (each command's undo and redo, each error leaving the project untouched, and a proptest of random edit sequences that must stay valid and undo exactly), the document's undo/redo history (a proptest checks that replaying the log gives an identical document and hash, and that every entry survives the log's one-line RON), easing (vs. a brute-force reference), clocks (local time within an animation), rates (reduced, parsed and printed canonically, through RON; accumulation exact over an hour at 1, 64, 1/4, 1/7, 1/11, and 3/13, a remainder carried one flick at a time, a rate change never jumping, even across many changes, rate zero), track sampling, blending, the mixer, the world (loading the authored tree, handles mapping back to node paths, stale handles after a despawn and slot reuse with a new generation, despawning subtrees, spawns the document doesn't allow refused, a RON round trip, determinism, crossfades and prunes on handles at each instance's own time; clocks: a project's clocks loading at zero and each instance's clock from its node, clocks running at their parent's advance times their rate, instances on their clock or their parent's, an instance's rate slowing its subtree but not a child on its own clock, an awkward instance rate staying exact, a crossfade on a slowed instance taking longer in real time, clocked worlds replaying identically and round-tripping through RON; and the clock API: a linear ramp slowing monotonically and landing exactly on its target, one ending mid-tick running the rest at the target, ramping again from where a ramp is, a ramp and a hit-stop on a slowed parent taking longer in real time, a hit-stop holding for its parent's time and running the leftover part of the tick it ends in, a second hit-stop extending to the later end, pausing a parent freezing its children and their instances while a sibling runs and resuming at the old rate, setting a rate mid-play never jumping, clock state round-tripping through RON, and unknown clocks and gone instances refused). The fixed tick (`step`): the ticker's whole ticks and remainder, an hour of irregular frames being an hour of ticks, a stall running the cap and dropping the rest, `step` moving one tick of the project's rate and counting it, the same world at 30, 60, and 144 Hz and irregular frames, and what's drawn between ticks being exactly the world at that moment. The director: graphs (the first matching transition winning, any-state transitions not entering their own target, `After` firing once enough time has passed, a RON round trip), each director validation error, format 1 projects and movies loading as one scene (the same project every time, saved back as format 2), and each format needing its entry point (`director`, or `root` in format 1). The Library labels scene compositions, the start scene first. At runtime: starting at the start scene (a loaded world has no director), an action changing scene on its press only (not while held), `After` firing on the exact tick at 60 and 30 Hz, events firing once, at most one change per tick (Title → Play → Over on one event stops at Play), a change replacing the tree (old handles gone, the new root one tick in) while the clocks carry on, `go_to` (and an unknown scene or a world with no director refused), and the same inputs giving the same game (900 scripted ticks: the same scene changes at the same ticks, the same world, and a RON round trip with the director state). Game code (`Game`, `Cx`): the start hooks once, `scene_started` for the start scene and on the tick the director enters one (before that tick's `tick`), a `go_to` from code announced on the next tick, an event code raises reaching the director the tick after, code moving an instance from a held action (and the scene showing it), and the same inputs giving the same world and game state, which round-trip through RON together. Script overrides: an override beating animation and rest (other instances untouched, node states seeing it), clearing it bringing the animation back, a hidden override skipping its subtree, `set_node` refusing (changing nothing) a node outside the composition, a wrong value kind, a property the node lacks, `TimeOffset`, the root's placement, and stale handles; placements written on the parent's node; overrides round-tripping through RON and not written when unset; despawning dropping them. Finding by name: instances by name and `/` path (and missing names, non-instances, and paths into shapes refused), and duplicate names taking the first in tree order, not ID order. The samples: each checked-in sample (`bounce.bs2d`, `scenes.bs2d`) valid, loading, and matching its code byte for byte Tick rates: valid ones dividing a second exactly, bad ones refused, written only when set, round-tripping, and travelling in movies. Input: a hold pressing once then staying held (key repeat ignored), a tap within one tick not lost, losing focus releasing everything, actions listening to any binding (an undefined one never held), the pointer following moves and leaving, every key name reading back, frames round-tripping through RON (an idle one is `()`), actions written only when set and travelling in movies, and an empty action name refused. **Player:** window pixels onto the stage (one to one, scaled, letterboxed) and every game key mapped from the winit key of the same W3C name, in order, `evaluate` on the sample (empty, root-only, and loaded worlds drawing alike; a world for another composition ignored; instances added after loading playing their defaults; live instances drawn at their own time (a ball on a quarter-speed clock) while the rest follow real time; unbound free children playing on their parent's reading, not `now`; a crowd of 120 instances all drawn), and its node states (every node of the evaluated composition, none from instances, world = parent × local through groups). Direct-manipulation edits (`edit`): rest values for unanimated nodes, a key at the playhead for animated properties (from where the node is, landing where it was dragged), an existing key's ease kept, an animation the composition lacks keying nothing, the delta mapped into a scaled or rotated parent's space, several nodes in one batch with children following a moved parent, and every inverse restoring the project exactly; scale handles keeping their anchor while the handle follows the pointer (also inside rotated and scaled groups), edge handles scaling one axis, Shift keeping the ratio, scaling about the pivot, rotating about the pivot (4 × 90° back to the start) and snapping to 15°, handles keying animated properties, several nodes turning and scaling together exactly as one, and grid snapping (rounding, and a move landing a pivot on the grid). **Render:** tessellation, paints, framing, the vertex layout, rect intersection, and hit testing (fills inside their outline only, strokes within half their width plus slop, transformed items, tight bounds that include strokes, items scaled flat). **Protocol:** `PickMode::apply` (replace, add without duplicates, toggle, the last picked as primary), round-trips (proptest, including document entries as RON text), garbage never panics, project snapshots, the message size limit, why core types can't go through postcard directly, and the seqlock stress test. **Stage:** handles (presses measured on the drawn box while grips carry the true points, a shared box's corners only, 8 points with opposites, grabbing a handle, rotate zones just outside the corners, nothing inside or far away, resize cursors that turn with the node, the overlay), local bounds in a node's own space, the editor's view of a scene (hidden nodes, groups, and instances leave with their content; outlined items get their node's colour; no flags change nothing; another composition's own flags and its shift to the origin), the transport's clock (paused, playing, never backwards) and the animation it puts on the shown composition. **UI driver:** command parsing, and screen pixels to RGBA. **Tools:** grid prefs edits (`None` when unchanged), every stage cursor's CSS name, the smoke test's stage clicks (their order, each expected selection, and click targets landing inside the named node), the `StageHealth` crash/hang policy, and the `WorkingCopy` (commits in sequence order, out-of-sync commits changing nothing, the `Load` it sends, hash checks, the recovery log on disk, including a line cut off by a crash, commits ignored between a `Load` and its `Loaded`, Save writing the project and marking the log in `meta.ron`, dirty tracking through undo, which recovery directories a clean exit removes, `save_target`'s rules for Save As and `publish_target`'s for picking where to publish an untitled project, and restoring a crashed editor's directory with its history and saved state, cutting off a partial last line before appending). The recovery scan: locked directories skipped, unreadable ones kept, ones with nothing unsaved deleted, candidates newest first. The timeline: rows in tree order with depths and each node's key times, the animation fallback, x/time mapping, scrubbing (snapped to the grid, unsnapped, clamped), grid-line thinning, and the playhead (pause, play, ping-pong like the stage's clock, a play-once animation starting over), and its palette following the theme's text colour. Only the portal's "prefer dark" turns the editor dark. The properties panel: document vs. node models, the fields per node kind (Drawing only on flipbooks), what the shown animation keys, a locked node greying out Properties, the edit helpers (one-property `SetRest` that undoes exactly, renames, settings, publish settings (trimmed, blank meaning the default, one field kept while the other changes), and `None` for no-op edits so widget refreshes never submit), and the publish entries' placeholders. `Props::get`/`set` round trips for every property. Timeline presses: select a row, expand or collapse, clear, or scrub. The Library (compositions then assets, sorted, the stage marked; only compositions can be edited). The breadcrumb path (entering, going back, entering one already on the path, pruning missing compositions, crumb names), and any composition's timeline, animations, and playhead. Layers' flag toggles (`flags_edit` turns one flag on and off and undoes exactly). The node tree as rows (`visible_rows`: depths, expanders only where there are children, collapsed groups, stale IDs), and the timeline mirroring it with a collapsed row summarizing its subtree's keys. The selection sync (sends a change once, again after a stage connects, and on a change of nodes, order, or composition); the stage's selection mirror (only the shown composition's existing nodes, in order). Stage picking: top-level nodes, instances picked whole even with Ctrl, groups whole unless Ctrl, locked nodes letting clicks through (also through a locked group), and bounds over a node's subtree; marquees (what they touch in painter's order, the pick rules, locked nodes left out, empty rects). The editor applies picks only for the composition it edits. Argument parsing in every binary (and, for the editor, the command line's project winning over `BACKSTAGE_PROJECT`). The smoke test's `files` mode (New, Close, open again, in order; the wrong document or order fails) and `play` mode (two players in order, the first stopping quietly; a wrong movie, a report, the new player exiting, or none running fails). Play (`play`): what a player's exit tells the user (nothing for a clean exit; the exit code or signal name with the end of its stderr), the temporary movie's name, and runtime-file owners including `play-<pid>.bs2m`. |
| Integration | `crates/backstage_stage/tests/`, `crates/backstage_tools/tests/supervisor.rs`, `crates/backstage_tools/tests/player.rs` | The real stage binary driven over the real protocol (handshake, frames, resize, shutdown, disconnect, version mismatch, pointer, a paused stage drawing nothing until input arrives and then drawing it in one frame (the ground's hover box), handles (an edge handle scaling one axis about the opposite edge, Shift on a corner scaling evenly, a Shift-rotate past a corner landing on a multiple of 15° about the pivot, a shared corner scaling both balls by the same factor, a Shift-turn past a shared corner turning both by the same multiple of 15°), snapping (a move landing the pivot on the grid, and not without snapping; a handle landing the true corner on it; the grid drawn while snapping is on), cursors (pointer, move, resize, rotate, default), the stage reporting its framing in logical pixels (the same at scale 2, again when the stage size changes), clicks picking, toggling, and clearing the selection (and leaving it alone when the node is already selected), clicks passing through a locked node, selection and hover boxes drawn by the stage before the editor echoes the selection, marquees (clearing on press then picking on release, Shift adding, too short a drag being a click, the fill drawn while dragging, and `CancelGesture`), drags (one stage-originated commit that one undo reverses, a key at the playhead for an animated property, the preview drawn before any commit, `CancelGesture` and a commit mid-drag cancelling it, a press without moving editing nothing), and the document: no frames before `Load`, log replay and its hash, committed edits with undo and redo showing on stage, rejected entries, and a bad snapshot; the transport pausing, seeking, choosing the animation, and playing; a node hidden with `SetNodeFlags` leaving the stage and coming back on undo; another composition shown on its own around the stage centre, and an unknown one falling back to the root). The real `Supervisor` spawning, killing, restarting, and cleaning up stages, and M2's acceptance test: edits committed through the editor's `WorkingCopy` survive a stage kill, the restarted stage replays them into an identical document (matching hash), and undo history carries over. A second `Load` on the same stage (File → Open) replaces its document, and a commit for the old document still in flight is ignored. A copy restored from a crashed editor's recovery directory loads onto a fresh stage with a matching hash, and redo works there. Play's `Player` running stand-in player scripts: a failing one reported with its stderr, a clean quit not reported, a crash named by its signal, playing again killing the first player quietly while the second runs, and `stop` and dropping the player killing it. |
| Regression: golden images | `crates/backstage_render/tests/golden.rs`, `tests/golden/*.png` | The sample project rendered on lavapipe at fixed times (lyon meshes, gradients, strokes, MSAA), the editor's outline view, selection and hover boxes, the marquee, the handles on a rotated, stretched node, two nodes' shared handles, and the grid |
| Regression: project format | `samples/bounce.bs2d/` + `sample_matches_checked_in_files` in `backstage_core`; `samples/compat/` | The on-disk project format, byte for byte. `samples/compat/bounce-v1.bs2d` and `.bs2m` are the sample in format 1 (before the director): both must keep loading as today's sample |
| Regression: movie format | `crates/backstage_core/src/snapshots/` (insta) + `samples/bounce.bs2m` | The movie header and payload text (ADR 0007), and the checked-in sample movie, which every build must read (compared by decoded payload, not bytes) |
| Regression: wire format | `crates/backstage_protocol/src/snapshots/` (insta) | Byte encoding of every protocol message |
| Regression: architecture | `crates/backstage_tools/tests/dependency_boundaries.rs` | Runtime crates never link GTK/Relm4. The tools crate never links wgpu, lyon, the renderer, or the VM. The core crate stays free of GPU/GUI crates. Nothing ships the UI test driver. |
| Player smoke | `crates/backstage_player/tests/player_smoke.rs` (ignored by default) | The player opens a Wayland window in headless cage and plays the published sample (`samples/bounce.bs2m`) for 30 frames. Unit tests cover opening movies and project folders, and the window title (the movie's publish title, else the file name). |
| UI smoke | `crates/backstage_tools/tests/ui_smoke.rs` (ignored by default) | The real editor in headless cage under `backstage_uidriver`, driven by `src/smoke.rs` through the same paths as the user: frames arrive; **real clicks on the stage** select the ground, Shift-click adds a ball, a click on empty stage clears the selection, and a real marquee drag selects the eyes and both balls, each checked; a real drag moves the ground (the run's edit, saved and checked on disk) against the editor's selection, with screenshots kept in `target/tmp/ui-smoke-shots/`; the timeline is scrubbed, the first node is selected (through the Layers panel), the first instance's composition is entered (through the Library) and left, the stage is killed, the restarted stage replays the log into a matching document, the project is saved (to a temporary copy of the sample, checked on disk afterwards), and an undo commits on it. The run exits without cleaning up, like a crash, and a second run (`BACKSTAGE_SMOKE=restore`) restores the unsaved undo and checks that the stage loaded it with its history. A separate run (`BACKSTAGE_SMOKE=files`) presses **Ctrl+N** (a blank, untitled project loads) and **Ctrl+W** (after 1.5 s: no project, no stage running or restarted, the "No project open" banner, screenshot in `target/tmp/ui-files-shots/`), then opens the project again on a new stage. Another (`BACKSTAGE_SMOKE=play`) presses **Ctrl+Enter**: the real player starts on the temporary movie (checked to read back as the edited project, published) in the same cage. Play again (through the action: the player's window has the keyboard now) replaces it, the first exits with nothing reported, and the second is still running 1.5 s later. The runs take turns: a second editor on the same session bus would hand over to the first (one GTK application ID) and exit. |
| Experiment | `crates/backstage_render/examples/lit_vectors/` (`test = true` in its `[[example]]`) | The lit vectors experiment (ADR 0010's findings), run by `cargo test --workspace`. Height: domes, normals, overlaps, half floats. Clocks: exact accumulation, rate changes never jumping, independence. The scene: which clock moves what. Rendering, comparing pixels on lavapipe with no goldens: lit sides on plain, turned, mirrored, and scaled shapes, emission in the dark and keeping its hue in dim light, unlit colour, bee vision (red dropped, the nectar guide shown, modes blending), UV coverage, and clipping to the stage. Normal maps: layer semantics, tilts, blur on even fields, green up in the file, PNG round trip, refused files. The character: stays on the stage, form on every body part, a deterministic bake, the authored map differing from the silhouette's, warm and cool lights tinting the sides they're on, gradient fills, view modes. The stats overlay: a font with no duplicate glyphs, atlas cells, layout, averaging, the text, resident memory, pixels drawn only inside its box, GPU pass timing through timestamp queries on lavapipe, and the vsync switch. Deleted with the example. |
| Probe | `latency_probe` in `stage_protocol.rs` (ignored) | Pointer → published frame latency on a paused stage: the ground's hover box appearing and going (prints numbers, asserts nothing) |

## Updating reference data
- **Golden images:** when a rendering change is intended, look at the
  failure output in `target/golden-failures/` (`*.actual.png`,
  `*.diff.png`, with magenta marking bad pixels), then re-bless:
  ```sh
  BACKSTAGE_BLESS=1 cargo test -p backstage_render --test golden
  ```
  At most 16 pixels may differ by more than 2 per channel. The budget is
  small on purpose: a 1 px line moving changes only about 100 pixels.
  Goldens are tied to lavapipe, so after a Mesa upgrade, review the diffs
  and re-bless.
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
  GSK_RENDERER=cairo BACKSTAGE_WGPU_FALLBACK=1 \
  cage -- target/debug/backstage_uidriver --script /tmp/s.txt -- target/debug/backstage_tools
```
- **Commands:** `move X Y`, `down`, `up`, `click X Y [shift] [ctrl] [alt]`,
  `key NAME down|up` (shift, ctrl, alt, escape, enter, delete, the arrows,
  n, w, z, apostrophe, f12), `shot PATH`, and `wait MS`.
- **From the app:** without `--script`, the app gets a socket in
  `BACKSTAGE_UI_DRIVER` and sends the same commands itself. The smoke test
  does this. It finds its targets from `ToTools::Framing`, which tells the
  editor where the stage sits.
- **Xwayland noise:** cage starts Xwayland, which prints xkbcomp warnings
  about the virtual keyboard's keymap. They're harmless.

## Requirements
- Mesa lavapipe (`lvp_icd`). It ships with the system Mesa on Bazzite.
- `cage` for the UI smoke test (system package on Bazzite, and in CI's
  Fedora image). The test skips itself if `cage` is missing. The UI driver
  needs no system libraries: its Wayland client is pure Rust.
- GTK 4 dev files, as described in [dev-setup.md](dev-setup.md).

## CI
`.github/workflows/ci.yml` runs `scripts/check.sh` on every push to `main`,
on pull requests, and on demand.
- **Environment:** a `fedora:44` container, to match the dev host's GTK,
  cage, and Mesa lavapipe.
- **Toolchain:** `rust-toolchain.toml` says `stable`, so CI gets the newest
  stable Rust while a local rustup may lag behind. Rust 1.100 moved test
  binaries under `target/<profile>/build/`, which broke a test helper that
  located binaries from its own path; the tools tests now ask cargo where
  it built them. To reproduce CI's toolchain without changing the default:
  `rustup toolchain install <version>`, then
  `RUSTUP_TOOLCHAIN=<version> scripts/check.sh`.
- **On failure:** golden-image diffs are uploaded as the `golden-failures`
  artifact.
- **If lavapipe output differs between CI and local:** re-bless from CI's
  `*.actual.png` files, after reviewing them.
