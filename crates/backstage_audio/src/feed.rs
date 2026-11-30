//! From the world to the mixer: after each `step`, the tick's sound as
//! [`Message`]s (the player sends a frame's [`Message::Frame`] before
//! them). One-shots are the tick's events; music is world state, so
//! the feed sends what changed since the last tick; and each clock's rate is
//! how far it moved over the tick, which captures parents, ramps, pauses,
//! and hit-stops exactly, with no clock API of its own.

use crate::mixer::Message;
use backstage_core::{ClockId, Music, MusicId, Project, Time, World};
use std::collections::BTreeMap;

/// What the mixer was last told.
#[derive(Debug, Clone, Default)]
pub struct Feed {
    music: BTreeMap<MusicId, Music>,
    clocks: BTreeMap<ClockId, Time>,
}

impl Feed {
    /// For a world about to run its first tick (or any tick: music already
    /// playing in it starts with the next one).
    pub fn new(world: &World) -> Self {
        Feed { music: BTreeMap::new(), clocks: world.clocks().iter().map(|(&id, c)| (id, c.now())).collect() }
    }

    /// The messages for the tick `step` just ran on `world`.
    pub fn tick(&mut self, project: &Project, world: &World) -> Vec<Message> {
        let tick = world.ticks().saturating_sub(1);
        let mut out = Vec::new();
        let length = project.tick().flicks() as f64;
        for (&clock, state) in world.clocks() {
            let before = self.clocks.insert(clock, state.now()).unwrap_or(state.now());
            let rate = if length > 0.0 { (state.now() - before).flicks() as f64 / length } else { 1.0 };
            out.push(Message::Rate { tick, clock, rate: rate as f32 });
        }
        out.extend(world.sounds_played().iter().map(|&sound| Message::Play { tick, sound }));
        for (&id, music) in world.music() {
            let before = self.music.get(&id);
            if before.is_none() {
                out.push(Message::StartMusic { tick, id, sound: music.sound });
            }
            if let Some((_, fade)) = music.stopping
                && before.is_none_or(|b| b.stopping.is_none())
            {
                out.push(Message::StopMusic { tick, id, fade });
            }
        }
        // Gone without a fade we sent: stopped at once this tick.
        for (&id, music) in &self.music {
            if !world.music().contains_key(&id) && music.stopping.is_none() {
                out.push(Message::StopMusic { tick, id, fade: Time::ZERO });
            }
        }
        self.music.clone_from(world.music());
        out
    }
}
