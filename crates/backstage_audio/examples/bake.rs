//! Writes a project's sounds as WAVs to listen to: synths baked and files
//! decoded, the way the player loads them, and songs played once through
//! the mixer at their own tempo (on a clock at rate 1).
//!
//! `cargo run -p backstage_audio --example bake -- samples/brick_breaker.bs2d out/`
//! writes `out/<sound>.wav` (or `<sound>-<n>.wav` for a sound with several
//! sources). The argument is a project folder or a `.bs2m` movie.

use backstage_audio::{Bank, Clip, Message, Mixer, RATE};
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::Arc;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    let [from, out] = args.as_slice() else {
        return Err("usage: bake <project folder or movie> <output folder>".into());
    };
    let (project, files) = if from.is_dir() {
        let project = backstage_core::load(from)?;
        let files = backstage_core::load_asset_files(&project, from)?;
        (project, files)
    } else {
        let movie = backstage_core::read_movie(&std::fs::read(from)?)?;
        (movie.project, movie.files)
    };
    let (bank, problems) = Bank::load(&project, &files);
    for problem in &problems {
        eprintln!("{problem}");
    }
    std::fs::create_dir_all(out)?;
    let bank = Arc::new(bank);
    for (&id, sound) in &project.sounds {
        let banked = bank.sound(id).expect("every sound is in the bank");
        if let Some(song) = &banked.song {
            // Once through, and a second for the last notes to ring out.
            let frames = (song.length / song.beats_per_frame).ceil() as usize + RATE as usize;
            let mut mixer = Mixer::new(Arc::clone(&bank), project.tick(), 0);
            mixer.send(Message::Frame(0));
            mixer.send(Message::Play { tick: 0, sound: id });
            let mut samples = vec![0.0; 2 * frames];
            mixer.render(&mut samples);
            let clip = Clip { rate: RATE, channels: 2, samples: samples.into() };
            report(&out.join(format!("{}.wav", sound.name)), &clip)?;
        }
        let clips = &banked.clips;
        for (n, clip) in clips.iter().enumerate() {
            let name = if clips.len() == 1 {
                format!("{}.wav", sound.name)
            } else {
                format!("{}-{n}.wav", sound.name)
            };
            report(&out.join(name), clip)?;
        }
    }
    Ok(())
}

fn report(path: &Path, clip: &Clip) -> Result<(), hound::Error> {
    write(path, clip)?;
    let secs = clip.frames() as f64 / clip.rate as f64;
    let peak = clip.samples.iter().fold(0f32, |m, s| m.max(s.abs()));
    println!("{} ({secs:.3} s, peak {peak:.2})", path.display());
    Ok(())
}

fn write(path: &Path, clip: &Clip) -> Result<(), hound::Error> {
    let spec = hound::WavSpec {
        channels: clip.channels,
        sample_rate: clip.rate,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for &s in clip.samples.iter() {
        writer.write_sample(s)?;
    }
    writer.finalize()
}
