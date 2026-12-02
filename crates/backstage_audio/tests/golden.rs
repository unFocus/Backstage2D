//! Golden audio: a short scripted game rendered offline, through `step`, the
//! feed, and the mixer, the way the player runs them, and compared with
//! `tests/golden/scene.wav` within a tolerance (floating point isn't
//! bit-exact across platforms). `BACKSTAGE_BLESS=1` rewrites it: listen to
//! it first.

mod common;

use backstage_audio::{Feed, Message};
use backstage_core::{Cx, Game, InputFrame, Rate, Time, step};
use common::*;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The tone (on the `game` clock) at tick 0; the clock at half speed from
/// tick 20 and the tone again (lower, longer); the tone at full speed at
/// tick 45 with a 10-tick hit-stop three ticks in; a short `ramp` sweep
/// at tick 70; the `chirp` synth at tick 78.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Scene;

impl Game for Scene {
    fn tick(&mut self, cx: &mut Cx) {
        match cx.ticks() {
            0 => _ = cx.play_sound("tone"),
            20 => {
                cx.set_clock_rate("game", Rate::new(1, 2).unwrap());
                cx.play_sound("tone");
            }
            45 => {
                cx.set_clock_rate("game", Rate::ONE);
                cx.play_sound("tone");
            }
            48 => _ = cx.hit_stop("game", Time::from_ratio(10, 60)),
            70 => _ = cx.play_sound("ramp"),
            78 => _ = cx.play_sound("chirp"),
            _ => {}
        }
    }
}

const TICKS: u64 = 90;

fn render_scene() -> Vec<f32> {
    let (p, _) = project();
    let mut m = mixer();
    let mut game = Scene;
    let mut world = backstage_core::game::start(&p, &mut game);
    let mut feed = Feed::new(&world);
    let mut out = vec![0.0f32; 2 * TICK];
    let mut all = Vec::new();
    for _ in 0..TICKS {
        step(&p, &mut world, &mut game, &InputFrame::default());
        m.send(Message::Frame(world.ticks() - 1));
        for message in feed.tick(&p, &world) {
            m.send(message);
        }
        m.render(&mut out);
        all.extend_from_slice(&out);
    }
    all
}

fn golden() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/scene.wav")
}

#[test]
fn a_scripted_scene_sounds_as_it_did() {
    let rendered = render_scene();
    assert_eq!(rendered.len(), 2 * TICK * TICKS as usize);
    if std::env::var("BACKSTAGE_BLESS").is_ok_and(|v| v == "1") {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: backstage_audio::RATE,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        std::fs::create_dir_all(golden().parent().unwrap()).unwrap();
        let mut writer = hound::WavWriter::create(golden(), spec).unwrap();
        for &s in &rendered {
            writer.write_sample((s * 32767.0).round() as i16).unwrap();
        }
        writer.finalize().unwrap();
        return;
    }
    let reader =
        hound::WavReader::open(golden()).expect("tests/golden/scene.wav (BACKSTAGE_BLESS=1 writes it)");
    let expected: Vec<f32> = reader.into_samples::<i16>().map(|s| s.unwrap() as f32 / 32767.0).collect();
    assert_eq!(expected.len(), rendered.len(), "length");
    let worst = expected.iter().zip(&rendered).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
    assert!(worst < 2e-3, "differs by up to {worst}");
    assert!(rendered.iter().any(|&s| s.abs() > 0.1), "not silent");
}
