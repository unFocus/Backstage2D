//! Plays this project with the game code in `game.rs`: `cargo run` here, or
//! Play in the editor.

#![forbid(unsafe_code)]

mod game;

fn main() -> anyhow::Result<()> {
    backstage_player::run_folder(game::MyGame::default(), env!("CARGO_MANIFEST_DIR"))
}
