//! Synths: sound as math (ADR 0012, stage 2).
//!
//! A [`Synth`] is a sound source described by parameters rather than
//! samples, about sfxr's size: each [`Voice`] is an oscillator with an
//! envelope, a pitch sweep and vibrato, and low- and high-pass filters, and
//! a synth sums its voices (a tone and a noise click, say). Times are
//! [`Time`] and pitches Hz or notes, so a synth doesn't depend on the sample
//! rate. The player bakes synths into samples when a movie loads
//! (`backstage_audio::synth`), so playing one costs the same as playing a
//! file. This module is only the data and its checks.

use crate::time::Time;
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// The longest a voice may last, delay included: bounds load time and
/// memory.
pub const MAX_VOICE: Time = Time::from_secs(10);
/// The pitch range a voice may use (and its filters' cutoffs), in Hz.
pub const MIN_HZ: f32 = 1.0;
pub const MAX_HZ: f32 = 20_000.0;

/// Voices summed into one sound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Synth {
    pub voices: Vec<Voice>,
}

impl Synth {
    /// A synth of one voice.
    pub fn voice(voice: Voice) -> Self {
        Synth { voices: vec![voice] }
    }

    /// How long it sounds: its longest voice, delay included.
    pub fn duration(&self) -> Time {
        self.voices.iter().map(Voice::duration).max().unwrap_or(Time::ZERO)
    }

    /// Why it can't be baked, if it can't.
    pub fn problem(&self) -> Option<&'static str> {
        if self.voices.is_empty() {
            return Some("a synth needs at least one voice");
        }
        self.voices.iter().find_map(Voice::problem)
    }
}

/// One oscillator, shaped by an envelope and filtered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Voice {
    pub wave: Wave,
    /// Where it starts. For noise, how often the value changes.
    pub pitch: Pitch,
    /// Where it glides to by the end of the envelope, evenly in semitones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sweep: Option<Pitch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vibrato: Option<Vibrato>,
    #[serde(default)]
    pub envelope: Envelope,
    /// Cutoff in Hz of a two-pole low-pass (Butterworth).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_pass: Option<f32>,
    /// Cutoff in Hz of a two-pole high-pass (Butterworth).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub high_pass: Option<f32>,
    /// Linear gain; the waves peak at ±1.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub volume: f32,
    /// Silence before it starts.
    #[serde(default, skip_serializing_if = "is_zero_time")]
    pub delay: Time,
    /// Seeds the noise, so one synth always bakes the same. Two noise
    /// voices with the same seed in one synth still differ.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub seed: u32,
}

impl Voice {
    /// A voice of `wave` at `pitch`, sounding at full volume for `envelope`.
    pub fn new(wave: Wave, pitch: Pitch, envelope: Envelope) -> Self {
        Voice {
            wave,
            pitch,
            sweep: None,
            vibrato: None,
            envelope,
            low_pass: None,
            high_pass: None,
            volume: 1.0,
            delay: Time::ZERO,
            seed: 0,
        }
    }

    pub fn duration(&self) -> Time {
        self.delay + self.envelope.duration()
    }

    fn problem(&self) -> Option<&'static str> {
        let e = &self.envelope;
        if [self.delay, e.attack, e.hold, e.decay].iter().any(|t| t.is_negative()) {
            return Some("times can't be negative");
        }
        if e.duration() == Time::ZERO {
            return Some("a voice's envelope must last some time");
        }
        // Compared in seconds so huge times can't overflow.
        if self.delay.as_secs_f64() + e.duration().as_secs_f64() > MAX_VOICE.as_secs_f64() {
            return Some("a voice lasts at most 10 s");
        }
        let in_range = |hz: f32| hz.is_finite() && (MIN_HZ..=MAX_HZ).contains(&hz);
        if !in_range(self.pitch.hz()) || self.sweep.is_some_and(|p| !in_range(p.hz())) {
            return Some("pitches are 1 Hz to 20 kHz");
        }
        if self.low_pass.is_some_and(|hz| !in_range(hz)) || self.high_pass.is_some_and(|hz| !in_range(hz)) {
            return Some("filter cutoffs are 1 Hz to 20 kHz");
        }
        if let Wave::Square { duty } = self.wave
            && !(duty > 0.0 && duty < 1.0)
        {
            return Some("a square's duty is between 0 and 1");
        }
        if let Some(v) = self.vibrato
            && !(v.depth.is_finite() && v.depth >= 0.0 && v.depth <= 24.0 && in_range(v.rate))
        {
            return Some("vibrato is 0 to 24 semitones deep, at 1 Hz to 20 kHz");
        }
        if !(self.volume.is_finite() && self.volume >= 0.0) {
            return Some("volume must be 0 or more");
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum Wave {
    Sine,
    Triangle,
    Saw,
    /// High for `duty` of each period (0.5 is a square).
    Square {
        duty: f32,
    },
    /// White noise, held for half a period of the pitch: higher is hissier.
    Noise,
}

/// A linear attack to full, a hold, and an exponential decay to −60 dB, at
/// which the voice ends.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Envelope {
    #[serde(default, skip_serializing_if = "is_zero_time")]
    pub attack: Time,
    #[serde(default, skip_serializing_if = "is_zero_time")]
    pub hold: Time,
    #[serde(default, skip_serializing_if = "is_zero_time")]
    pub decay: Time,
}

impl Envelope {
    pub fn duration(&self) -> Time {
        self.attack + self.hold + self.decay
    }
}

/// Pitch wobble: up and down by `depth` semitones, `rate` times a second.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Vibrato {
    pub depth: f32,
    pub rate: f32,
}

/// A pitch: Hz (`440` in files) or a note (`"A4"`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pitch {
    Hz(f32),
    Note(Note),
}

impl Pitch {
    pub fn hz(self) -> f32 {
        match self {
            Pitch::Hz(hz) => hz,
            Pitch::Note(note) => note.hz(),
        }
    }
}

impl Serialize for Pitch {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Pitch::Hz(hz) => serializer.serialize_f32(*hz),
            Pitch::Note(note) => serializer.collect_str(note),
        }
    }
}

impl<'de> Deserialize<'de> for Pitch {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct PitchVisitor;
        impl Visitor<'_> for PitchVisitor {
            type Value = Pitch;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a pitch in Hz, or a note like \"A4\" or \"C#5\"")
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<Pitch, E> {
                Ok(Pitch::Hz(v as f32))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<Pitch, E> {
                Ok(Pitch::Hz(v as f32))
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<Pitch, E> {
                Ok(Pitch::Hz(v as f32))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Pitch, E> {
                v.parse().map(Pitch::Note).map_err(E::custom)
            }
        }
        deserializer.deserialize_any(PitchVisitor)
    }
}

/// A note of the equal-tempered scale, by MIDI number (A4 = 69 = 440 Hz),
/// written in scientific pitch: `C4` is middle C, sharps `#`, flats `b`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Note(pub u8);

impl Note {
    pub fn hz(self) -> f32 {
        (440.0 * 2f64.powf((self.0 as f64 - 69.0) / 12.0)) as f32
    }
}

const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let octave = self.0 as i32 / 12 - 1;
        write!(f, "{}{}", NAMES[self.0 as usize % 12], octave)
    }
}

impl Serialize for Note {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Note {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0:?} isn't a note (like \"A4\", \"C#5\", or \"Bb3\", from C-1 to G9)")]
pub struct ParseNoteError(String);

impl FromStr for Note {
    type Err = ParseNoteError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseNoteError(s.to_owned());
        let mut chars = s.chars();
        let step: i32 = match chars.next().ok_or_else(err)? {
            'C' => 0,
            'D' => 2,
            'E' => 4,
            'F' => 5,
            'G' => 7,
            'A' => 9,
            'B' => 11,
            _ => return Err(err()),
        };
        let rest = chars.as_str();
        let (accidental, octave) = match rest.as_bytes().first() {
            Some(b'#') => (1, &rest[1..]),
            Some(b'b') => (-1, &rest[1..]),
            _ => (0, rest),
        };
        if octave.is_empty() || octave.starts_with('+') {
            return Err(err());
        }
        let octave: i32 = octave.parse().map_err(|_| err())?;
        let midi = (octave + 1) * 12 + step + accidental;
        u8::try_from(midi).ok().filter(|&m| m <= 127).map(Note).ok_or_else(err)
    }
}

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn is_zero_time(t: &Time) -> bool {
    *t == Time::ZERO
}

fn is_zero_u32(v: &u32) -> bool {
    *v == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(s: &str) -> Result<u8, ParseNoteError> {
        s.parse::<Note>().map(|n| n.0)
    }

    #[test]
    fn notes_parse_in_scientific_pitch() {
        assert_eq!(note("A4"), Ok(69));
        assert_eq!(note("C4"), Ok(60));
        assert_eq!(note("C#5"), Ok(73));
        assert_eq!(note("Bb3"), Ok(58));
        assert_eq!(note("C-1"), Ok(0));
        assert_eq!(note("G9"), Ok(127));
        for bad in ["", "H4", "A", "a4", "A#", "Ab-1x", "G#9", "Cb-1", "A+4", "A 4"] {
            assert!(note(bad).is_err(), "{bad:?}");
        }
        assert_eq!(Note(69).hz(), 440.0);
        assert!((Note(60).hz() - 261.6256).abs() < 1e-3);
        for m in 0..=127 {
            assert_eq!(Note(m).to_string().parse(), Ok(Note(m)), "sharps round-trip");
        }
        assert_eq!(Note(70).to_string(), "A#4");
    }

    fn sample() -> Synth {
        let mut tone = Voice::new(
            Wave::Square { duty: 0.25 },
            Pitch::Note(Note(69)),
            Envelope { attack: Time::from_ratio(1, 100), hold: Time::ZERO, decay: Time::from_ratio(1, 5) },
        );
        tone.sweep = Some(Pitch::Hz(880.0));
        tone.vibrato = Some(Vibrato { depth: 0.5, rate: 6.0 });
        tone.low_pass = Some(4000.0);
        let mut click = Voice::new(
            Wave::Noise,
            Pitch::Hz(12_000.0),
            Envelope { decay: Time::from_ratio(1, 50), ..Default::default() },
        );
        click.volume = 0.3;
        click.delay = Time::from_ratio(1, 100);
        click.seed = 7;
        Synth { voices: vec![tone, click] }
    }

    #[test]
    fn synths_round_trip_through_ron_with_defaults_skipped() {
        let synth = sample();
        let text = ron::to_string(&synth).unwrap();
        assert!(text.contains("\"A4\""), "{text}");
        assert!(text.contains("880"), "{text}");
        assert!(!text.contains("hold"), "{text}");
        assert_eq!(ron::from_str::<Synth>(&text).unwrap(), synth);
        let written = r#"(voices: [(wave: Sine, pitch: 220, envelope: (decay: "0.1s"))])"#;
        let read: Synth = ron::from_str(written).unwrap();
        assert_eq!(read.voices[0].pitch, Pitch::Hz(220.0));
        assert_eq!(read.voices[0].volume, 1.0);
        assert!(ron::from_str::<Synth>(&written.replace("220", "\"H2\"")).is_err());
    }

    #[test]
    fn durations_and_problems() {
        let synth = sample();
        assert_eq!(synth.duration(), Time::from_ratio(21, 100));
        assert_eq!(synth.problem(), None);
        let with = |f: &dyn Fn(&mut Voice)| {
            let mut s = sample();
            f(&mut s.voices[0]);
            s.problem()
        };
        assert!(Synth { voices: vec![] }.problem().is_some());
        let bad: [&dyn Fn(&mut Voice); 12] = [
            &|v| v.envelope = Envelope::default(),
            &|v| v.delay = Time::from_secs(-1),
            &|v| v.envelope.hold = Time::from_secs(10),
            &|v| v.pitch = Pitch::Hz(0.5),
            &|v| v.pitch = Pitch::Hz(f32::NAN),
            &|v| v.sweep = Some(Pitch::Hz(30_000.0)),
            &|v| v.low_pass = Some(0.0),
            &|v| v.high_pass = Some(f32::INFINITY),
            &|v| v.wave = Wave::Square { duty: 1.0 },
            &|v| v.vibrato = Some(Vibrato { depth: -1.0, rate: 5.0 }),
            &|v| v.vibrato = Some(Vibrato { depth: 1.0, rate: 0.0 }),
            &|v| v.volume = -0.5,
        ];
        for (i, f) in bad.iter().enumerate() {
            assert!(with(*f).is_some(), "case {i}");
        }
        assert_eq!(with(&|v| v.envelope.hold = Time::from_ratio(97, 10)), None, "just under 10 s");
    }
}
