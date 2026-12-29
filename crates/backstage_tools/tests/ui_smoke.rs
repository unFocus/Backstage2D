//! End-to-end UI smoke test in a headless Wayland compositor (cage), so no
//! window appears on the desktop. The tools app runs in smoke mode
//! (`BACKSTAGE_SMOKE=1`, see `src/smoke.rs`) under `backstage_uidriver`,
//! which gives it real pointer and keyboard input: it waits for stage
//! frames, clicks on the stage (the ground, Shift and a ball, empty stage)
//! and drags a marquee, checking each selection, drags the ground, kills the stage once the edit is committed, checks the restarted
//! stage replayed it into the same document, saves (to a temporary copy of
//! the sample project), undoes the edit on the new stage, and exits 0
//! without cleaning up, like a crash. A second run in restore mode
//! (`BACKSTAGE_SMOKE=restore`) finds that unsaved undo, restores it, and
//! checks the stage loaded it with its history.
//!
//! `cargo test -p backstage_tools --test ui_smoke -- --ignored`

mod common;

use backstage_core::sample::ids::{GROUND, STAGE};
use backstage_tools::code_editor::CodeEditor;
use backstage_tools::game_build::{BuildEvent, GameBuilds, Purpose};
use backstage_tools::game_publish::Destination;
use backstage_tools::preferences::Preferences;
use backstage_tools::trust::Trust;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Short, private `0700` `XDG_RUNTIME_DIR` for one headless `cage` session,
/// removed on drop. Kept out of `state` (and falling back to `/tmp` when
/// `TMPDIR` is long) so `backstage_uidriver`'s Unix domain socket stays well
/// under Linux's 107-byte `sun_path` limit.
struct RuntimeDir(PathBuf);

impl RuntimeDir {
    fn new() -> Self {
        let mut base = std::env::temp_dir();
        if base.as_os_str().len() > 45 && Path::new("/tmp").is_dir() {
            base = PathBuf::from("/tmp");
        }
        loop {
            let mut rnd = [0u8; 6];
            getrandom::fill(&mut rnd).unwrap();
            let hex: String = rnd.iter().map(|b| format!("{b:02x}")).collect();
            let dir = base.join(format!("bs2d-{hex}"));
            let builder = {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::DirBuilderExt;
                    let mut b = std::fs::DirBuilder::new();
                    b.mode(0o700);
                    b
                }
                #[cfg(not(unix))]
                {
                    std::fs::DirBuilder::new()
                }
            };
            match builder.create(&dir) {
                Ok(()) => return Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("creating runtime dir {}: {e}", dir.display()),
            }
        }
    }
}

impl Drop for RuntimeDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Creates a private `0700` directory inside `state` so each headless cage
/// session has its own GTK data dir.
fn private_dir(state: &Path, name: &str) -> PathBuf {
    let dir = state.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    dir
}

/// Runs the editor under the UI driver in headless cage in smoke mode
/// `mode`, with extra environment variables `extra_env`, and returns whether
/// it passed and its stderr. Screenshots of the stage clicks go to `shots`.
fn run_editor_with_env(
    mode: &str,
    state: &Path,
    project: &Path,
    shots: &Path,
    extra_env: &[(&str, &str)],
) -> (bool, String) {
    let runtime_dir = RuntimeDir::new();
    let data_dir = private_dir(state, "data");
    let config_dir = private_dir(state, "config");
    let mut cmd = Command::new("timeout");
    cmd.arg("-k5")
        .arg(Duration::from_secs(60).as_secs().to_string())
        .args(["cage", "--"])
        .arg(common::uidriver_binary())
        .arg("--")
        .arg(env!("CARGO_BIN_EXE_backstage_tools"))
        .env("BACKSTAGE_UI_SHOTS", shots)
        // Companions were already built above; don't run nested `cargo build`
        // inside cage on every launch.
        .env_remove("CARGO")
        // Isolate from any session D-Bus so parallel smoke tests don't hand
        // over to one another via GTK's single-instance check or touch the
        // host's portals/GVFS.
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .env("GDK_DEBUG", "no-portals")
        .env("GIO_USE_VFS", "local")
        .env("XDG_RUNTIME_DIR", &runtime_dir.0)
        .env("XDG_DATA_HOME", &data_dir)
        .env("XDG_CONFIG_HOME", &config_dir)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env("WLR_BACKENDS", "headless")
        .env("WLR_RENDERER", "pixman")
        .env("WLR_LIBINPUT_NO_DEVICES", "1")
        .env("GSK_RENDERER", "cairo")
        .env("BACKSTAGE_WGPU_FALLBACK", "1")
        .env("BACKSTAGE_SMOKE", mode)
        .env("XDG_STATE_HOME", state)
        .env("BACKSTAGE_PROJECT", project)
        .env(
            "BACKSTAGE_SMOKE_IMPORT",
            concat!(env!("CARGO_MANIFEST_DIR"), "/../backstage_svg/tests/fixtures/brick.svg"),
        );
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    let output = cmd.output().expect("running cage");
    (output.status.success(), String::from_utf8_lossy(&output.stderr).into_owned())
}

fn run_editor(mode: &str, state: &Path, project: &Path, shots: &Path) -> (bool, String) {
    run_editor_with_env(mode, state, project, shots, &[])
}

#[test]
#[ignore = "needs cage; run with --ignored"]
fn edits_survive_stage_and_editor_crashes_in_the_real_editor() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    common::stage_binary();
    // Keep the editor's recovery directories out of the real state dir.
    let state = std::env::temp_dir().join(format!("backstage-ui-smoke-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let project_dir = state.join("smoke.bs2d");
    let sample = backstage_core::sample::bounce();
    backstage_core::save(&sample, &project_dir).unwrap();

    // Kept for review after the run, like golden-image failures.
    let shots = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-smoke-shots");
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).unwrap();
    eprintln!("screenshots of the stage clicks: {}", shots.display());

    let (passed, log) = run_editor("1", &state, &project_dir, &shots);
    let saved = backstage_core::load(&project_dir);
    assert!(passed, "smoke test failed:\n{log}");
    assert!(log.contains("passed"), "no pass marker:\n{log}");
    assert!(log.contains("smoke: stage replayed 1 entry and matches the editor"), "no replay:\n{log}");
    for click in [
        "clicked the ground",
        "shift-clicked the free ball",
        "clicked empty stage",
        "marquee-selected the eyes and both balls",
    ] {
        assert!(log.contains(&format!("smoke: {click} on stage")), "no {click:?}:\n{log}");
    }
    assert!(log.contains("smoke: entered a composition and came back, dragging"), "no enter:\n{log}");
    assert!(log.contains("smoke: saved, undoing"), "no save:\n{log}");
    assert!(log.contains(&format!("autosaving edits to {}", state.display())), "autosave is off:\n{log}");
    // Saved after the drag (40 stage units right, through real input and
    // the framing's rounding) and before the undo.
    let ground = |p: &backstage_core::Project| p.compositions[&STAGE].nodes[&GROUND].rest.transform.position;
    let (before, after) = (ground(&sample), ground(&saved.expect("loading the saved project")));
    let moved = after - before;
    assert!((moved.x - 40.0).abs() < 1.5 && moved.y.abs() < 1.5, "the drag was saved: moved {moved}");

    // The first run exited without cleaning up, leaving the undo unsaved.
    let (passed, log) = run_editor("restore", &state, &project_dir, &shots);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "restore smoke test failed:\n{log}");
    assert!(
        log.contains("smoke: restored 2 entries, and the stage matches the editor"),
        "no restore:\n{log}"
    );
}

/// The File menu's project lifecycle through the real shortcuts: Ctrl+N
/// loads a blank, untitled project; Ctrl+W closes it, stops the stage, and
/// leaves it stopped; opening the project again loads it on a new stage.
#[test]
#[ignore = "needs cage; run with --ignored"]
fn new_close_and_reopen_a_project_in_the_real_editor() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    common::stage_binary();
    let state = std::env::temp_dir().join(format!("backstage-ui-files-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let project_dir = state.join("files.bs2d");
    backstage_core::save(&backstage_core::sample::bounce(), &project_dir).unwrap();
    let shots = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-files-shots");
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).unwrap();
    eprintln!("screenshots: {}", shots.display());

    let (passed, log) = run_editor("files", &state, &project_dir, &shots);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "files smoke test failed:\n{log}");
    for step in [
        "smoke: the startup project loaded, File → New",
        "smoke: a blank, untitled project loaded, File → Close",
        "smoke: closed, opening the project again",
        "smoke: the project opened again after Close, passed",
    ] {
        assert!(log.contains(step), "no {step:?}:\n{log}");
    }
    assert!(!log.contains("Restarting stage"), "a closed project's stage restarted:\n{log}");
}

#[test]
#[ignore = "needs cage; run with --ignored"]
fn play_runs_the_edited_project_in_the_player_and_replaces_it() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    common::stage_binary();
    common::player_binary();
    let state = std::env::temp_dir().join(format!("backstage-ui-play-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let project_dir = state.join("play.bs2d");
    backstage_core::save(&backstage_core::sample::bounce(), &project_dir).unwrap();
    let shots = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-play-shots");
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).unwrap();

    let (passed, log) = run_editor("play", &state, &project_dir, &shots);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "play smoke test failed:\n{log}");
    for step in [
        "smoke: the startup project loaded, Play",
        "smoke: a player started on the edited project, playing again",
        "smoke: a second player replaced the first",
        "smoke: the replaced player stopped quietly",
        "smoke: the second player is still playing, passed",
        "player: backstage_player: using",
    ] {
        assert!(log.contains(step), "no {step:?}:\n{log}");
    }
}

/// A project whose game code is a program with no dependencies, so it builds
/// in a moment: Play builds it, runs it on the movie, and replaces it.
#[test]
#[ignore = "needs cage; run with --ignored"]
fn play_builds_and_runs_the_projects_own_code() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    let (state, project_dir, shots) = code_project(
        "play-code",
        r#"fn main() {
            let movie = std::env::args().nth(1).unwrap();
            assert!(std::path::Path::new("project.ron").exists(), "not in the project's folder");
            eprintln!("tiny game: {} bytes to play", std::fs::read(movie).unwrap().len());
            std::thread::sleep(std::time::Duration::from_secs(60));
        }"#,
    );

    let cache = state.join("cache");
    let (passed, log) = run_editor_with_env(
        "play",
        &state,
        &project_dir,
        &shots,
        &[("XDG_CACHE_HOME", cache.to_str().unwrap()), ("CARGO_NET_OFFLINE", "true")],
    );
    let in_project = project_dir.join("target").exists();
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "play smoke test failed:\n{log}");
    for step in [
        "player: tiny game: ",
        "smoke: a second player replaced the first",
        "smoke: the second player is still playing, passed",
    ] {
        assert!(log.contains(step), "no {step:?}:\n{log}");
    }
    assert!(!log.contains("backstage_player: using"), "the plain player ran:\n{log}");
    assert!(!in_project, "built inside the project");
}

/// File → Publish on a project with code makes a folder that needs nothing
/// else: the game in it runs once it's moved and the project is gone.
/// (`games/starter/tests/smoke.rs` has the player find its movie there.)
#[test]
#[ignore = "needs cage; run with --ignored"]
fn a_published_game_runs_without_its_project() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    let (state, project_dir, shots) = code_project(
        "publish-code",
        r#"fn main() {
            let movie = std::env::current_exe().unwrap().with_file_name("game.bs2m");
            assert!(!cfg!(debug_assertions), "not optimized");
            assert!(!std::path::Path::new(env!("CARGO_MANIFEST_DIR")).exists(), "the project is there");
            std::io::Write::write_all(&mut std::io::stdout(), &std::fs::read(movie).unwrap()).unwrap();
        }"#,
    );
    let cache = state.join("cache");
    let env = [("XDG_CACHE_HOME", cache.to_str().unwrap()), ("CARGO_NET_OFFLINE", "true")];
    let (passed, log) = run_editor_with_env("publish", &state, &project_dir, &shots, &env);
    assert!(passed, "publish smoke test failed:\n{log}");
    assert!(!state.join("code.bs2m").exists(), "a movie without the code");

    let moved = state.join("moved");
    std::fs::rename(state.join(format!("code-{}", std::env::consts::OS)), &moved).unwrap();
    std::fs::remove_dir_all(&project_dir).unwrap();
    std::fs::remove_dir_all(&cache).unwrap();
    let output = Command::new(moved.join("code")).output().unwrap();
    let played = backstage_core::read_movie(&output.stdout);
    let _ = std::fs::remove_dir_all(&state);
    assert!(output.status.success(), "{output:?}");
    let sample = backstage_core::movie::strip_for_publishing(&backstage_core::sample::bounce());
    assert_eq!(played.unwrap().project, sample);
}

/// A copy of the brick breaker sample outside this repository is a whole
/// project: it builds, and what's published from it plays with the copy gone.
/// The editor's own part is `a_published_game_runs_without_its_project`'s.
/// Here the build is Play's, which shares the tests' build folder, since a
/// release build of the engine would take minutes.
#[test]
#[ignore = "needs cage; run with --ignored"]
fn a_copy_of_the_brick_breaker_publishes() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap();
    let state = std::env::temp_dir().join(format!("backstage-ui-brick-breaker-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let copy = state.join("My Bricks.bs2d");
    copy_folder(&repo.join("samples/brick_breaker.bs2d"), &copy);
    // The copy as it is, but with this checkout's engine for GitHub's, and
    // the crates it's tested with. Cargo reads the folders above a project's.
    let manifest = std::fs::read_to_string(copy.join("Cargo.toml")).unwrap();
    assert!(!manifest.contains("path =") && !manifest.contains("workspace"), "tied to this repository");
    let patch = |name: &str| format!("{name} = {{ path = {:?} }}\n", repo.join("crates").join(name));
    let config = format!(
        "[patch.{:?}]\n{}{}",
        env!("CARGO_PKG_REPOSITORY"),
        patch("backstage_core"),
        patch("backstage_player")
    );
    std::fs::write(private_dir(&state, ".cargo").join("config.toml"), config).unwrap();
    std::fs::copy(repo.join("Cargo.lock"), copy.join("Cargo.lock")).unwrap();

    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    let ended = move |_, event| {
        if let BuildEvent::Ended(result) = event {
            drop(tx.send(result));
        }
    };
    let mut builds = GameBuilds::default();
    builds.start(Path::new(env!("CARGO")), &copy, target, Purpose::Play, ended).unwrap();
    let game = rx.recv_timeout(Duration::from_secs(900)).unwrap().unwrap();

    let project = backstage_core::load(&copy).unwrap();
    let files = backstage_core::load_asset_files(&project, &copy).unwrap();
    let to = Destination::of(&copy, &project.publish).unwrap();
    to.write(&game.program, &backstage_core::publish(&project, &files).unwrap()).unwrap();
    std::fs::remove_dir_all(&copy).unwrap();

    let runtime_dir = RuntimeDir::new();
    let output = Command::new("timeout")
        .args(["-k5", "60", "cage", "--"])
        .arg(to.folder.join("My Bricks"))
        .args(["--frames", "30"])
        .env("XDG_RUNTIME_DIR", &runtime_dir.0)
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env("WLR_BACKENDS", "headless")
        .env("WLR_RENDERER", "pixman")
        .env("WLR_LIBINPUT_NO_DEVICES", "1")
        .env("BACKSTAGE_WGPU_FALLBACK", "1")
        .env("BACKSTAGE_AUDIO", "off")
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&state);
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "the game failed ({}):\n{log}", output.status);
    assert!(log.contains("backstage_player: using"), "no adapter line:\n{log}");
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        if path.is_dir() {
            copy_folder(&path, &to);
        } else {
            std::fs::copy(&path, &to).unwrap();
        }
    }
}

/// File → Add Game Code, then Play, which builds and runs it without asking.
/// The cargo is a stand-in: the real one would compile the engine
/// (`game_build.rs` does).
/// Unix only, for the script; cage is Linux's anyway.
#[cfg(unix)]
#[test]
#[ignore = "needs cage; run with --ignored"]
fn added_code_plays_without_asking() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    let (state, project_dir, shots) = new_project("add-code");
    let bin = private_dir(&state, "bin");
    let script = |name: &str, text: &str| {
        use std::os::unix::fs::PermissionsExt;
        let path = bin.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    };
    let game = script("game", "test -f src/game.rs && echo \"stand-in game: playing\" >&2\nexec sleep 60");
    let message = format!(
        r#"{{"reason":"compiler-artifact","target":{{"kind":["bin"],"name":"game"}},"executable":"{}"}}"#,
        game.display()
    );
    script("cargo", &format!("test -f Cargo.toml || exit 1\necho '{message}'"));
    script("rustc", "exit 1");
    let path = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(std::iter::once(bin).chain(std::env::split_paths(&path))).unwrap();

    let cache = state.join("cache");
    let env = [("XDG_CACHE_HOME", cache.to_str().unwrap()), ("PATH", path.to_str().unwrap())];
    let (passed, log) = run_editor_with_env("code", &state, &project_dir, &shots, &env);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "code smoke test failed:\n{log}");
    for step in [
        "smoke: game code added, Play",
        "player: stand-in game: playing",
        "smoke: the second player is still playing, passed",
    ] {
        assert!(log.contains(step), "no {step:?}:\n{log}");
    }
}

/// What a build shows: the strip, whose Stop is clicked, then the window
/// with every error of code that doesn't compile, copied whole.
#[test]
#[ignore = "needs cage; run with --ignored"]
fn a_build_can_be_stopped_and_its_errors_copied() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    let (state, project_dir, shots) = code_project("build", &{
        let calls: String = (0..40).map(|i| format!("    no_such_function_{i}();\n")).collect();
        format!("fn main() {{\n{calls}}}\n")
    });
    // Slow the first time only: that build is the one to stop.
    std::fs::write(
        project_dir.join("build.rs"),
        r#"fn main() {
            if !std::path::Path::new("built-before").exists() {
                std::fs::write("built-before", "").unwrap();
                std::thread::sleep(std::time::Duration::from_secs(8));
            }
            // The window scrolls past these to the first error.
            for i in 0..1000 {
                println!("cargo::warning=nothing to worry about ({i})");
            }
        }"#,
    )
    .unwrap();
    let cache = state.join("cache");
    let env = [("XDG_CACHE_HOME", cache.to_str().unwrap()), ("CARGO_NET_OFFLINE", "true")];
    let told = stand_in_code_editor(&state);
    let (passed, log) = run_editor_with_env("build", &state, &project_dir, &shots, &env);
    let told = what_it_was_told(&told);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "build smoke test failed:\n{log}");
    assert_eq!(told, format!("{0}\n{0}/src/main.rs:2\n", project_dir.display()), "{log}");
    for step in [
        "smoke: the build stopped, playing again",
        "smoke: the errors are shown, copying them",
        "smoke: the errors were copied whole, opening the first",
        "smoke: the first error opened, saving elsewhere",
        "smoke: Save As closed the errors' window, passed",
    ] {
        assert!(log.contains(step), "no {step:?}:\n{log}");
    }
}

/// Without cargo, Play says that Rust is missing.
#[test]
#[ignore = "needs cage; run with --ignored"]
fn play_says_when_rust_is_missing() {
    // Only the folders of `PATH` without cargo.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let dirs: Vec<_> = std::env::split_paths(&path).filter(|dir| !dir.join("cargo").exists()).collect();
    if !["cage", "timeout"].iter().all(|tool| dirs.iter().any(|dir| dir.join(tool).exists())) {
        eprintln!("skipping: cage is not installed, or only beside cargo");
        return;
    }
    let path = std::env::join_paths(dirs).unwrap();
    let (state, project_dir, shots) = code_project("no-rust", "fn main() {}");
    let no_home = state.join("no-cargo-home");
    let env = [("PATH", path.to_str().unwrap()), ("CARGO_HOME", no_home.to_str().unwrap())];
    let (passed, log) = run_editor_with_env("norust", &state, &project_dir, &shots, &env);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "missing Rust smoke test failed:\n{log}");
    assert!(log.contains("smoke: told that Rust is missing, passed"), "not told:\n{log}");
}

/// A double-click on a code file in the Library starts the code editor from
/// the preferences, here a stand-in that writes down what it's told. The
/// folder's name has a space.
#[test]
#[ignore = "needs cage; run with --ignored"]
fn code_opens_in_the_chosen_code_editor() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    let (state, project_dir, shots) = code_project("edit code", "fn main() {}");
    // The UI driver's commands can't have a space in a path.
    let _ = std::fs::remove_dir_all(&shots);
    let shots = shots.with_file_name("ui-edit-code-shots");
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).unwrap();
    let told = stand_in_code_editor(&state);
    let (passed, log) = run_editor("editcode", &state, &project_dir, &shots);
    let told = what_it_was_told(&told);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "edit code smoke test failed:\n{log}");
    let expected = format!("{0}\n{0}/src/main.rs:1\n", project_dir.display());
    assert_eq!(told, expected, "{log}");
}

/// Makes a code editor the user's choice that writes down what it's told, in
/// the file returned.
fn stand_in_code_editor(state: &Path) -> PathBuf {
    let (told, script) = (state.join("told"), state.join("editor.sh"));
    // Renamed when it's whole: the editor may be gone before it's written.
    let text = format!("printf '%s\\n' \"$@\" > '{0}.tmp' && mv '{0}.tmp' '{0}'", told.display());
    std::fs::write(&script, text).unwrap();
    let command = format!("sh '{}' {{folder}} {{file}}:{{line}}", script.display());
    let prefs = Preferences { code_editor: Some(CodeEditor::Command(command)), ..Default::default() };
    prefs.save_to(&private_dir(state, "config").join("backstage2d/preferences.ron")).unwrap();
    told
}

/// What the stand-in code editor wrote to `told`, once it has.
fn what_it_was_told(told: &Path) -> String {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !told.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::read_to_string(told).unwrap_or_default()
}

/// A trusted project with `main` as its game code, for the UI test `name`:
/// its scratch folder, its own folder, and one for screenshots.
fn code_project(name: &str, main: &str) -> (PathBuf, PathBuf, PathBuf) {
    let (state, project_dir, shots) = new_project(name);
    common::write_tiny_game(&project_dir, main);
    // The user said yes before: a smoke run can't answer the dialog.
    Trust::at(private_dir(&state, "config").join("backstage2d/trusted_projects.ron"))
        .set(&project_dir, true)
        .unwrap();
    (state, project_dir, shots)
}

/// The state folder, a project without code in it, and a folder for shots.
fn new_project(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    common::stage_binary();
    common::player_binary();
    let state = std::env::temp_dir().join(format!("backstage-ui-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let project_dir = state.join("code.bs2d");
    backstage_core::save(&backstage_core::sample::bounce(), &project_dir).unwrap();
    let shots = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ui-{name}-shots"));
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).unwrap();
    (state, project_dir, shots)
}

#[test]
#[ignore = "needs cage; run with --ignored"]
fn import_adds_a_composition_and_a_restarted_stage_replays_it() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    common::stage_binary();
    let state = std::env::temp_dir().join(format!("backstage-ui-import-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let project_dir = state.join("import.bs2d");
    backstage_core::save(&backstage_core::sample::bounce(), &project_dir).unwrap();
    let shots = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-import-shots");
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).unwrap();
    eprintln!("screenshots: {}", shots.display());

    let (passed, log) = run_editor("import", &state, &project_dir, &shots);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "import smoke test failed:\n{log}");
    for step in [
        "smoke: the startup project loaded, importing",
        "smoke: imported brick (12 nodes) from brick.svg",
        "smoke: imported a composition and selected its instance, killing stage",
        "smoke: the restarted stage replayed the import and matches the editor, passed",
    ] {
        assert!(log.contains(step), "no {step:?}:\n{log}");
    }
}

/// Properties' fields under a real wheel and keyboard: scrolling over a
/// number edits nothing, and Enter or Escape commits a field once and gives
/// the stage the keys back.
#[test]
#[ignore = "needs cage; run with --ignored"]
fn fields_leave_the_wheel_to_the_panel_and_give_the_keys_back() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    common::stage_binary();
    let state = std::env::temp_dir().join(format!("backstage-ui-fields-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let project_dir = state.join("fields.bs2d");
    // Lit, for its lighting fields: a page well taller than the panel.
    backstage_core::save(&backstage_core::sample::lit(), &project_dir).unwrap();
    let shots = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-fields-shots");
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).unwrap();
    eprintln!("screenshots: {}", shots.display());

    let (passed, log) = run_editor("fields", &state, &project_dir, &shots);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "fields smoke test failed:\n{log}");
    for step in ["Wheel", "FocusedWheel", "Enter", "Escape", "Title"] {
        assert!(log.contains(&format!("smoke: field input {step} did")), "no {step:?}:\n{log}");
    }
}

/// With the top menu bar shown, F10 focuses the menu bar so arrows and Enter
/// drive menus instead of editing or playing, Escape returns focus to the
/// stage without deselecting, and arrow keys nudge again afterwards.
#[test]
#[ignore = "needs cage; run with --ignored"]
fn menubar_f10_drives_menus_without_editing_the_stage() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    common::stage_binary();
    let state = std::env::temp_dir().join(format!("backstage-ui-menubar-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let project_dir = state.join("menubar.bs2d");
    backstage_core::save(&backstage_core::sample::bounce(), &project_dir).unwrap();
    let shots = Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-menubar-shots");
    let _ = std::fs::remove_dir_all(&shots);
    std::fs::create_dir_all(&shots).unwrap();
    eprintln!("screenshots: {}", shots.display());

    let (passed, log) =
        run_editor_with_env("menubar", &state, &project_dir, &shots, &[("XDG_CURRENT_DESKTOP", "KDE")]);
    let _ = std::fs::remove_dir_all(&state);
    assert!(passed, "menubar smoke test failed:\n{log}");
    for step in ["Drive", "Leave", "EscapeBar", "MouseOpenEdit", "MouseSelectAll", "KeysAfterMouse"] {
        assert!(log.contains(&format!("smoke: menubar step {step} did")), "no {step:?}:\n{log}");
    }
}
