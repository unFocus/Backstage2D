//! The adapter from the mixer's 48 kHz stereo to a device's rate and
//! channels.

mod common;

use backstage_audio::{Adapter, Message};
use common::*;

/// Plays `ramp` (on the `game` clock, at speed 1) and adapts `frames`
/// device frames; returns them interleaved.
fn adapted(rate: u32, channels: usize, frames: usize) -> Vec<f32> {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(play(0, RAMP));
    let mut adapter = Adapter::new(rate, channels);
    let mut out = vec![f32::NAN; frames * channels];
    adapter.fill(&mut m, frames, |i, c, v| out[i * channels + c] = v);
    out
}

#[test]
fn at_the_mixers_rate_it_passes_frames_through_one_late() {
    let mut m = mixer();
    m.send(Message::Frame(0));
    m.send(play(0, RAMP));
    let direct = render(&mut m, 4000);
    let out = adapted(48_000, 2, 4001);
    let left: Vec<f32> = out.chunks(2).skip(1).map(|f| f[0]).collect();
    assert!(left == direct, "the same samples, a frame later");
    assert!(out.chunks(2).all(|f| f[0] == f[1]), "mono sounds on both sides");
}

#[test]
fn another_rate_keeps_the_timing() {
    // The ramp starts 50 ms in and lasts 1000 / 48000 s, at any rate.
    for rate in [44_100, 96_000, 22_050] {
        let out = adapted(rate, 2, rate as usize / 10);
        let left: Vec<f32> = out.chunks(2).map(|f| f[0]).collect();
        let (start, end) = span(&left);
        let seconds = |i: usize| i as f64 / rate as f64;
        assert!((seconds(start) - 0.05).abs() < 2.0 / rate as f64, "{rate}: starts at {}", seconds(start));
        assert!(
            (seconds(end) - 0.05 - 1000.0 / 48_000.0).abs() < 3.0 / rate as f64,
            "{rate}: ends at {}",
            seconds(end)
        );
        let peak = left.iter().cloned().fold(0.0, f32::max);
        assert!(peak > 0.95, "{rate}: peak {peak}");
    }
}

#[test]
fn channels() {
    let mono = adapted(48_000, 1, 3000);
    let stereo = adapted(48_000, 2, 3000);
    assert!(
        mono.iter().zip(stereo.chunks(2)).all(|(m, s)| *m == 0.5 * (s[0] + s[1])),
        "mono mixes both sides"
    );
    let surround = adapted(48_000, 6, 3000);
    for (frame, s) in surround.chunks(6).zip(stereo.chunks(2)) {
        assert_eq!(&frame[..2], s);
        assert!(frame[2..].iter().all(|&v| v == 0.0), "the rest are silent");
    }
}
