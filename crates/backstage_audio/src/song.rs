//! Songs, baked for the mixer (ADR 0012, stage 3): each distinct note an
//! instrument plays (its pitch and length) is baked once with
//! [`crate::synth::bake`], and the song becomes a list of onsets in beats
//! that the mixer's sequencers walk, so notes start on the beat however fast
//! the song's clock runs and keep their pitch.

use crate::decode::Clip;
use crate::mixer::RATE;
use crate::synth::bake;
use backstage_core::{Note, Song, Time};
use std::collections::BTreeMap;

/// A song as the mixer plays it.
#[derive(Debug, Clone, PartialEq)]
pub struct BankSong {
    /// One per distinct note.
    pub clips: Vec<Clip>,
    /// In order of time.
    pub onsets: Vec<Onset>,
    /// The song's length in beats, where a looping song starts over.
    pub length: f64,
    /// Beats an output frame at a clock rate of 1.
    pub beats_per_frame: f64,
}

/// A note starting: a clip of [`BankSong::clips`] at a gain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Onset {
    pub beat: f64,
    pub clip: usize,
    pub gain: f32,
}

/// Bakes `song`, which must be valid (see `Song::problem`).
pub fn bake_song(song: &Song) -> BankSong {
    let mut clips = Vec::new();
    let mut baked: BTreeMap<(usize, Note, Time), usize> = BTreeMap::new();
    let onsets = song
        .notes()
        .into_iter()
        .map(|n| {
            let clip = *baked.entry((n.instrument, n.note, n.gate)).or_insert_with(|| {
                clips.push(bake(&song.instruments[n.instrument].play(n.note, n.gate)));
                clips.len() - 1
            });
            Onset { beat: n.at, clip, gain: n.gain }
        })
        .collect();
    BankSong { clips, onsets, length: song.length(), beats_per_frame: song.tempo as f64 / 60.0 / RATE as f64 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::{Beats, Envelope, Instrument, Part, Pattern, Pitch, SongNote, Synth, Voice, Wave};

    fn note(at: u32, length: Beats, name: &str) -> SongNote {
        SongNote { at: Beats::whole(at), length, note: name.parse().unwrap(), velocity: 1.0 }
    }

    fn song(percussive: bool) -> Song {
        let envelope =
            Envelope { attack: Time::from_ratio(1, 100), hold: Time::ZERO, decay: Time::from_ratio(1, 10) };
        let synth = Synth::voice(Voice::new(Wave::Sine, Pitch::Note("A4".parse().unwrap()), envelope));
        let half = Beats::new(1, 2).unwrap();
        Song {
            tempo: 120.0,
            instruments: vec![Instrument {
                name: "i".into(),
                synth,
                root: "A4".parse().unwrap(),
                percussive,
            }],
            patterns: vec![Pattern {
                name: "p".into(),
                length: Beats::whole(4),
                notes: vec![
                    note(0, half, "A4"),
                    note(1, half, "A5"),
                    note(2, half, "A4"),
                    note(3, Beats::whole(1), "A4"),
                ],
            }],
            parts: vec![Part { instrument: "i".into(), volume: 0.5, patterns: vec!["p".into()] }],
        }
    }

    /// Zero crossings a second in the clip's first 0.2 s.
    fn hz(clip: &Clip) -> f64 {
        let n = (RATE / 5) as usize;
        let s = &clip.samples[..n];
        let crossings = s.windows(2).filter(|w| (w[0] < 0.0) != (w[1] < 0.0)).count();
        crossings as f64 / 2.0 / 0.2
    }

    #[test]
    fn each_distinct_note_bakes_once() {
        let baked = bake_song(&song(false));
        assert_eq!(baked.clips.len(), 3, "A4 for half a beat, A5, and A4 for a beat");
        let clips: Vec<usize> = baked.onsets.iter().map(|o| o.clip).collect();
        assert_eq!(clips, [0, 1, 0, 2]);
        let beats: Vec<f64> = baked.onsets.iter().map(|o| o.beat).collect();
        assert_eq!(beats, [0.0, 1.0, 2.0, 3.0]);
        assert!(baked.onsets.iter().all(|o| o.gain == 0.5));
        assert_eq!(baked.length, 4.0);
        assert_eq!(baked.beats_per_frame * RATE as f64, 2.0, "120 beats a minute");
    }

    #[test]
    fn notes_sound_at_their_pitch_for_their_length() {
        let baked = bake_song(&song(false));
        // Half a beat at 120 is 0.25 s, then the decay.
        assert_eq!(baked.clips[0].frames(), RATE as usize * 35 / 100);
        assert_eq!(baked.clips[2].frames(), RATE as usize * 60 / 100);
        assert!((hz(&baked.clips[0]) - 440.0).abs() < 10.0, "{}", hz(&baked.clips[0]));
        assert!((hz(&baked.clips[1]) - 880.0).abs() < 10.0, "{}", hz(&baked.clips[1]));
        let drums = bake_song(&song(true));
        assert_eq!(drums.clips.len(), 2, "lengths don't matter to percussion");
        assert_eq!(drums.clips[0].frames(), RATE as usize * 11 / 100, "as written");
    }
}
