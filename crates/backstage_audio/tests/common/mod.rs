//! A project with sounds for the mixer's tests: short WAVs whose samples
//! say where they are, the Opus tone, and a clock.

#![allow(dead_code)]

use backstage_audio::{Bank, Message, Mixer};
use backstage_core::{
    Asset, AssetFiles, AssetId, AssetKind, Bus, ClockDef, ClockId, Envelope, Note, Pitch, Project, Sound,
    SoundId, Synth, Time, Voice, Wave,
};
use std::sync::Arc;

/// 50 ms.
pub const LATENCY: u32 = 2400;
/// Frames in a tick at 60 Hz.
pub const TICK: usize = 800;

pub const DC: SoundId = SoundId::from_raw(1);
pub const RAMP: SoundId = SoundId::from_raw(2);
pub const LOOP: SoundId = SoundId::from_raw(3);
pub const TONE: SoundId = SoundId::from_raw(4);
pub const VARIED: SoundId = SoundId::from_raw(5);
pub const CHIRP: SoundId = SoundId::from_raw(6);
pub const GAME: ClockId = ClockId::from_raw(1);

/// A mono 48 kHz float WAV.
pub fn wav(samples: impl IntoIterator<Item = f32>) -> Vec<u8> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 48_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut bytes = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
    for s in samples {
        writer.write_sample(s).unwrap();
    }
    writer.finalize().unwrap();
    bytes.into_inner()
}

/// - `dc`: 1000 frames of 0.25, in real time
/// - `ramp`: 1000 frames rising from 0.001 to 1, on the `game` clock
/// - `loop`: `dc` as looping music
/// - `tone`: the Opus tone, on the `game` clock
/// - `varied`: `dc` with random pitch and volume
/// - `chirp`: [`chirp`], a synth
pub fn project() -> (Project, AssetFiles) {
    let mut p = backstage_core::sample::bounce();
    let mut files = AssetFiles::new();
    let mut asset = |id: u64, name: &str, bytes: Vec<u8>| {
        let a = Asset { name: name.into(), path: format!("assets/{name}").into(), kind: AssetKind::Audio };
        p.assets.insert(AssetId::from_raw(id), a);
        files.insert(AssetId::from_raw(id), bytes);
        AssetId::from_raw(id)
    };
    let dc = asset(1, "dc.wav", wav(std::iter::repeat_n(0.25, 1000)));
    let ramp = asset(2, "ramp.wav", wav((1..=1000).map(|i| i as f32 / 1000.0)));
    let tone = asset(3, "tone.opus", include_bytes!("../fixtures/tone.opus").to_vec());
    p.clocks.insert(GAME, ClockDef::new("game"));
    p.sounds.insert(DC, Sound::file("dc", dc));
    p.sounds.insert(RAMP, Sound { clock: Some(GAME), ..Sound::file("ramp", ramp) });
    p.sounds.insert(LOOP, Sound { looping: true, bus: Bus::Music, ..Sound::file("loop", dc) });
    p.sounds.insert(TONE, Sound { clock: Some(GAME), ..Sound::file("tone", tone) });
    p.sounds
        .insert(VARIED, Sound { pitch_variation: 3.0, volume_variation: 0.5, ..Sound::file("varied", dc) });
    p.sounds.insert(CHIRP, Sound::synth("chirp", chirp()));
    p.validate().unwrap();
    (p, files)
}

/// A square rising an octave from A4 over 0.1 s with a noise click: 4,800
/// frames.
pub fn chirp() -> Synth {
    let envelope = Envelope { attack: secs(1, 200), hold: secs(1, 50), decay: secs(3, 40) };
    let tone = Voice {
        sweep: Some(Pitch::Note(Note(81))),
        volume: 0.3,
        low_pass: Some(6000.0),
        ..Voice::new(Wave::Square { duty: 0.5 }, Pitch::Note(Note(69)), envelope)
    };
    let click = Voice {
        volume: 0.2,
        ..Voice::new(Wave::Noise, Pitch::Hz(8000.0), Envelope { decay: secs(1, 50), ..Default::default() })
    };
    Synth { voices: vec![tone, click] }
}

pub fn mixer() -> Mixer {
    let (p, files) = project();
    let (bank, problems) = Bank::load(&p, &files);
    assert!(problems.is_empty(), "{problems:?}");
    Mixer::new(Arc::new(bank), p.tick(), LATENCY)
}

/// Renders `frames` frames; returns the left channel.
pub fn render(mixer: &mut Mixer, frames: usize) -> Vec<f32> {
    let mut out = vec![0.0; frames * 2];
    mixer.render(&mut out);
    out.chunks(2).map(|f| f[0]).collect()
}

pub fn play(tick: u64, sound: SoundId) -> Message {
    Message::Play { tick, sound }
}

pub fn rate(tick: u64, r: f32) -> Message {
    Message::Rate { tick, clock: GAME, rate: r }
}

pub fn secs(n: i64, d: i64) -> Time {
    Time::from_ratio(n, d)
}

/// The first and one past the last index that isn't silent.
pub fn span(samples: &[f32]) -> (usize, usize) {
    let first = samples.iter().position(|s| *s != 0.0).expect("something plays");
    let last = samples.iter().rposition(|s| *s != 0.0).unwrap();
    (first, last + 1)
}

/// Runs the mixer the way the player does: each tick, the frame and what
/// `messages` gives for it, then a tick of audio. Then `tail` more frames.
/// Tick `t` starts at `LATENCY + t * TICK`.
pub fn realtime(
    mixer: &mut Mixer,
    ticks: u64,
    tail: usize,
    mut messages: impl FnMut(u64) -> Vec<Message>,
) -> Vec<f32> {
    let mut out = Vec::new();
    for t in 0..ticks {
        mixer.send(Message::Frame(t));
        for message in messages(t) {
            mixer.send(message);
        }
        out.extend(render(mixer, TICK));
    }
    out.extend(render(mixer, tail));
    out
}
