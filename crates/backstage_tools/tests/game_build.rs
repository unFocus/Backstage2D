//! Play's and Publish's builds of game code, with the real cargo on a program with no
//! dependencies.

mod common;

use backstage_tools::game_build::{BuildEvent, BuildFailure, BuiltGame, GameBuilds, Purpose, find_cargo};
use backstage_tools::starter;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

type Built = (u64, Result<BuiltGame, BuildFailure>);

const TIMEOUT: Duration = Duration::from_secs(120);

/// A project folder with `main` as its `main.rs`, and its build folder.
fn project(name: &str, main: &str) -> (PathBuf, PathBuf) {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("game-build-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("game.bs2d");
    common::write_tiny_game(&dir, main);
    (dir, root.join("cache"))
}

fn start(builds: &mut GameBuilds, project: &(PathBuf, PathBuf)) -> (u64, Receiver<Built>) {
    start_with(Path::new(env!("CARGO")), builds, project)
}

fn start_with(
    cargo: &Path,
    builds: &mut GameBuilds,
    (dir, target): &(PathBuf, PathBuf),
) -> (u64, Receiver<Built>) {
    let (tx, rx) = channel();
    let ended = move |build, event| {
        if let BuildEvent::Ended(result) = event {
            drop(tx.send((build, result)));
        }
    };
    (builds.start(cargo, dir, target, Purpose::Play, ended).unwrap(), rx)
}

#[test]
fn a_build_gives_the_program_and_stays_out_of_the_project() {
    let project = project("works", "fn main() { println!(\"it runs\"); }");
    let mut builds = GameBuilds::default();
    // The second time cargo has nothing to do, and still names the program.
    for _ in 0..2 {
        let (build, rx) = start(&mut builds, &project);
        let (built, result) = rx.recv_timeout(TIMEOUT).unwrap();
        assert_eq!(built, build);
        let game = result.unwrap();
        assert!(game.program.starts_with(&project.1), "{}", game.program.display());
        assert!(!project.0.join("target").exists());
        // Rust's own shared library, for a game with a `dylib` crate.
        let has_std = |dir: &PathBuf| {
            let files = std::fs::read_dir(dir).into_iter().flatten().flatten();
            files.map(|f| f.file_name().to_string_lossy().into_owned()).any(|name| {
                (name.starts_with("libstd-") || name.starts_with("std-"))
                    && name.ends_with(std::env::consts::DLL_SUFFIX)
            })
        };
        assert!(game.libraries.iter().any(has_std), "{:?}", game.libraries);
        let output = game.command().output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "it runs");
        assert!(builds.finish(build));
        assert!(!builds.finish(build), "only once");
    }
}

#[test]
fn publishing_builds_an_optimized_program() {
    let (dir, target) = project("published", "fn main() { println!(\"{}\", cfg!(debug_assertions)); }");
    let mut builds = GameBuilds::default();
    for (purpose, debug) in [(Purpose::Play, "true"), (Purpose::Publish, "false")] {
        let (tx, rx) = channel();
        let ended = move |_, event| {
            if let BuildEvent::Ended(result) = event {
                drop(tx.send(result));
            }
        };
        builds.start(Path::new(env!("CARGO")), &dir, &target, purpose, ended).unwrap();
        let game = rx.recv_timeout(TIMEOUT).unwrap().unwrap();
        let output = game.command().output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), debug, "{purpose:?}");
    }
}

/// What File → Add Game Code writes, built against this checkout. It shares
/// the tests' build folder, where most of the engine is already compiled.
#[test]
fn the_starter_builds() {
    let project = project("starter", "");
    let _ = std::fs::remove_dir_all(&project.0);
    let bounce = backstage_core::sample::bounce();
    backstage_core::save(&bounce, &project.0).unwrap();
    starter::add_code(&project.0, &starter::Engine::of_this_editor().unwrap()).unwrap();
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().unwrap().to_owned();
    let mut builds = GameBuilds::default();
    let (_, rx) = start(&mut builds, &(project.0.clone(), target));
    let game = rx.recv_timeout(Duration::from_secs(900)).unwrap().1.unwrap();
    // It's the player: it knows its options, and that this isn't one.
    let output = game.command().arg("--no-such-option").output().unwrap();
    assert!(String::from_utf8_lossy(&output.stderr).contains("[--dev-keys]"), "{output:?}");
    // The versions are the ones the engine is tested with.
    let versions = |lock: &Path| -> std::collections::BTreeSet<String> {
        let text = std::fs::read_to_string(lock).unwrap();
        let external = text.split("[[package]]").filter(|package| package.contains("checksum = "));
        external.map(|package| package.lines().skip(1).take(2).collect()).collect()
    };
    let engine = versions(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.lock"));
    let game = versions(&project.0.join("Cargo.lock"));
    assert!(!game.is_empty() && game.len() < engine.len(), "cargo dropped what it doesn't use");
    assert_eq!(game.difference(&engine).collect::<Vec<_>>(), Vec::<&String>::new());
}

#[test]
fn a_compile_error_is_reported() {
    let project = project("fails", "fn main() { no_such_function(); }");
    let mut builds = GameBuilds::default();
    let (_, rx) = start(&mut builds, &project);
    let (_, result) = rx.recv_timeout(TIMEOUT).unwrap();
    let BuildFailure { output: why, workspace } = result.unwrap_err();
    assert_eq!(workspace.unwrap().canonicalize().unwrap(), project.0.canonicalize().unwrap());
    assert!(why.contains("no_such_function") && why.contains("main.rs:1"), "{why}");
    assert!(!why.contains('\x1b'), "colour codes: {why:?}");
}

/// Cargo's paths start at the workspace, which isn't always the project.
#[test]
fn a_failure_says_where_its_paths_start() {
    let project = project("fails-in-a-workspace", "fn main() { no_such_function(); }");
    let root = project.0.parent().unwrap();
    std::fs::write(root.join("Cargo.toml"), "[workspace]\nmembers = [\"game.bs2d\"]\nresolver = \"3\"\n")
        .unwrap();
    let manifest = project.0.join("Cargo.toml");
    let own = std::fs::read_to_string(&manifest).unwrap().replace("[workspace]", "");
    std::fs::write(manifest, own).unwrap();
    let mut builds = GameBuilds::default();
    let (_, rx) = start(&mut builds, &project);
    let BuildFailure { output, workspace } = rx.recv_timeout(TIMEOUT).unwrap().1.unwrap_err();
    assert_eq!(workspace.unwrap().canonicalize().unwrap(), root.canonicalize().unwrap());
    let place = Path::new("game.bs2d").join("src").join("main.rs");
    assert!(output.contains(&format!("--> {}:1", place.display())), "{output}");
}

/// The first error matters most, and a tail would lose it.
#[test]
fn a_long_report_is_whole() {
    let calls: String = (0..40).map(|i| format!("    no_such_function_{i}();\n")).collect();
    let project = project("fails-at-length", &format!("fn main() {{\n{calls}}}\n"));
    let mut builds = GameBuilds::default();
    let (_, rx) = start(&mut builds, &project);
    let why = rx.recv_timeout(TIMEOUT).unwrap().1.unwrap_err().output;
    assert!(why.lines().count() > 100, "{why}");
    for i in 0..40 {
        assert!(why.contains(&format!("no_such_function_{i}`")), "no error {i}:\n{why}");
    }
}

#[test]
fn a_build_says_what_it_compiles() {
    let (dir, target) = project("progress", "fn main() {}");
    let mut builds = GameBuilds::default();
    let (tx, rx) = channel();
    let cargo = Path::new(env!("CARGO"));
    let emit = move |build, event| drop(tx.send((build, event)));
    let build = builds.start(cargo, &dir, &target, Purpose::Play, emit).unwrap();
    assert_eq!(rx.recv_timeout(TIMEOUT).unwrap(), (build, BuildEvent::Compiling("tiny_game".into())));
    assert!(matches!(rx.recv_timeout(TIMEOUT).unwrap(), (_, BuildEvent::Ended(Ok(_)))));
}

/// A project whose build script would run for a minute, and the file it
/// keeps writing to. It's watched by what it writes, not by its process: in
/// a container where nothing reaps orphans, a killed one stays as a zombie.
fn slow_project(name: &str) -> ((PathBuf, PathBuf), PathBuf) {
    let slow = project(name, "fn main() {}");
    let beats = slow.0.join("beats");
    std::fs::write(
        slow.0.join("build.rs"),
        "use std::io::Write;
        fn main() {
            let mut beats = std::fs::File::create(\"beats\").unwrap();
            for _ in 0..1200 {
                beats.write_all(b\".\").unwrap();
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }",
    )
    .unwrap();
    (slow, beats)
}

fn written(beats: &Path) -> u64 {
    std::fs::metadata(beats).map_or(0, |m| m.len())
}

fn wait_for_the_build_script(beats: &Path) {
    let started = Instant::now();
    while written(beats) == 0 {
        assert!(started.elapsed() < TIMEOUT, "the build script never ran");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn assert_the_build_script_stopped(beats: &Path) {
    // It may take a moment to die. Then nothing more is written.
    std::thread::sleep(Duration::from_secs(1));
    let before = written(beats);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(written(beats), before, "the build script still runs");
}

#[test]
fn stopping_a_build_stops_what_it_runs() {
    let (slow, beats) = slow_project("stopped");
    let mut builds = GameBuilds::default();
    let (build, rx) = start(&mut builds, &slow);
    wait_for_the_build_script(&beats);
    builds.stop();
    assert_eq!(builds.current(), None);
    assert!(!builds.finish(build));
    assert_the_build_script_stopped(&beats);
    assert!(rx.recv_timeout(TIMEOUT).is_err(), "a stopped build says nothing of its end");
}

#[test]
fn a_replaced_build_stops_and_says_nothing() {
    let (slow, beats) = slow_project("slow");
    let mut builds = GameBuilds::default();
    let (first, stopped) = start(&mut builds, &slow);
    wait_for_the_build_script(&beats);

    let (second, rx) = start(&mut builds, &project("replaces", "fn main() {}"));
    assert!(!builds.finish(first), "a late result of the first is ignored");
    assert_eq!(builds.current(), Some(second));
    rx.recv_timeout(TIMEOUT).unwrap().1.unwrap();
    assert_the_build_script_stopped(&beats);
    assert!(stopped.recv_timeout(TIMEOUT).is_err(), "a stopped build says nothing");
}

/// As a crate that bundles an SDK does.
#[cfg(unix)]
#[test]
fn a_game_finds_the_shared_library_its_build_script_made() {
    let project = project(
        "library",
        "unsafe extern \"C\" { fn lives() -> i32; }
        fn main() { println!(\"{} lives\", unsafe { lives() }); }",
    );
    std::fs::write(
        project.0.join("lives.rs"),
        "#[unsafe(no_mangle)] pub extern \"C\" fn lives() -> i32 { 3 }",
    )
    .unwrap();
    std::fs::write(
        project.0.join("build.rs"),
        "fn main() {
            let out = std::env::var(\"OUT_DIR\").unwrap();
            let args = [\"--edition=2024\", \"--crate-type=cdylib\", \"lives.rs\", \"--out-dir\", &out];
            let rustc = std::env::var(\"RUSTC\").unwrap();
            assert!(std::process::Command::new(rustc).args(args).status().unwrap().success());
            println!(\"cargo:rustc-link-search=native={out}\");
            println!(\"cargo:rustc-link-lib=dylib=lives\");
        }",
    )
    .unwrap();
    let mut builds = GameBuilds::default();
    let (_, rx) = start(&mut builds, &project);
    let game = rx.recv_timeout(TIMEOUT).unwrap().1.unwrap();
    let output = game.command().output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout), "3 lives\n", "{output:?}");
}

/// This test runs under cargo, as an editor started by `cargo run` does.
#[test]
fn the_projects_own_toolchain_is_used() {
    let cargo = find_cargo().unwrap();
    let rustup = cargo.with_file_name(format!("rustup{}", std::env::consts::EXE_SUFFIX));
    if !rustup.is_file() {
        eprintln!("skipping: {} isn't rustup's", cargo.display());
        return;
    }
    let project = project("toolchain", "fn main() {}");
    std::fs::write(project.0.join("rust-toolchain.toml"), "[toolchain]\nchannel = \"no-such-toolchain\"\n")
        .unwrap();
    let mut builds = GameBuilds::default();
    let (_, rx) = start_with(&cargo, &mut builds, &project);
    let why = rx.recv_timeout(TIMEOUT).unwrap().1.unwrap_err().output;
    assert!(why.contains("no-such-toolchain"), "{why}");
}
