//! Plays this project with the game code in `game.rs`: `cargo run` here, or
//! Play in the editor. Published, it plays the `game.bs2m` beside it.

#![forbid(unsafe_code)]
// A published game opens no console window on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod game;

fn main() -> anyhow::Result<()> {
    backstage_player::run_folder(game::MyGame::default(), env!("CARGO_MANIFEST_DIR"))
}
