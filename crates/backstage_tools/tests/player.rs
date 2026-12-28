//! Integration tests: Play's `Player` running stand-in player scripts (no
//! GTK, no Wayland). The real player runs in the headless UI smoke test.
//! Unix only: the stand-ins are shell scripts.
#![cfg(unix)]

mod common;

use backstage_tools::game_build::BuiltGame;
use backstage_tools::play::{Player, PlayerEvent};
use common::pid_alive;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(10);

/// A stand-in player: a shell script that gets the movie path as `$1`.
fn script(name: &str, body: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("fake-players-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

type Events = Receiver<(u64, PlayerEvent)>;

fn start(player: &mut Player, movie: &str) -> (u64, Events) {
    starting(|tx| player.start(Path::new(movie), move |run, e| drop(tx.send((run, e)))))
}

/// Starts the script `game` as a project's own game, in `folder`.
fn start_game(player: &mut Player, game: PathBuf, folder: &Path) -> (u64, Events) {
    let game = BuiltGame { program: game, libraries: Vec::new() };
    starting(|tx| {
        player.start_game(&game, folder, Path::new("/tmp/game.bs2m"), move |run, e| drop(tx.send((run, e))))
    })
}

fn starting(mut start: impl FnMut(Sender<(u64, PlayerEvent)>) -> std::io::Result<u64>) -> (u64, Events) {
    let (tx, rx) = channel();
    // A script just written can be briefly busy: another test's fork may
    // still hold its write descriptor until that child execs.
    for _ in 0..100 {
        let tx = tx.clone();
        match start(tx) {
            Ok(run) => return (run, rx),
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("starting the player: {e}"),
        }
    }
    panic!("the player script stayed busy")
}

#[test]
fn a_failing_player_is_reported_with_its_stderr() {
    let mut player = Player::new(script("fails", "echo \"Error: opening $1\" >&2; exit 3"));
    let (run, events) = start(&mut player, "/tmp/game.bs2m");
    let (exited, event) = events.recv_timeout(TIMEOUT).unwrap();
    assert_eq!(exited, run);
    assert_eq!(
        event,
        PlayerEvent::Exited {
            report: Some("The player exited with code 3.\n\nError: opening /tmp/game.bs2m".into())
        }
    );
}

#[test]
fn a_player_that_quits_normally_is_not_reported() {
    let mut player = Player::new(script("quits", "echo bye >&2"));
    let (_, events) = start(&mut player, "game.bs2m");
    assert_eq!(events.recv_timeout(TIMEOUT).unwrap().1, PlayerEvent::Exited { report: None });
}

#[test]
fn a_crashed_player_names_its_signal() {
    let mut player = Player::new(script("crashes", "kill -SEGV $$"));
    let (_, events) = start(&mut player, "game.bs2m");
    let PlayerEvent::Exited { report } = events.recv_timeout(TIMEOUT).unwrap().1;
    assert_eq!(report.as_deref(), Some("The player crashed (SIGSEGV, signal 11)."));
}

#[test]
fn playing_again_replaces_the_running_player_quietly() {
    let mut player = Player::new(script("plays", "exec sleep 30"));
    let (first, first_events) = start(&mut player, "game.bs2m");
    let (_, first_pid) = player.running().unwrap();
    let (second, second_events) = start(&mut player, "game.bs2m");
    assert_ne!(first, second);
    assert_eq!(first_events.recv_timeout(TIMEOUT).unwrap(), (first, PlayerEvent::Exited { report: None }));
    assert!(!pid_alive(first_pid), "the first player is gone");

    let (running, second_pid) = player.running().unwrap();
    assert_eq!(running, second);
    assert!(pid_alive(second_pid), "the second player runs");
    player.stop();
    assert_eq!(player.running(), None);
    assert_eq!(second_events.recv_timeout(TIMEOUT).unwrap(), (second, PlayerEvent::Exited { report: None }));
    assert!(!pid_alive(second_pid), "stop killed it");
}

#[test]
fn dropping_the_player_stops_it() {
    let mut player = Player::new(script("lingers", "exec sleep 30"));
    let (_, events) = start(&mut player, "game.bs2m");
    let (_, pid) = player.running().unwrap();
    drop(player);
    assert_eq!(events.recv_timeout(TIMEOUT).unwrap().1, PlayerEvent::Exited { report: None });
    assert!(!pid_alive(pid));
}

#[test]
fn a_game_runs_in_its_projects_folder() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("game-folder-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.canonicalize().unwrap();
    let mut player = Player::new("no-player".into());
    let game = script("tells", "echo \"$PWD $CARGO_MANIFEST_DIR\" >&2; exit 1");
    let (_, events) = start_game(&mut player, game, &folder);
    let PlayerEvent::Exited { report } = events.recv_timeout(TIMEOUT).unwrap().1;
    let told = format!("{0} {0}", folder.display());
    assert!(report.as_deref().is_some_and(|r| r.ends_with(&told)), "{report:?}, not {told}");
}

/// The process a game script started, by the number it wrote to `file`.
fn started_by_game(file: &Path) -> u32 {
    for _ in 0..500 {
        if let Some(pid) = std::fs::read_to_string(file).ok().and_then(|text| text.trim().parse().ok()) {
            return pid;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("the game started nothing")
}

/// Watched by what it writes, not by its process: in a container
/// where nothing reaps orphans, a killed one stays as a zombie.
#[test]
fn stopping_a_game_stops_what_it_started() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("game-server-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let beats = folder.join("beats");
    let mut player = Player::new("no-player".into());
    let body =
        "(i=0; while [ $i -lt 600 ]; do echo beat >> beats; sleep 0.05; i=$((i+1)); done) & exec sleep 30";
    let (_, events) = start_game(&mut player, script("serves", body), &folder);
    let written = || std::fs::metadata(&beats).map_or(0, |m| m.len());
    let started = std::time::Instant::now();
    while written() == 0 {
        assert!(started.elapsed() < TIMEOUT, "the game started nothing");
        std::thread::sleep(Duration::from_millis(10));
    }
    player.stop();
    assert_eq!(events.recv_timeout(TIMEOUT).unwrap().1, PlayerEvent::Exited { report: None });
    std::thread::sleep(Duration::from_millis(300));
    let before = written();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(written(), before, "what the game started still runs");
}

#[test]
fn a_crash_is_reported_while_something_the_game_started_runs_on() {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("game-crash-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let mut player = Player::new("no-player".into());
    let game = script("leaves", "sleep 20 & echo $! > pid; echo oh no >&2; exit 3");
    let (_, events) = start_game(&mut player, game, &folder);
    let PlayerEvent::Exited { report } = events.recv_timeout(TIMEOUT).unwrap().1;
    assert_eq!(report.as_deref(), Some("The player exited with code 3.\n\noh no"));
    let left = started_by_game(&folder.join("pid"));
    let _ = std::process::Command::new("kill").arg(left.to_string()).status();
}
