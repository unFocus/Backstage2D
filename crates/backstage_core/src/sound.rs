//! Sounds: named project data that game code plays by name (ADR 0012).
//!
//! A [`Sound`] is FMOD's event in miniature: one or more sources picked at
//! random per play, a volume, random pitch and volume variation, a mix bus,
//! and the clock it follows. Game code never touches samples: `step`
//! records the sounds a tick plays (one-shots, as events) and the music it
//! keeps running (as world state, [`Music`]), and the player's mixer plays
//! them. The random choices belong to the mixer: they change what is heard,
//! never what happens, so they don't replay.

use crate::id::{AssetId, ClockId, SoundId};
use crate::song::Song;
use crate::synth::Synth;
use crate::time::Time;
use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sound {
    pub name: String,
    /// One is picked at random each time the sound plays.
    pub sources: Vec<SoundSource>,
    /// Linear gain, 1 as recorded.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub volume: f32,
    /// Each play is up to this many semitones higher or lower, at random.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub pitch_variation: f32,
    /// Each play's volume is up to this fraction louder or quieter, at
    /// random (0 to 1).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub volume_variation: f32,
    #[serde(default, skip_serializing_if = "Bus::is_effects")]
    pub bus: Bus,
    /// The clock it follows by resampling: slower is lower, and a paused
    /// clock or a hit-stop pauses it. A song follows it by tempo instead.
    /// `None` plays in real time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockId>,
    /// Whether music started from it loops until stopped. One-shots
    /// (`play_sound`) always play once.
    #[serde(default, skip_serializing_if = "is_false")]
    pub looping: bool,
}

impl Sound {
    /// One file at full volume on the effects bus, in real time.
    pub fn file(name: impl Into<String>, asset: AssetId) -> Self {
        Sound::of(name, SoundSource::File(asset))
    }

    /// One song as looping music, in real time.
    pub fn song(name: impl Into<String>, song: Song) -> Self {
        Sound { bus: Bus::Music, looping: true, ..Sound::of(name, SoundSource::Song(Box::new(song))) }
    }

    /// One synth at full volume on the effects bus, in real time.
    pub fn synth(name: impl Into<String>, synth: Synth) -> Self {
        Sound::of(name, SoundSource::Synth(Box::new(synth)))
    }

    fn of(name: impl Into<String>, source: SoundSource) -> Self {
        Sound {
            name: name.into(),
            sources: vec![source],
            volume: 1.0,
            pitch_variation: 0.0,
            volume_variation: 0.0,
            bus: Bus::Effects,
            clock: None,
            looping: false,
        }
    }
}

/// Where a sound's samples come from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SoundSource {
    /// A WAV, Ogg Opus, or Ogg Vorbis file: an `Audio` asset.
    File(AssetId),
    /// Sound as math, baked into samples when the movie loads.
    Synth(Box<Synth>),
    /// Notes on instruments, scheduled by beat. The sound's clock sets the
    /// tempo instead of resampling, and it must be the sound's only source.
    Song(Box<Song>),
}

/// The mix bus a sound plays on, each with its own volume in the mixer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize)]
pub enum Bus {
    #[default]
    Effects,
    Music,
}

impl Bus {
    fn is_effects(&self) -> bool {
        *self == Bus::Effects
    }
}

/// Names a piece of music game code started: its handle, kept in the game.
/// Never reused within a world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MusicId(pub u32);

impl fmt::Display for MusicId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "music {}", self.0)
    }
}

/// Music (or any long-running sound) game code started: world state, so it
/// survives scene changes and serializes with saves. The mixer plays what
/// this says, the way the renderer draws the evaluated scene.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Music {
    pub sound: SoundId,
    /// The tick it started in (`World::ticks` during that tick).
    pub started: u64,
    /// Fading out since this tick, over this much real time. The world
    /// forgets it once the fade is over. Music that isn't looping stays
    /// until stopped, silent once it ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopping: Option<(u64, Time)>,
}

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_left_out_of_files() {
        let sound = Sound::file("hit", AssetId::from_raw(1));
        let text = crate::io::to_ron_line(&sound).unwrap();
        assert_eq!(text, r#"(name:"hit",sources:[File("asset_0000000000001")])"#);
        assert_eq!(crate::io::from_ron_line::<Sound>(&text).unwrap(), sound);

        let full = Sound {
            volume: 0.5,
            pitch_variation: 2.0,
            volume_variation: 0.1,
            bus: Bus::Music,
            clock: Some(ClockId::from_raw(3)),
            looping: true,
            ..sound
        };
        let text = crate::io::to_ron_line(&full).unwrap();
        assert_eq!(crate::io::from_ron_line::<Sound>(&text).unwrap(), full);
    }

    #[test]
    fn sounds_travel_in_project_files_and_movies() {
        let mut project = crate::sample::bounce();
        let asset = AssetId::from_raw(7);
        let path = "assets/blip.wav";
        project.assets.insert(
            asset,
            crate::Asset { name: "blip".into(), path: path.into(), kind: crate::AssetKind::Audio },
        );
        project.sounds.insert(SoundId::from_raw(1), Sound { looping: true, ..Sound::file("blip", asset) });
        let files = crate::to_files(&project).unwrap();
        assert!(files.last().unwrap().1.contains("sounds:"), "in project.ron");
        assert_eq!(crate::from_files(&files).unwrap(), project);

        let bytes: crate::AssetFiles = [(asset, b"RIFF".to_vec())].into_iter().collect();
        let movie = crate::read_movie(&crate::publish(&project, &bytes).unwrap()).unwrap();
        assert_eq!(movie.project.sounds, project.sounds);
        assert_eq!(movie.files, bytes);
    }
}
