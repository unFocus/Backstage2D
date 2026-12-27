//! The brick breaker: the player with this game's code and project built
//! in. `cargo run -p brick_breaker [-- project.bs2d] [player options]`.

#![forbid(unsafe_code)]

fn main() -> anyhow::Result<()> {
    backstage_player::run_project(
        brick_breaker::BrickBreaker::default(),
        brick_breaker::project(),
        brick_breaker::asset_files(),
    )
}
