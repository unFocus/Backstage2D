//! Backstage2D's audio (ADR 0012): sound files decoded and synths and songs
//! baked at load, a mixer that follows the world's clocks, and the feed
//! from `step` to the mixer.
//!
//! Only the player links it; the editor's tools never do. The mixer renders
//! into any buffer, so tests run it offline with no device; [`Output`]
//! plays it on the device.

#![forbid(unsafe_code)]

pub mod decode;
pub mod feed;
pub mod mixer;
pub mod output;
pub mod song;
pub mod synth;

pub use decode::{Clip, DecodeError, decode};
pub use feed::Feed;
pub use mixer::{Bank, BankSound, LoadProblem, Message, Mixer, RATE};
pub use output::{Adapter, Output, OutputError};
pub use song::{BankSong, Onset, bake_song};
pub use synth::bake;

#[cfg(test)]
#[path = "../tests/common/ogg.rs"]
pub(crate) mod ogg_files;

#[cfg(test)]
pub(crate) mod tests {
    /// A decaying 440 Hz tone, 0.25 s at 48 kHz, mono:
    /// `0.5 sin(2π 440 t) e^(-6t)`. Made with
    /// `ffmpeg -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)*exp(-6*t):s=48000:d=0.25" -c:a pcm_s24le tone.wav`
    /// and `opusenc --bitrate 64 --comp 10 --discard-comments tone.wav tone.opus`.
    pub const TONE_OPUS: &[u8] = include_bytes!("../tests/fixtures/tone.opus");

    pub fn tone(t: f64) -> f64 {
        0.5 * (std::f64::consts::TAU * 440.0 * t).sin() * (-6.0 * t).exp()
    }

    /// The same tone as a 16-bit WAV.
    pub fn tone_wav() -> Vec<u8> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 48_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut bytes = std::io::Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
        for i in 0..12_000 {
            writer.write_sample((tone(i as f64 / 48_000.0) * 32767.0) as i16).unwrap();
        }
        writer.finalize().unwrap();
        bytes.into_inner()
    }

    #[test]
    fn opus_decodes_to_exactly_what_was_encoded() {
        let clip = crate::decode(TONE_OPUS).unwrap();
        assert_eq!((clip.rate, clip.channels), (48_000, 1));
        assert_eq!(clip.frames(), 12_000, "pre-skip and end padding trimmed");
        // Lossy, so compare shapes: correlation with the formula.
        let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
        for (i, &y) in clip.samples.iter().enumerate() {
            let x = tone(i as f64 / 48_000.0);
            xy += x * y as f64;
            xx += x * x;
            yy += (y as f64).powi(2);
        }
        let r = xy / (xx * yy).sqrt();
        assert!(r > 0.99, "correlation {r}");
    }
}
