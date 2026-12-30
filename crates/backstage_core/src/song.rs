//! Songs: music as notes on instruments (ADR 0012, stage 3).
//!
//! A [`Song`] is tracker-shaped: [`Instrument`]s are synths with a root
//! note, [`Pattern`]s are notes placed in beats, and each [`Part`] plays
//! patterns back to back on one instrument. The tempo is in beats per minute
//! at a clock rate of 1, and beats are measured on the sound's clock, so a
//! slower clock slows the tempo and keeps the pitch, and a paused one (a
//! hit-stop) holds the song where it is.
//!
//! The player bakes each distinct note an instrument plays when a movie
//! loads (`backstage_audio::song`) and schedules them by beat. This module is
//! only the data and its checks.

use crate::rate::{ParseRateError, Rate};
use crate::synth::{Note, Pitch, Synth};
use crate::time::{FLICKS_PER_SECOND, Time};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::str::FromStr;

/// Tempo limits, beats per minute.
pub const MIN_TEMPO: f32 = 20.0;
pub const MAX_TEMPO: f32 = 300.0;
/// The most distinct notes (instrument, pitch, length) a song may bake:
/// bounds load time and memory.
pub const MAX_BAKES: usize = 256;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Song {
    /// Beats per minute at a clock rate of 1.
    pub tempo: f32,
    pub instruments: Vec<Instrument>,
    pub patterns: Vec<Pattern>,
    pub parts: Vec<Part>,
}

/// A synth played at other pitches: a note transposes every voice's pitch
/// and sweep by its distance from `root`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instrument {
    pub name: String,
    pub synth: Synth,
    /// The note the synth sounds as written.
    #[serde(default = "middle_c", skip_serializing_if = "is_middle_c")]
    pub root: Note,
    /// Plays as written whatever the note's length (drums). Otherwise a
    /// note holds for its length, then decays.
    #[serde(default, skip_serializing_if = "is_false")]
    pub percussive: bool,
}

/// Notes placed in beats.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pattern {
    pub name: String,
    pub length: Beats,
    pub notes: Vec<SongNote>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SongNote {
    pub at: Beats,
    pub length: Beats,
    pub note: Note,
    /// Linear gain, 1 as the instrument is written.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub velocity: f32,
}

/// One instrument playing patterns back to back.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Part {
    pub instrument: String,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub volume: f32,
    /// Pattern names, in order; a name can repeat.
    pub patterns: Vec<String>,
}

/// A note as a song plays it, everything resolved: what [`Song::notes`]
/// gives.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// From the song's start.
    pub at: f64,
    /// An index into `Song::instruments`.
    pub instrument: usize,
    pub note: Note,
    /// How long it holds at the song's tempo (zero for percussion).
    pub gate: Time,
    /// Velocity times the part's volume.
    pub gain: f32,
}

impl Song {
    /// Its length in beats: its longest part's.
    pub fn length(&self) -> f64 {
        let patterns: BTreeMap<&str, &Pattern> = self.patterns.iter().map(|p| (p.name.as_str(), p)).collect();
        let part = |part: &Part| -> f64 {
            part.patterns
                .iter()
                .filter_map(|name| patterns.get(name.as_str()))
                .map(|p| p.length.as_f64())
                .sum()
        };
        self.parts.iter().map(part).fold(0.0, f64::max)
    }

    /// A beat at this song's tempo.
    pub fn beat(&self) -> Time {
        Time::from_secs_f64(60.0 / self.tempo as f64)
    }

    /// Every note it plays, in order of time (then part). References that
    /// don't resolve are skipped; a valid song has none.
    pub fn notes(&self) -> Vec<Placed> {
        let instruments: BTreeMap<&str, usize> =
            self.instruments.iter().enumerate().map(|(i, x)| (x.name.as_str(), i)).collect();
        let patterns: BTreeMap<&str, &Pattern> = self.patterns.iter().map(|p| (p.name.as_str(), p)).collect();
        let beat = 60.0 / self.tempo as f64;
        let mut out = Vec::new();
        for part in &self.parts {
            let Some(&instrument) = instruments.get(part.instrument.as_str()) else { continue };
            let percussive = self.instruments[instrument].percussive;
            let mut start = 0.0;
            for name in &part.patterns {
                let Some(pattern) = patterns.get(name.as_str()) else { continue };
                for n in &pattern.notes {
                    let gate = if percussive {
                        Time::ZERO
                    } else {
                        Time::from_flicks((n.length.as_f64() * beat * FLICKS_PER_SECOND as f64).round() as i64)
                    };
                    out.push(Placed {
                        at: start + n.at.as_f64(),
                        instrument,
                        note: n.note,
                        gate,
                        gain: n.velocity * part.volume,
                    });
                }
                start += pattern.length.as_f64();
            }
        }
        // Stable: notes at the same time keep their part's order.
        out.sort_by(|a, b| a.at.total_cmp(&b.at));
        out
    }

    /// Why it can't be played, if it can't.
    pub fn problem(&self) -> Option<&'static str> {
        if !(self.tempo.is_finite() && (MIN_TEMPO..=MAX_TEMPO).contains(&self.tempo)) {
            return Some("a song's tempo is 20 to 300 beats a minute");
        }
        if self.parts.is_empty() {
            return Some("a song needs at least one part");
        }
        let mut names = BTreeSet::new();
        if !self.instruments.iter().all(|i| !i.name.trim().is_empty() && names.insert(i.name.as_str())) {
            return Some("instruments need names, each different");
        }
        let mut names = BTreeSet::new();
        if !self.patterns.iter().all(|p| !p.name.trim().is_empty() && names.insert(p.name.as_str())) {
            return Some("patterns need names, each different");
        }
        if let Some(problem) = self.instruments.iter().find_map(|i| i.synth.problem()) {
            return Some(problem);
        }
        for pattern in &self.patterns {
            if pattern.length <= Beats::ZERO {
                return Some("a pattern lasts some beats");
            }
            for n in &pattern.notes {
                if n.length <= Beats::ZERO {
                    return Some("a note lasts some beats");
                }
                if n.at.checked_add(n.length).is_none_or(|end| end > pattern.length) {
                    return Some("notes end inside their pattern");
                }
                if !(n.velocity.is_finite() && n.velocity >= 0.0) {
                    return Some("velocity must be 0 or more");
                }
            }
        }
        for part in &self.parts {
            if !self.instruments.iter().any(|i| i.name == part.instrument) {
                return Some("a part plays an instrument the song doesn't have");
            }
            if !part.patterns.iter().all(|name| self.patterns.iter().any(|p| &p.name == name)) {
                return Some("a part plays a pattern the song doesn't have");
            }
            if !(part.volume.is_finite() && part.volume >= 0.0) {
                return Some("volume must be 0 or more");
            }
        }
        if self.length() <= 0.0 {
            return Some("a song lasts some beats");
        }
        let notes = self.notes();
        let bakes: BTreeSet<(usize, Note, Time)> =
            notes.iter().map(|n| (n.instrument, n.note, n.gate)).collect();
        if bakes.len() > MAX_BAKES {
            return Some("a song plays at most 256 different notes (instrument, pitch, and length)");
        }
        for &(instrument, note, gate) in &bakes {
            if self.instruments[instrument].play(note, gate).problem().is_some() {
                return Some("a note is out of its instrument's range (a pitch or length past its limits)");
            }
        }
        None
    }
}

impl Instrument {
    /// The synth playing `note`, held for `gate` (ignored for percussion).
    pub fn play(&self, note: Note, gate: Time) -> Synth {
        let offset = note.0 as i32 - self.root.0 as i32;
        let ratio = 2f64.powf(offset as f64 / 12.0);
        // Notes stay notes while they're on the keyboard.
        let transpose = |p: Pitch| match p {
            Pitch::Note(n) if (0..=127).contains(&(n.0 as i32 + offset)) => {
                Pitch::Note(Note((n.0 as i32 + offset) as u8))
            }
            p => Pitch::Hz((p.hz() as f64 * ratio) as f32),
        };
        let mut synth = self.synth.clone();
        for voice in &mut synth.voices {
            voice.pitch = transpose(voice.pitch);
            voice.sweep = voice.sweep.map(transpose);
            if !self.percussive {
                let hold = gate - voice.envelope.attack;
                voice.envelope.hold = if hold.is_negative() { Time::ZERO } else { hold };
            }
        }
        synth
    }
}

/// A count of beats, exact: `"1"`, `"3/2"`, or `"0.25"` in files (the same
/// grammar and largest value as a [`Rate`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Beats(Rate);

impl Beats {
    pub const ZERO: Beats = Beats(Rate::ZERO);

    /// `num / den` beats. `None` if `den` is zero, or the count is negative
    /// or over [`Rate::MAX`].
    pub fn new(num: i64, den: i64) -> Option<Self> {
        Rate::new(num, den).map(Beats)
    }

    pub const fn whole(n: u32) -> Self {
        Beats(Rate::whole(n))
    }

    pub fn as_f64(self) -> f64 {
        self.0.as_f64()
    }

    /// The sum, unless it overflows.
    pub fn checked_add(self, other: Beats) -> Option<Beats> {
        let (a, b) = (self.0, other.0);
        let num = a.num().checked_mul(b.den())?.checked_add(b.num().checked_mul(a.den())?)?;
        Beats::new(num, a.den().checked_mul(b.den())?)
    }

    /// This moved by `count` steps of `step`, back if it's negative. `None`
    /// before zero, or if it overflows.
    pub fn moved(self, count: i64, step: Beats) -> Option<Beats> {
        let (a, b) = (self.0, step.0);
        let by = count.checked_mul(b.num())?.checked_mul(a.den())?;
        let num = a.num().checked_mul(b.den())?.checked_add(by)?;
        if num < 0 {
            return None;
        }
        Beats::new(num, a.den().checked_mul(b.den())?)
    }
}

impl Ord for Beats {
    fn cmp(&self, other: &Self) -> Ordering {
        let (a, b) = (self.0, other.0);
        (a.num() as i128 * b.den() as i128).cmp(&(b.num() as i128 * a.den() as i128))
    }
}

impl PartialOrd for Beats {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl FromStr for Beats {
    type Err = ParseRateError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        s.parse().map(Beats)
    }
}

impl fmt::Display for Beats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl fmt::Debug for Beats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Beats({self})")
    }
}

impl Serialize for Beats {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Beats {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(de::Error::custom)
    }
}

fn middle_c() -> Note {
    Note(60)
}

fn is_middle_c(n: &Note) -> bool {
    *n == middle_c()
}

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::synth::{Envelope, Voice, Wave};

    fn b(num: i64, den: i64) -> Beats {
        Beats::new(num, den).unwrap()
    }

    fn n(s: &str) -> Note {
        s.parse().unwrap()
    }

    fn pluck() -> Synth {
        let envelope =
            Envelope { attack: Time::from_ratio(1, 100), hold: Time::ZERO, decay: Time::from_ratio(1, 5) };
        Synth::voice(Voice::new(Wave::Triangle, Pitch::Note(n("C4")), envelope))
    }

    /// Two bars of 4/4 at 120: a bass part (`low` twice) and a drum part
    /// (`kick` once, then `fill`).
    pub(crate) fn sample() -> Song {
        Song {
            tempo: 120.0,
            instruments: vec![
                Instrument { name: "bass".into(), synth: pluck(), root: n("C4"), percussive: false },
                Instrument { name: "kick".into(), synth: pluck(), root: n("C2"), percussive: true },
            ],
            patterns: vec![
                Pattern {
                    name: "low".into(),
                    length: Beats::whole(4),
                    notes: vec![
                        SongNote { at: Beats::ZERO, length: b(1, 2), note: n("C3"), velocity: 1.0 },
                        SongNote { at: Beats::whole(2), length: b(3, 2), note: n("G2"), velocity: 0.5 },
                    ],
                },
                Pattern {
                    name: "kick".into(),
                    length: Beats::whole(4),
                    notes: (0..4)
                        .map(|i| SongNote {
                            at: Beats::whole(i),
                            length: Beats::whole(1),
                            note: n("C2"),
                            velocity: 1.0,
                        })
                        .collect(),
                },
                Pattern {
                    name: "fill".into(),
                    length: Beats::whole(2),
                    notes: vec![SongNote { at: b(1, 2), length: b(1, 2), note: n("D2"), velocity: 1.0 }],
                },
            ],
            parts: vec![
                Part { instrument: "bass".into(), volume: 0.8, patterns: vec!["low".into(), "low".into()] },
                Part { instrument: "kick".into(), volume: 1.0, patterns: vec!["kick".into(), "fill".into()] },
            ],
        }
    }

    #[test]
    fn beats_parse_print_compare_and_add() {
        assert_eq!("3/2".parse::<Beats>().unwrap(), b(3, 2));
        assert_eq!(b(3, 2).to_string(), "1.5");
        assert_eq!(b(1, 3).to_string(), "1/3");
        assert!(b(1, 3) < b(1, 2) && b(2, 4) == b(1, 2));
        assert_eq!(b(1, 3).checked_add(b(1, 6)), Some(b(1, 2)));
        assert_eq!(Beats::whole(u32::MAX).checked_add(Beats::whole(1)), None, "over the largest");
        let tiny = |den| Beats::new(1, den).unwrap();
        assert_eq!(tiny(i64::MAX).checked_add(tiny(i64::MAX - 1)), None, "the denominator overflows");
        assert!("-1".parse::<Beats>().is_err());
        assert_eq!(b(1, 3).moved(2, b(1, 4)), Some(b(5, 6)));
        assert_eq!((b(3, 2).moved(-3, b(1, 2)), b(3, 2).moved(-4, b(1, 2))), (Some(Beats::ZERO), None));
    }

    #[test]
    fn songs_round_trip_through_ron_with_defaults_skipped() {
        let song = sample();
        let text = ron::to_string(&song).unwrap();
        assert!(text.contains(r#"length:"1.5""#), "{text}");
        assert!(text.contains(r#"note:"G2""#), "{text}");
        assert!(text.contains(r#"root:"C2""#) && !text.contains(r#"root:"C4""#), "{text}");
        assert!(text.contains("percussive:true") && !text.contains("percussive:false"), "{text}");
        assert_eq!(text.matches("velocity").count(), 1, "{text}");
        assert_eq!(ron::from_str::<Song>(&text).unwrap(), song);
    }

    #[test]
    fn notes_are_placed_in_time_with_gates_and_gains() {
        let song = sample();
        assert_eq!(song.length(), 8.0);
        assert_eq!(song.beat(), Time::from_ratio(1, 2));
        let notes = song.notes();
        let at: Vec<f64> = notes.iter().map(|n| n.at).collect();
        assert_eq!(at, [0.0, 0.0, 1.0, 2.0, 2.0, 3.0, 4.0, 4.5, 6.0]);
        assert_eq!((notes[0].instrument, notes[1].instrument), (0, 1), "same time: part order");
        let g2 = notes.iter().find(|x| x.note == n("G2") && x.at == 2.0).unwrap();
        assert_eq!(g2.gate, Time::from_ratio(3, 4), "1.5 beats at 120");
        assert_eq!(g2.gain, 0.4);
        assert_eq!(notes[1].gate, Time::ZERO, "percussion has no gate");
    }

    #[test]
    fn an_instrument_transposes_and_holds() {
        let song = sample();
        let bass = song.instruments[0].play(n("C5"), Time::from_ratio(1, 2));
        assert!((bass.voices[0].pitch.hz() - 2.0 * n("C4").hz()).abs() < 1e-3, "an octave up");
        assert_eq!(bass.voices[0].envelope.hold, Time::from_ratio(49, 100), "gate less the attack");
        let short = song.instruments[0].play(n("C4"), Time::from_ratio(1, 1000));
        assert_eq!(short.voices[0].envelope.hold, Time::ZERO);
        let kick = song.instruments[1].play(n("C2"), Time::from_secs(1));
        assert_eq!(kick, song.instruments[1].synth, "percussion plays as written at its root");
    }

    #[test]
    fn problems() {
        assert_eq!(sample().problem(), None);
        let with = |f: &dyn Fn(&mut Song)| {
            let mut s = sample();
            f(&mut s);
            s.problem()
        };
        let bad: [&dyn Fn(&mut Song); 14] = [
            &|s| s.tempo = 10.0,
            &|s| s.tempo = f32::NAN,
            &|s| s.parts.clear(),
            &|s| s.instruments[1].name = "bass".into(),
            &|s| s.patterns[1].name = " ".into(),
            &|s| s.instruments[0].synth.voices.clear(),
            &|s| s.patterns[2].length = Beats::ZERO,
            &|s| s.patterns[0].notes[0].length = Beats::ZERO,
            &|s| s.patterns[0].notes[1].at = Beats::whole(3),
            &|s| s.patterns[0].notes[0].velocity = -1.0,
            &|s| s.parts[0].instrument = "lead".into(),
            &|s| s.parts[1].patterns.push("intro".into()),
            &|s| s.parts[0].volume = f32::INFINITY,
            // 15 kHz an octave up is past 20 kHz.
            &|s| {
                s.instruments[0].synth.voices[0].pitch = Pitch::Hz(15_000.0);
                s.patterns[0].notes[0].note = n("C5");
            },
        ];
        for (i, f) in bad.iter().enumerate() {
            assert!(with(*f).is_some(), "case {i}");
        }
        // At 20 beats a minute, a 4-beat note holds 12 s: past a voice's 10.
        let slow = |length| {
            with(&|s| {
                s.tempo = 20.0;
                s.patterns[0].notes.truncate(1);
                s.patterns[0].notes[0].length = Beats::whole(length);
            })
        };
        assert_eq!(slow(3), None, "9 s and a decay");
        assert!(slow(4).is_some());
    }
}
