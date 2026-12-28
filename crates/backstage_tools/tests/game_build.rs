//! Play's builds of game code, with the real cargo on a program with no
//! dependencies.

mod common;

use backstage_tools::game_build::GameBuilds;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

type Built = (u64, Result<PathBuf, String>);

const TIMEOUT: Duration = Duration::from_secs(120);

/// A project folder with `main` as its `main.rs`, and its build folder.
fn project(name: &str, main: &str) -> (PathBuf, PathBuf) {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("game-build-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    let dir = root.join("game.bs2d");
    common::write_tiny_game(&dir, main);
    (dir, root.join("cache"))
}

fn start(builds: &mut GameBuilds, (dir, target): &(PathBuf, PathBuf)) -> (u64, Receiver<Built>) {
    let (tx, rx) = channel();
    let build = builds
        .start(Path::new(env!("CARGO")), dir, target, move |build, result| drop(tx.send((build, result))))
        .unwrap();
    (build, rx)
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
        let program = result.unwrap();
        assert!(program.starts_with(&project.1), "{}", program.display());
        assert!(!project.0.join("target").exists());
        let output = std::process::Command::new(program).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "it runs");
        assert!(builds.finish(build));
        assert!(!builds.finish(build), "only once");
    }
}

#[test]
fn a_compile_error_is_reported() {
    let project = project("fails", "fn main() { no_such_function(); }");
    let mut builds = GameBuilds::default();
    let (_, rx) = start(&mut builds, &project);
    let (_, result) = rx.recv_timeout(TIMEOUT).unwrap();
    let why = result.unwrap_err();
    assert!(why.contains("no_such_function") && why.contains("main.rs:1"), "{why}");
    assert!(!why.contains('\x1b'), "colour codes: {why:?}");
}

/// The build script would run for a minute; stopping the build stops it.
/// It's watched by what it writes, not by its process: in a container
/// where nothing reaps orphans, a killed one stays as a zombie.
#[test]
fn a_replaced_build_stops_and_says_nothing() {
    let slow = project("slow", "fn main() {}");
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
    let written = || std::fs::metadata(&beats).map_or(0, |m| m.len());
    let mut builds = GameBuilds::default();
    let (first, stopped) = start(&mut builds, &slow);
    let started = Instant::now();
    while written() == 0 {
        assert!(started.elapsed() < TIMEOUT, "the build script never ran");
        std::thread::sleep(Duration::from_millis(20));
    }

    let (second, rx) = start(&mut builds, &project("replaces", "fn main() {}"));
    assert!(!builds.finish(first), "a late result of the first is ignored");
    assert_eq!(builds.current(), Some(second));
    rx.recv_timeout(TIMEOUT).unwrap().1.unwrap();
    // It may take a moment to die. Then nothing more is written.
    std::thread::sleep(Duration::from_secs(1));
    let before = written();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(written(), before, "the build script still runs");
    assert!(stopped.recv_timeout(TIMEOUT).is_err(), "a stopped build says nothing");
}
