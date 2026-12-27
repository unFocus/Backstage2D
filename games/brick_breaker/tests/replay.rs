//! Recorded input replays (ADR 0008's replay tier): each log in
//! `tests/replays/` played through `step` from the game's start must give
//! what its `.expect.ron` says: the tick count, each scene change, the
//! score, lives, and outcome, and a hash of the whole world and game state
//! along the way and at the end. What they look like is `replay_frames.rs`.
//!
//! The same input must give the same game everywhere, so this runs without a
//! GPU on every platform, and on `wasm32` under Node (`scripts/check.sh`). A
//! platform that differs has a bug; it never gets expectations of its own.
//!
//! `BACKSTAGE_BLESS=1 cargo test -p brick_breaker --test replay` rewrites
//! the expectations, never the inputs. New replays come from
//! `cargo run -p brick_breaker -- --record <file>` (real play) or
//! `cargo run -p brick_breaker --example autopilot`.

mod replaying;

use backstage_core::replay::{InputLog, state_hash};
use replaying::*;
use serde::{Deserialize, Serialize};

const CLEAR_EXPECTED: &str = include_str!("replays/clear.expect.ron");
const LOSE_EXPECTED: &str = include_str!("replays/lose.expect.ron");

/// How often a replay's hash is noted on the way.
const EVERY: u64 = 500;

/// What a replay must come to.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Expected {
    ticks: u64,
    /// Each scene entered, with the ticks run when it was.
    scenes: Vec<(u64, String)>,
    /// The last game's score and lives, and whether it cleared the board.
    score: u32,
    lives: u32,
    cleared: bool,
    /// `state_hash` of the world and game at the end, in hex.
    hash: String,
    /// The hash every [`EVERY`] ticks, to say where a replay first differs on
    /// a platform there's no debugging on.
    along: Vec<(u64, String)>,
}

fn hash(replay: &Replay) -> String {
    format!("{:016x}", state_hash(&replay.world, &replay.game))
}

fn read(expected: &str) -> Expected {
    backstage_core::io::from_ron_line(expected).unwrap()
}

/// Plays `name`'s log, checking it against its expectation (or blessing
/// one).
fn check_replay(name: &str, log: &str, expected: &str) {
    let mut along = Vec::new();
    let end = play(log, |r| {
        if r.world.ticks().is_multiple_of(EVERY) {
            along.push((r.world.ticks(), hash(r)));
        }
    });
    let actual = Expected {
        ticks: end.world.ticks(),
        scenes: end.scenes.clone(),
        score: end.game.score,
        lives: end.game.lives,
        cleared: end.game.cleared,
        hash: hash(&end),
        along,
    };
    if blessing() {
        let path = dir("replays").join(format!("{name}.expect.ron"));
        std::fs::write(&path, backstage_core::io::to_ron_line(&actual).unwrap() + "\n").unwrap();
        eprintln!("blessed {}", path.display());
        return;
    }
    let expected = read(expected);
    if let Some(((tick, _), _)) = actual.along.iter().zip(&expected.along).find(|(a, e)| a != e) {
        panic!(
            "{name}: the replay first went differently in the {EVERY} ticks up to {tick} \
             (bless if that's intended)\n  now: {actual:?}\n  was: {expected:?}"
        );
    }
    assert_eq!(actual, expected, "{name}: the replay went differently (bless if that's intended)");
}

/// Reads the folder, which `wasm32` can't.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn every_checked_in_replay_has_a_test() {
    let mut names: Vec<_> = std::fs::read_dir(dir("replays"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| !n.ends_with(".expect.ron"))
        .collect();
    names.sort();
    assert_eq!(names, ["clear.ron", "lose.ron"], "add a test for each new replay");
}

#[test]
fn the_clear_replay_clears_every_level() {
    check_replay("clear", CLEAR, CLEAR_EXPECTED);
}

#[test]
fn the_lose_replay_loses_every_ball() {
    check_replay("lose", LOSE, LOSE_EXPECTED);
}

/// What the expectations say, read by eye: the replays do what their names
/// say, whatever the hash.
#[test]
fn the_expectations_say_what_the_replays_do() {
    let scenes = |e: &Expected| e.scenes.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>().join(" → ");
    let clear = read(CLEAR_EXPECTED);
    assert!(clear.cleared);
    assert_eq!(scenes(&clear), "Title → Solas → Muir → Tine → Over → Title");
    let lose = read(LOSE_EXPECTED);
    assert!(!lose.cleared);
    assert_eq!(lose.lives, 0);
    assert_eq!(scenes(&lose), "Title → Solas → Over → Title");
    // Over goes back by itself after 6 s when nobody presses anything.
    let (over, title) = (lose.scenes[2].0, lose.scenes[3].0);
    assert_eq!(title - over, 360);
}

/// A replay is only a test if the game is deterministic: the same log twice
/// gives the same hash at every tick.
#[test]
fn replaying_twice_gives_the_same_state_every_tick() {
    let log = InputLog::from_text(LOSE).unwrap();
    let (mut a, mut b) = (Replay::new(), Replay::new());
    for frame in log.frames() {
        a.step(frame);
        b.step(frame);
        assert_eq!(state_hash(&a.world, &a.game), state_hash(&b.world, &b.game), "tick {}", a.world.ticks());
    }
}
