//! The player for movies without game code. See the library for options.

#![forbid(unsafe_code)]

fn main() -> anyhow::Result<()> {
    backstage_player::run(backstage_core::NoGame)
}
