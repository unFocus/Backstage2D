//! Headless smoke test: the game binary (the player with the brick
//! breaker's code and project built in) opens a window in a headless cage
//! compositor, runs 30 frames on the software adapter, and exits 0.
//!
//! `cargo test -p brick_breaker --test smoke -- --ignored`

use std::process::Command;

#[test]
#[ignore = "needs cage; run with --ignored"]
fn the_game_runs_in_a_headless_compositor() {
    if Command::new("cage").arg("-v").output().is_err() {
        eprintln!("skipping: cage is not installed");
        return;
    }
    let output = Command::new("timeout")
        .args(["-k5", "60", "cage", "--"])
        .arg(env!("CARGO_BIN_EXE_brick_breaker"))
        .args(["--frames", "30"])
        .env_remove("WAYLAND_DISPLAY")
        .env_remove("DISPLAY")
        .env("WLR_BACKENDS", "headless")
        .env("WLR_RENDERER", "pixman")
        .env("WLR_LIBINPUT_NO_DEVICES", "1")
        .env("BACKSTAGE_WGPU_FALLBACK", "1")
        .env("BACKSTAGE_AUDIO", "off")
        .output()
        .expect("running cage");
    let log = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "the game failed ({}):\n{log}", output.status);
    assert!(log.contains("backstage_player: using"), "no adapter line:\n{log}");
}
