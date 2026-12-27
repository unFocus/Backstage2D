//! The recorded replays, and playing one through `step`: shared by
//! `replay.rs` (what happens, on every platform) and `replay_frames.rs` (what
//! it looks like, which needs a GPU).

use backstage_core::replay::InputLog;
use backstage_core::{InputFrame, Project, World, game, step};
use brick_breaker::*;
use std::path::{Path, PathBuf};

pub fn dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(name)
}

pub fn blessing() -> bool {
    std::env::var("BACKSTAGE_BLESS").is_ok_and(|v| v == "1")
}

/// The autopilot clearing every level.
pub const CLEAR: &str = include_str!("../replays/clear.ron");
/// Every ball lost.
pub const LOSE: &str = include_str!("../replays/lose.ron");

/// Plays a log from the game's start, showing `each` the replay after every
/// tick.
pub fn play(log: &str, mut each: impl FnMut(&Replay)) -> Replay {
    let mut replay = Replay::new();
    for frame in InputLog::from_text(log).unwrap().frames() {
        replay.step(frame);
        each(&replay);
    }
    replay
}

/// A replay in progress.
pub struct Replay {
    pub project: Project,
    pub world: World,
    pub game: BrickBreaker,
    pub scenes: Vec<(u64, String)>,
}

impl Replay {
    pub fn new() -> Self {
        let project = project();
        let mut game = BrickBreaker::default();
        let world = game::start(&project, &mut game);
        let mut replay = Replay { project, world, game, scenes: Vec::new() };
        replay.note_scene();
        replay
    }

    pub fn scene(&self) -> String {
        self.world.scene().map_or(String::new(), |id| self.project.director.states[&id].name.clone())
    }

    fn note_scene(&mut self) {
        let scene = self.scene();
        if self.scenes.last().is_none_or(|(_, last)| *last != scene) {
            self.scenes.push((self.world.ticks(), scene));
        }
    }

    pub fn step(&mut self, frame: &InputFrame) {
        step(&self.project, &mut self.world, &mut self.game, frame);
        self.note_scene();
    }
}
