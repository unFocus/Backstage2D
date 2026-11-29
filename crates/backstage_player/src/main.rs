//! The player for movies without game code. See the library for options.

fn main() -> anyhow::Result<()> {
    backstage_player::run(backstage_core::NoGame)
}
