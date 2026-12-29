//! The brick breaker, playing this project: `cargo run` here, or Play in
//! the editor. Published, it plays the `game.bs2m` beside it.

#![forbid(unsafe_code)]
// A published game opens no console window on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() -> anyhow::Result<()> {
    backstage_player::run_folder(brick_breaker_project::BrickBreaker::default(), env!("CARGO_MANIFEST_DIR"))
}
