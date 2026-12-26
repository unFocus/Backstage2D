//! Baking synths into samples (ADR 0012, stage 2): a [`Synth`] becomes a
//! mono [`Clip`] at the mixer's rate, when the movie loads, so the mixer
//! plays it like a decoded file.
//!
//! Each voice runs an oscillator whose phase accumulates the instantaneous
//! frequency (the sweep and the vibrato), so the wave stays continuous as
//! the pitch moves, then two-pole filters, then the envelope. Voices are
//! summed. Math is in `f64` and stored as `f32`; it isn't bit-exact across
//! platforms, so tests compare within tolerances.

use crate::decode::Clip;
use crate::mixer::RATE;
use backstage_core::{FLICKS_PER_SECOND, Pitch, Synth, Time, Voice, Wave};
use std::f64::consts::{LN_10, TAU};

/// The envelope's decay ends at this level, where the voice stops.
pub const DECAY_FLOOR_DB: f64 = -60.0;

/// A time as frames at the mixer's rate (exact: 14,700 flicks a frame), or
/// `usize::MAX` if there are more.
pub fn frames(t: Time) -> usize {
    let per_frame = FLICKS_PER_SECOND / RATE as i64;
    let frames = t.flicks().max(0).saturating_add(per_frame / 2) / per_frame;
    usize::try_from(frames).unwrap_or(usize::MAX)
}

/// Bakes `synth` into a mono clip at [`RATE`]. A valid synth (see
/// `Synth::problem`) is at most 10 s long.
pub fn bake(synth: &Synth) -> Clip {
    let len = synth.voices.iter().map(|v| frames(v.delay) + frames(v.envelope.duration())).max().unwrap_or(0);
    let mut out = vec![0f64; len];
    for (index, voice) in synth.voices.iter().enumerate() {
        let start = frames(voice.delay);
        let seed = (voice.seed as u64) << 32 | index as u64;
        for (o, v) in out[start..].iter_mut().zip(Oscillator::new(voice, seed)) {
            *o += v;
        }
    }
    Clip { rate: RATE, channels: 1, samples: out.into_iter().map(|v| v as f32).collect() }
}

/// One voice's samples, from its start (after the delay) to its end.
struct Oscillator {
    wave: Wave,
    i: usize,
    len: usize,
    /// Envelope stages, in frames.
    attack: f64,
    hold: f64,
    /// Decay per frame, as a multiplier's natural log.
    decay_rate: f64,
    /// Start pitch, and the sweep's semitones per frame.
    hz: f64,
    sweep: f64,
    vibrato: Option<(f64, f64)>,
    phase: f64,
    /// Noise: the held value, and the half-period it was drawn in.
    held: f64,
    half: u64,
    rng: u64,
    filters: Vec<Biquad>,
    volume: f64,
}

impl Oscillator {
    fn new(voice: &Voice, seed: u64) -> Self {
        let e = voice.envelope;
        let len = frames(e.duration());
        let hz = voice.pitch.hz() as f64;
        let semitones = |p: Pitch| 12.0 * (p.hz() as f64 / hz).log2();
        let decay = frames(e.decay) as f64;
        let mut filters = Vec::new();
        if let Some(cutoff) = voice.high_pass {
            filters.push(Biquad::new(Kind::HighPass, cutoff as f64));
        }
        if let Some(cutoff) = voice.low_pass {
            filters.push(Biquad::new(Kind::LowPass, cutoff as f64));
        }
        let mut osc = Oscillator {
            wave: voice.wave,
            i: 0,
            len,
            attack: frames(e.attack) as f64,
            hold: frames(e.hold) as f64,
            decay_rate: if decay > 0.0 { DECAY_FLOOR_DB / 20.0 * LN_10 / decay } else { 0.0 },
            hz,
            sweep: voice.sweep.map_or(0.0, semitones) / len.max(1) as f64,
            vibrato: voice.vibrato.map(|v| (v.depth as f64, v.rate as f64)),
            phase: 0.0,
            held: 0.0,
            half: u64::MAX,
            rng: splitmix(seed),
            filters,
            volume: voice.volume as f64,
        };
        osc.rng |= 1;
        osc
    }

    fn envelope(&self, i: f64) -> f64 {
        if i < self.attack {
            i / self.attack
        } else if i < self.attack + self.hold {
            1.0
        } else {
            (self.decay_rate * (i - self.attack - self.hold)).exp()
        }
    }

    fn wave(&mut self) -> f64 {
        let p = self.phase;
        match self.wave {
            Wave::Sine => (TAU * p).sin(),
            Wave::Triangle => 4.0 * ((p + 0.75).fract() - 0.5).abs() - 1.0,
            Wave::Saw => 2.0 * (p + 0.5).fract() - 1.0,
            Wave::Square { duty } => {
                if p < duty as f64 {
                    1.0
                } else {
                    -1.0
                }
            }
            Wave::Noise => self.held,
        }
    }

    fn random(&mut self) -> f64 {
        // xorshift64*, to [-1, 1).
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        let bits = self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11;
        bits as f64 / (1u64 << 52) as f64 - 1.0
    }
}

impl Iterator for Oscillator {
    type Item = f64;

    fn next(&mut self) -> Option<f64> {
        if self.i >= self.len {
            return None;
        }
        let i = self.i as f64;
        if self.wave == Wave::Noise {
            // A new value each time the phase enters the other half.
            let half = (2.0 * self.phase) as u64;
            if half != self.half {
                self.half = half;
                self.held = self.random();
            }
        }
        let mut v = self.wave();
        for f in &mut self.filters {
            v = f.run(v);
        }
        v *= self.envelope(i) * self.volume;
        let mut semitones = self.sweep * i;
        if let Some((depth, rate)) = self.vibrato {
            semitones += depth * (TAU * rate * i / RATE as f64).sin();
        }
        let hz = self.hz * (semitones / 12.0).exp2();
        self.phase = (self.phase + hz / RATE as f64).fract();
        self.i += 1;
        Some(v)
    }
}

fn splitmix(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

enum Kind {
    LowPass,
    HighPass,
}

/// A two-pole Butterworth filter (Q = 1/√2), from Robert Bristow-Johnson's
/// cookbook, direct form I.
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    fn new(kind: Kind, cutoff: f64) -> Self {
        // Kept under Nyquist; 20 kHz is the highest a voice may ask for.
        let w = TAU * cutoff.min(0.49 * RATE as f64) / RATE as f64;
        let alpha = w.sin() / (2.0 * std::f64::consts::FRAC_1_SQRT_2);
        let cos = w.cos();
        let a0 = 1.0 + alpha;
        let b = match kind {
            Kind::LowPass => [(1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0],
            Kind::HighPass => [(1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0],
        };
        Biquad { b: b.map(|b| b / a0), a: [-2.0 * cos / a0, (1.0 - alpha) / a0], x: [0.0; 2], y: [0.0; 2] }
    }

    fn run(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1]
            - self.a[0] * self.y[0]
            - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::{Envelope, Note, Vibrato};

    const R: f64 = RATE as f64;

    fn secs(s: f64) -> Time {
        Time::from_secs_f64(s)
    }

    #[test]
    fn the_longest_time_has_a_frame_count() {
        // On wasm32 that's more than a `usize` holds, so it's the largest.
        let all = i64::MAX / (FLICKS_PER_SECOND / RATE as i64);
        assert_eq!(frames(Time::MAX), usize::try_from(all).unwrap_or(usize::MAX));
    }

    fn voice(wave: Wave, hz: f32, hold: f64) -> Voice {
        Voice::new(wave, Pitch::Hz(hz), Envelope { hold: secs(hold), ..Default::default() })
    }

    fn bake1(v: Voice) -> Vec<f32> {
        let clip = bake(&Synth::voice(v));
        assert_eq!((clip.rate, clip.channels), (RATE, 1));
        clip.samples.to_vec()
    }

    /// Frequency from upward zero crossings in `s`.
    fn hz(s: &[f32]) -> f64 {
        let ups: Vec<usize> = (1..s.len()).filter(|&i| s[i - 1] < 0.0 && s[i] >= 0.0).collect();
        (ups.len() - 1) as f64 * R / (ups[ups.len() - 1] - ups[0]) as f64
    }

    fn rms(s: &[f32]) -> f64 {
        (s.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / s.len() as f64).sqrt()
    }

    #[test]
    fn a_held_sine_is_the_formula() {
        let s = bake1(voice(Wave::Sine, 440.0, 0.25));
        assert_eq!(s.len(), 12_000);
        for (i, &v) in s.iter().enumerate() {
            let want = (TAU * 440.0 * i as f64 / R).sin();
            assert!((v as f64 - want).abs() < 1e-4, "frame {i}: {v} vs {want}");
        }
    }

    #[test]
    fn notes_and_hz_are_the_same_pitch() {
        let mut v = voice(Wave::Sine, 0.0, 0.1);
        v.pitch = Pitch::Note(Note(69));
        assert_eq!(bake1(v), bake1(voice(Wave::Sine, 440.0, 0.1)));
    }

    #[test]
    fn the_envelope_rises_holds_and_decays_to_minus_60_db() {
        let mut v = voice(Wave::Square { duty: 0.5 }, 100.0, 0.0);
        v.envelope = Envelope { attack: secs(0.01), hold: secs(0.02), decay: secs(0.1) };
        v.volume = 0.5;
        let s = bake1(v);
        assert_eq!(s.len(), 480 + 960 + 4800, "lengths are exact in frames");
        // The square's level is ±1, so the envelope shows through.
        assert!((s[240].abs() - 0.25).abs() < 1e-3, "halfway up: {}", s[240]);
        assert!(s[480..1440].iter().all(|v| (v.abs() - 0.5).abs() < 1e-6), "held");
        let last = s[s.len() - 1].abs() as f64 / 0.5;
        assert!((20.0 * last.log10() - DECAY_FLOOR_DB).abs() < 0.1, "{last}");
        let mid = s[1440 + 2400].abs() as f64 / 0.5;
        assert!((20.0 * mid.log10() - DECAY_FLOOR_DB / 2.0).abs() < 0.1, "{mid}");
    }

    #[test]
    fn a_sweep_glides_evenly_in_semitones() {
        let mut v = voice(Wave::Sine, 220.0, 1.0);
        v.sweep = Some(Pitch::Hz(880.0));
        let s = bake1(v);
        // Two octaves over a second: 220 → 440 at the middle → 880.
        for (at, want) in [(0.1, 220.0 * 2f64.powf(0.2)), (0.5, 440.0), (0.9, 220.0 * 2f64.powf(1.8))] {
            let i = (at * R) as usize;
            let got = hz(&s[i - 1200..i + 1200]);
            assert!((got / want - 1.0).abs() < 0.01, "at {at}: {got} vs {want}");
        }
    }

    #[test]
    fn vibrato_wobbles_around_the_pitch() {
        let mut v = voice(Wave::Sine, 440.0, 1.0);
        v.vibrato = Some(Vibrato { depth: 1.0, rate: 4.0 });
        let s = bake1(v);
        // A quarter of a 4 Hz cycle in: a semitone up; three quarters: down.
        let window = |at: f64| hz(&s[(at * R) as usize - 300..(at * R) as usize + 300]);
        assert!((window(1.0 / 16.0) / (440.0 * 2f64.powf(1.0 / 12.0)) - 1.0).abs() < 0.01);
        assert!((window(3.0 / 16.0) / (440.0 * 2f64.powf(-1.0 / 12.0)) - 1.0).abs() < 0.01);
        assert!((hz(&s) / 440.0 - 1.0).abs() < 0.005, "on average");
    }

    #[test]
    fn waves_have_their_shapes() {
        let high = |s: &[f32]| s.iter().filter(|&&v| v > 0.0).count() as f64 / s.len() as f64;
        let square = bake1(voice(Wave::Square { duty: 0.25 }, 100.0, 1.0));
        assert!((high(&square) - 0.25).abs() < 0.001);
        for wave in [Wave::Triangle, Wave::Saw] {
            let s = bake1(voice(wave, 100.0, 1.0));
            assert!(s[0].abs() < 1e-6, "{wave:?} starts at 0");
            assert!((high(&s) - 0.5).abs() < 0.01, "{wave:?}");
            assert!((rms(&s) - 1.0 / 3f64.sqrt()).abs() < 0.01, "{wave:?}: a ramp's RMS");
            assert!((hz(&s) - 100.0).abs() < 0.1, "{wave:?}");
        }
        let tri = bake1(voice(Wave::Triangle, 100.0, 0.01));
        assert!((tri[120] - 1.0).abs() < 1e-3, "a triangle peaks a quarter in");
    }

    #[test]
    fn noise_is_seeded_and_held_for_half_a_period() {
        let noise = |hz: f32, seed: u32| {
            let mut v = voice(Wave::Noise, hz, 0.1);
            v.seed = seed;
            v
        };
        let a = bake1(noise(1000.0, 1));
        assert_eq!(a, bake1(noise(1000.0, 1)));
        assert_ne!(a, bake1(noise(1000.0, 2)));
        assert!(a.iter().all(|v| (-1.0..1.0).contains(v)));
        assert!(a[..24].iter().all(|&v| v == a[0]), "1 kHz holds 24 frames");
        assert_ne!(a[25], a[0], "and then changes");
        assert!((rms(&a) - 1.0 / 3f64.sqrt()).abs() < 0.05, "uniform: {}", rms(&a));
        let two = bake(&Synth { voices: vec![noise(1000.0, 1), noise(1000.0, 1)] });
        assert!(rms(&two.samples) < 2.0 * rms(&a) * 0.85, "two voices, one seed, aren't the same noise");
    }

    #[test]
    fn filters_cut_above_or_below() {
        let level = |hz: f32, low: Option<f32>, high: Option<f32>| {
            let mut v = voice(Wave::Sine, hz, 0.5);
            (v.low_pass, v.high_pass) = (low, high);
            let s = bake1(v);
            20.0 * (rms(&s[4800..]) * 2f64.sqrt()).log10()
        };
        // Butterworth: −3 dB at the cutoff, −12 dB an octave on per octave.
        assert!(level(200.0, Some(1000.0), None).abs() < 0.1);
        assert!((level(1000.0, Some(1000.0), None) + 3.0).abs() < 0.2);
        assert!((level(8000.0, Some(1000.0), None) + 36.0).abs() < 2.0);
        assert!((level(1000.0, None, Some(1000.0)) + 3.0).abs() < 0.2);
        assert!((level(125.0, None, Some(1000.0)) + 36.0).abs() < 2.0);
        assert!(level(8000.0, None, Some(1000.0)).abs() < 0.1);
    }

    #[test]
    fn voices_sum_after_their_delays() {
        let tone = voice(Wave::Sine, 440.0, 0.1);
        let mut late = voice(Wave::Square { duty: 0.5 }, 100.0, 0.05);
        late.delay = secs(0.08);
        late.volume = 0.25;
        let sum = bake(&Synth { voices: vec![tone.clone(), late.clone()] });
        assert_eq!(sum.frames(), 6240, "as long as the longest: 0.13 s");
        let tone = bake1(tone);
        let late_alone = bake1(Voice { delay: Time::ZERO, ..late });
        for i in 0..sum.frames() {
            let want = tone.get(i).unwrap_or(&0.0) + if i >= 3840 { late_alone[i - 3840] } else { 0.0 };
            assert!((sum.samples[i] - want).abs() < 1e-6, "frame {i}");
        }
    }
}
