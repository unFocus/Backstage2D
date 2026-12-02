//! Recorded input, and what a replay of it checks (ADR 0008: "each template
//! ships with recorded input replays, checked by a world-state hash and
//! golden frames").
//!
//! An [`InputLog`] is the [`InputFrame`] of every tick in order. The same
//! project, game, and log give the same world (determinism), so a replay is
//! the log played through `step` from the game's start. Runs of identical
//! frames are stored once with their length, so idle stretches stay short.
//! On disk it's RON, one `(ticks, frame)` run per line:
//!
//! ```text
//! [
//!     (40,()),
//!     (1,(held:[Key("Enter")],pressed:[Key("Enter")])),
//! ]
//! ```
//!
//! [`state_hash`] condenses a world and its game's state into one number
//! for a replay test to compare.

use crate::fnv::Fnv1a;
use crate::input::InputFrame;
use crate::io;
use crate::world::World;
use serde::Serialize;
use std::path::Path;

/// Every tick's input, in order, as runs of identical frames.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputLog {
    /// Each run: how many ticks (never zero), and the frame of each.
    runs: Vec<(u32, InputFrame)>,
}

#[derive(Debug, thiserror::Error)]
pub enum LogError {
    #[error("reading the input log: {0}")]
    Io(#[from] std::io::Error),
    #[error("the input log isn't a list of (ticks, frame) runs: {0}")]
    Parse(#[from] ron::error::SpannedError),
    #[error("the input log's run {0} lasts no ticks")]
    EmptyRun(usize),
}

impl InputLog {
    /// Adds the next tick's frame.
    pub fn push(&mut self, frame: InputFrame) {
        match self.runs.last_mut() {
            Some((n, last)) if *last == frame && *n < u32::MAX => *n += 1,
            _ => self.runs.push((1, frame)),
        }
    }

    /// How many ticks it covers.
    pub fn ticks(&self) -> u64 {
        self.runs.iter().map(|&(n, _)| u64::from(n)).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// Each tick's frame, in order.
    pub fn frames(&self) -> impl Iterator<Item = &InputFrame> {
        self.runs.iter().flat_map(|(n, frame)| std::iter::repeat_n(frame, *n as usize))
    }

    /// The log as text: a RON list, one run per line.
    pub fn to_text(&self) -> String {
        let mut text = String::from("[\n");
        for run in &self.runs {
            text.push_str("    ");
            text.push_str(&io::to_ron_line(run).expect("input frames always serialize"));
            text.push_str(",\n");
        }
        text.push_str("]\n");
        text
    }

    /// Reads [`Self::to_text`]'s form. Neighbouring runs of the same frame
    /// are joined, so a log reads back to what pushing its frames gives.
    pub fn from_text(text: &str) -> Result<Self, LogError> {
        let runs: Vec<(u32, InputFrame)> = io::from_ron_line(text)?;
        let mut log = InputLog::default();
        for (index, (n, frame)) in runs.into_iter().enumerate() {
            if n == 0 {
                return Err(LogError::EmptyRun(index));
            }
            match log.runs.last_mut() {
                Some((m, last)) if *last == frame && m.checked_add(n).is_some() => *m += n,
                _ => log.runs.push((n, frame)),
            }
        }
        Ok(log)
    }

    pub fn load(path: &Path) -> Result<Self, LogError> {
        Self::from_text(&std::fs::read_to_string(path)?)
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        std::fs::write(path, self.to_text())
    }
}

impl FromIterator<InputFrame> for InputLog {
    fn from_iter<I: IntoIterator<Item = InputFrame>>(frames: I) -> Self {
        let mut log = InputLog::default();
        for frame in frames {
            log.push(frame);
        }
        log
    }
}

/// Plays a log back one frame at a time, owning it (what the player holds
/// while it replays).
#[derive(Debug, Clone, Default)]
pub struct Playback {
    log: InputLog,
    run: usize,
    /// Ticks already played from `run`.
    used: u32,
}

impl Playback {
    pub fn new(log: InputLog) -> Self {
        Self { log, run: 0, used: 0 }
    }

    /// Whether every frame has been played.
    pub fn is_done(&self) -> bool {
        self.run >= self.log.runs.len()
    }
}

impl Iterator for Playback {
    type Item = InputFrame;

    fn next(&mut self) -> Option<InputFrame> {
        let (n, frame) = self.log.runs.get(self.run)?;
        let frame = frame.clone();
        self.used += 1;
        if self.used >= *n {
            self.run += 1;
            self.used = 0;
        }
        Some(frame)
    }
}

/// A 64-bit hash of a world and its game's state: FNV-1a over their
/// canonical RON, so it's the same on every platform and run, and changes
/// with anything either would save.
pub fn state_hash<G: Serialize>(world: &World, game: &G) -> u64 {
    let mut h = Fnv1a::default();
    h.write(io::to_ron_line(world).expect("worlds always serialize").as_bytes());
    h.write(&[0]);
    h.write(io::to_ron_line(game).expect("game state must serialize").as_bytes());
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Binding, InputEvent, InputState, Key};
    use crate::{Vec2, sample};

    /// Idle, Enter tapped, idle, the pointer moving, held right.
    fn frames() -> Vec<InputFrame> {
        let mut keys = InputState::default();
        (0..100u32)
            .map(|t| {
                match t {
                    10 => keys.apply(InputEvent::KeyDown(Key::Enter)),
                    11 => keys.apply(InputEvent::KeyUp(Key::Enter)),
                    20..30 => keys.apply(InputEvent::PointerMoved(Vec2::new(t as f32 * 1.5, 7.25))),
                    40 => keys.apply(InputEvent::KeyDown(Key::ArrowRight)),
                    _ => {}
                }
                keys.take_frame()
            })
            .collect()
    }

    #[test]
    fn runs_collapse_and_expand_back_exactly() {
        let frames = frames();
        let log: InputLog = frames.iter().cloned().collect();
        assert_eq!(log.ticks(), 100);
        assert!(log.runs.len() < 20, "idle and held stretches are one run each: {}", log.runs.len());
        assert_eq!(log.runs[0], (10, InputFrame::default()));
        assert_eq!(log.frames().cloned().collect::<Vec<_>>(), frames);
        assert_eq!(Playback::new(log).collect::<Vec<_>>(), frames, "played back the same");
    }

    #[test]
    fn a_log_round_trips_through_text() {
        let log: InputLog = frames().into_iter().collect();
        let text = log.to_text();
        assert!(text.starts_with("[\n    (10,()),\n"), "{text}");
        assert_eq!(text.lines().count(), log.runs.len() + 2, "one run a line");
        assert_eq!(InputLog::from_text(&text).unwrap(), log);
    }

    #[test]
    fn reading_joins_neighbouring_runs_and_refuses_empty_ones() {
        let log = InputLog::from_text(r#"[(2, ()), (3, ()), (1, (held: [Key("Enter")]))]"#).unwrap();
        assert_eq!(log.runs.len(), 2);
        assert_eq!(log.ticks(), 6);
        assert_eq!(log.frames().nth(5).unwrap().held.iter().collect::<Vec<_>>(), [&Binding::Key(Key::Enter)]);
        assert!(matches!(InputLog::from_text("[(1, ()), (0, ())]"), Err(LogError::EmptyRun(1))));
        assert!(matches!(InputLog::from_text("(frames: [])"), Err(LogError::Parse(_))));
        assert_eq!(InputLog::from_text("[]").unwrap(), InputLog::default());
    }

    #[test]
    fn playback_ends_and_says_so() {
        let mut playback = Playback::new(InputLog::from_text("[(2, ())]").unwrap());
        assert!(!playback.is_done());
        assert_eq!(playback.by_ref().count(), 2);
        assert!(playback.is_done());
        assert_eq!(playback.next(), None);
        assert!(Playback::default().is_done());
    }

    #[test]
    fn the_state_hash_is_stable_and_changes_with_the_world_or_the_game() {
        let project = sample::scenes();
        let world = World::start(&project);
        let hash = state_hash(&world, &1u32);
        assert_eq!(hash, state_hash(&World::start(&project), &1u32), "the same every time");
        assert_ne!(hash, state_hash(&world, &2u32), "the game's state counts");
        let mut moved = world.clone();
        moved.advance(project.tick());
        assert_ne!(hash, state_hash(&moved, &1u32), "and the world's");
    }
}
