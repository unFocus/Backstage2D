//! Integration tests: Play's `Player` running stand-in player scripts (no
//! GTK, no Wayland). The real player runs in the headless UI smoke test.

use backstage_tools::play::{Player, PlayerEvent};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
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

fn start(player: &mut Player, movie: &str) -> (u64, Receiver<(u64, PlayerEvent)>) {
    let (tx, rx) = channel();
    // A script just written can be briefly busy: another test's fork may
    // still hold its write descriptor until that child execs.
    for _ in 0..100 {
        let tx = tx.clone();
        match player.start(Path::new(movie), move |run, e| drop(tx.send((run, e)))) {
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
    assert!(!Path::new(&format!("/proc/{first_pid}")).exists(), "the first player is gone");

    let (running, second_pid) = player.running().unwrap();
    assert_eq!(running, second);
    assert!(Path::new(&format!("/proc/{second_pid}")).exists(), "the second player runs");
    player.stop();
    assert_eq!(player.running(), None);
    assert_eq!(second_events.recv_timeout(TIMEOUT).unwrap(), (second, PlayerEvent::Exited { report: None }));
    assert!(!Path::new(&format!("/proc/{second_pid}")).exists(), "stop killed it");
}

#[test]
fn dropping_the_player_stops_it() {
    let mut player = Player::new(script("lingers", "exec sleep 30"));
    let (_, events) = start(&mut player, "game.bs2m");
    let (_, pid) = player.running().unwrap();
    drop(player);
    assert_eq!(events.recv_timeout(TIMEOUT).unwrap().1, PlayerEvent::Exited { report: None });
    assert!(!Path::new(&format!("/proc/{pid}")).exists());
}
