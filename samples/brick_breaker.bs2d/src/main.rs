//! The brick breaker, playing this project: `cargo run` here, or Play in
//! the editor. Its code is in `games/brick_breaker`.

#![forbid(unsafe_code)]

fn main() -> anyhow::Result<()> {
    backstage_player::run_folder(brick_breaker::BrickBreaker::default(), env!("CARGO_MANIFEST_DIR"))
}
