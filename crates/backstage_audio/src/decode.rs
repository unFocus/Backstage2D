//! Sound files into samples: WAV and Ogg Opus, the two formats the engine
//! plays (ADR 0012). Everything is decoded once, at load, into a [`Clip`].
//!
//! Files are told apart by their first bytes, not their names. Bad files are
//! errors, never panics: they come from users.

use std::io::Cursor;
use std::sync::Arc;

/// Decoded sound: interleaved `f32` samples at the file's own rate. The
/// mixer resamples as it plays, so files at any rate play at the right
/// pitch. Cloning shares the samples.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    /// Frames per second.
    pub rate: u32,
    /// 1 (mono) or 2 (stereo).
    pub channels: u16,
    pub samples: Arc<[f32]>,
}

impl Clip {
    /// Samples per channel.
    pub fn frames(&self) -> usize {
        self.samples.len() / self.channels as usize
    }

    /// The left and right sample of frame `i` (mono plays on both). Zero
    /// outside the clip.
    pub fn frame(&self, i: isize) -> (f32, f32) {
        if i < 0 || i as usize >= self.frames() {
            return (0.0, 0.0);
        }
        let i = i as usize;
        match self.channels {
            1 => (self.samples[i], self.samples[i]),
            _ => (self.samples[2 * i], self.samples[2 * i + 1]),
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DecodeError {
    #[error("not a WAV or Ogg Opus file")]
    UnknownFormat,
    #[error("WAV: {0}")]
    Wav(String),
    #[error("Ogg: {0}")]
    Ogg(String),
    #[error("Opus: {0}")]
    Opus(String),
    #[error("{0} channels; only mono and stereo play")]
    Channels(u16),
    #[error("no audio in the file")]
    Empty,
    #[error("the file is missing")]
    Missing,
}

/// Decodes a WAV or Ogg Opus file.
pub fn decode(bytes: &[u8]) -> Result<Clip, DecodeError> {
    match bytes.get(..4) {
        Some(b"RIFF") => wav(bytes),
        Some(b"OggS") => ogg_opus(bytes),
        _ => Err(DecodeError::UnknownFormat),
    }
}

/// WAV: 8-, 16-, 24-, or 32-bit integer PCM, or 32-bit float.
pub fn wav(bytes: &[u8]) -> Result<Clip, DecodeError> {
    let err = |e: hound::Error| DecodeError::Wav(e.to_string());
    let reader = hound::WavReader::new(Cursor::new(bytes)).map_err(err)?;
    let spec = reader.spec();
    if !(1..=2).contains(&spec.channels) {
        return Err(DecodeError::Channels(spec.channels));
    }
    if spec.sample_rate == 0 {
        return Err(DecodeError::Wav("a sample rate of 0".into()));
    }
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader.into_samples::<f32>().collect::<Result<_, _>>().map_err(err)?,
        hound::SampleFormat::Int => {
            let scale = 1.0 / (1i64 << (spec.bits_per_sample.clamp(1, 32) - 1)) as f32;
            reader
                .into_samples::<i32>()
                .map(|s| s.map(|s| s as f32 * scale))
                .collect::<Result<_, _>>()
                .map_err(err)?
        }
    };
    if samples.is_empty() {
        return Err(DecodeError::Empty);
    }
    Ok(Clip { rate: spec.sample_rate, channels: spec.channels, samples: samples.into() })
}

/// The rate Opus decodes at, and the mixer's.
#[cfg(not(target_arch = "wasm32"))]
const OPUS_RATE: u32 = 48_000;
/// The longest Opus packet: 120 ms at 48 kHz.
#[cfg(not(target_arch = "wasm32"))]
const MAX_PACKET_FRAMES: usize = 5760;

/// Ogg Opus (RFC 7845): the first logical stream, decoded at 48 kHz, with
/// the encoder's delay (pre-skip) and the end padding trimmed by the last
/// granule position, so the clip is exactly as long as what was encoded and
/// loops are gapless. The header's output gain is applied.
#[cfg(not(target_arch = "wasm32"))]
pub fn ogg_opus(bytes: &[u8]) -> Result<Clip, DecodeError> {
    let ogg = |e: ogg::OggReadError| DecodeError::Ogg(e.to_string());
    let opus = |e: opus::Error| DecodeError::Opus(e.to_string());
    let mut reader = ogg::PacketReader::new(Cursor::new(bytes));
    let head = reader.read_packet().map_err(ogg)?.ok_or(DecodeError::Empty)?;
    let serial = head.stream_serial();
    let head = OpusHead::parse(&head.data)?;
    let channels = match head.channels {
        1 => opus::Channels::Mono,
        2 => opus::Channels::Stereo,
        n => return Err(DecodeError::Channels(n as u16)),
    };
    let mut decoder = opus::Decoder::new(OPUS_RATE, channels).map_err(opus)?;
    let n = head.channels as usize;
    let mut samples = Vec::new();
    let mut buffer = vec![0f32; MAX_PACKET_FRAMES * n];
    let mut tags = false;
    let mut end = None;
    while let Some(packet) = reader.read_packet().map_err(ogg)? {
        if packet.stream_serial() != serial {
            continue;
        }
        if !tags {
            if !packet.data.starts_with(b"OpusTags") {
                return Err(DecodeError::Opus("no OpusTags header".into()));
            }
            tags = true;
            continue;
        }
        let frames = decoder.decode_float(&packet.data, &mut buffer, false).map_err(opus)?;
        samples.extend_from_slice(&buffer[..frames * n]);
        if packet.last_in_page() {
            end = Some(packet.absgp_page());
        }
        if packet.last_in_stream() {
            break;
        }
    }
    // Granule positions count 48 kHz frames from the start of decoding,
    // pre-skip included.
    let skip = head.pre_skip as usize;
    let decoded = samples.len() / n;
    let last = end.map_or(decoded, |g| (g as usize).min(decoded));
    if last <= skip {
        return Err(DecodeError::Empty);
    }
    let gain = 10f32.powf(head.output_gain as f32 / (20.0 * 256.0));
    let trimmed: Vec<f32> = samples[skip * n..last * n].iter().map(|s| s * gain).collect();
    Ok(Clip { rate: OPUS_RATE, channels: head.channels as u16, samples: trimmed.into() })
}

/// Ogg Opus decoding is native-only until a pure-Rust decoder replaces
/// libopus (ADR 0012 follow-up).
#[cfg(target_arch = "wasm32")]
pub fn ogg_opus(_bytes: &[u8]) -> Result<Clip, DecodeError> {
    Err(DecodeError::Opus("Ogg Opus decoding is not yet supported on web".into()))
}

/// The identification header.
#[cfg(not(target_arch = "wasm32"))]
struct OpusHead {
    channels: u8,
    pre_skip: u16,
    /// Q7.8 dB.
    output_gain: i16,
}

#[cfg(not(target_arch = "wasm32"))]
impl OpusHead {
    fn parse(data: &[u8]) -> Result<Self, DecodeError> {
        if data.len() < 19 || !data.starts_with(b"OpusHead") {
            return Err(DecodeError::Opus("no OpusHead header".into()));
        }
        if data[8] >> 4 != 0 {
            return Err(DecodeError::Opus(format!("version {} isn't supported", data[8])));
        }
        let mapping = data[18];
        if mapping != 0 {
            return Err(DecodeError::Opus(format!("channel mapping family {mapping} isn't supported")));
        }
        Ok(OpusHead {
            channels: data[9],
            pre_skip: u16::from_le_bytes([data[10], data[11]]),
            output_gain: i16::from_le_bytes([data[16], data[17]]),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn write_wav(spec: hound::WavSpec, samples: &[f64]) -> Vec<u8> {
        let mut bytes = Cursor::new(Vec::new());
        let mut writer = hound::WavWriter::new(&mut bytes, spec).unwrap();
        for &s in samples {
            match (spec.sample_format, spec.bits_per_sample) {
                (hound::SampleFormat::Float, _) => writer.write_sample(s as f32).unwrap(),
                (_, 8) => writer.write_sample((s * 128.0) as i8).unwrap(),
                (_, 16) => writer.write_sample((s * 32768.0) as i16).unwrap(),
                (_, bits) => writer.write_sample((s * (1i64 << (bits - 1)) as f64) as i32).unwrap(),
            }
        }
        writer.finalize().unwrap();
        bytes.into_inner()
    }

    #[test]
    fn wav_in_every_sample_format() {
        let samples = [0.0, 0.5, -0.5, -1.0, 0.25, 0.75];
        for (format, bits) in [
            (hound::SampleFormat::Int, 8),
            (hound::SampleFormat::Int, 16),
            (hound::SampleFormat::Int, 24),
            (hound::SampleFormat::Int, 32),
            (hound::SampleFormat::Float, 32),
        ] {
            for channels in [1, 2] {
                let spec = hound::WavSpec {
                    channels,
                    sample_rate: 22_050,
                    bits_per_sample: bits,
                    sample_format: format,
                };
                let clip = decode(&write_wav(spec, &samples)).unwrap();
                assert_eq!((clip.rate, clip.channels), (22_050, channels));
                assert_eq!(clip.frames(), samples.len() / channels as usize);
                let decoded: Vec<f64> = clip.samples.iter().map(|&s| s as f64).collect();
                assert_eq!(decoded, samples, "{format:?} {bits}-bit, {channels} channels");
            }
        }
    }

    #[test]
    fn frames_read_mono_on_both_sides_and_silence_outside() {
        let mono = Clip { rate: 8000, channels: 1, samples: vec![0.5, -0.5].into() };
        assert_eq!(mono.frame(1), (-0.5, -0.5));
        assert_eq!(mono.frame(-1), (0.0, 0.0));
        assert_eq!(mono.frame(2), (0.0, 0.0));
        let stereo = Clip { rate: 8000, channels: 2, samples: vec![0.1, 0.2, 0.3, 0.4].into() };
        assert_eq!(stereo.frame(1), (0.3, 0.4));
        assert_eq!(stereo.frames(), 2);
    }

    #[test]
    fn unplayable_wavs_are_errors() {
        let spec = hound::WavSpec {
            channels: 3,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        assert_eq!(decode(&write_wav(spec, &[0.0; 6])), Err(DecodeError::Channels(3)));
        let spec = hound::WavSpec { channels: 1, ..spec };
        assert_eq!(decode(&write_wav(spec, &[])), Err(DecodeError::Empty));
        assert_eq!(decode(b"ID3 an mp3"), Err(DecodeError::UnknownFormat));
        assert_eq!(decode(b""), Err(DecodeError::UnknownFormat));
    }

    proptest! {
        /// Damaged files are errors (or, rarely, still decode), never
        /// panics.
        #[test]
        fn damaged_files_never_panic(cut in 0usize..4000, flips in proptest::collection::vec((0usize..4000, any::<u8>()), 0..8)) {
            for original in [crate::tests::TONE_OPUS, &crate::tests::tone_wav()[..]] {
                let mut bytes = original.to_vec();
                for &(at, value) in &flips {
                    if let Some(b) = bytes.get_mut(at) {
                        *b = value;
                    }
                }
                bytes.truncate(cut.min(bytes.len()));
                let _ = decode(&bytes);
            }
        }
    }
}
