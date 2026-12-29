//! Headless smoke test of a published game: the program with `game.bs2m`
//! beside it, away from its project (this crate has none), opens a window in
//! a headless cage compositor, plays 30 frames on the software adapter, and
//! exits 0.
//!
//! `cargo test -p starter --test smoke -- --ignored`

use std::path::Path;
use std::process::{Command, Output};

fn play(program: &Path) -> Output {
    Command::new("timeout")
        .args(["-k5", "60", "cage", "--"])
        .arg(program)
        .args(["--frames", "30"])
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env("WLR_BACKENDS", "headless")
        .env("WLR_RENDERER", "pixman")
        .env("WLR_LIBINPUT_NO_DEVICES", "1")
        .env("BACKSTAGE_WGPU_FALLBACK", "1")
        .env("BACKSTAGE_AUDIO", "off")
        .output()
        .expect("running cage")
}

#[test]
#[ignore = "needs cage; run with --ignored"]
fn a_published_game_plays_the_movie_beside_it() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("published game");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let program = dir.join("my game");
    std::fs::copy(env!("CARGO_BIN_EXE_starter"), &program).unwrap();

    // Without the movie there's nothing to play: this crate has no project.
    let output = play(&program);
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "it played something else:\n{log}");

    let sample = concat!(env!("CARGO_MANIFEST_DIR"), "/../../samples/bounce.bs2m");
    std::fs::copy(sample, dir.join("game.bs2m")).unwrap();
    let output = play(&program);
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "the game failed ({}):\n{log}", output.status);
    assert!(log.contains("backstage_player: using"), "no adapter line:\n{log}");
}
