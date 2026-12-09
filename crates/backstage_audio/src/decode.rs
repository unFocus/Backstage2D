//! Sound files into samples: WAV and Ogg Opus, the two formats the engine
//! plays (ADR 0012). Everything is decoded once, at load, into a [`Clip`].
//!
//! Files are told apart by their first bytes, not their names. Bad files are
//! errors, never panics: they come from users.

use std::io::Cursor;
use std::sync::Arc;

use symphonia_core::audio::{Channels, Position};
use symphonia_core::codecs::audio::well_known::CODEC_ID_OPUS;
use symphonia_core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia_core::packet::PacketRef;
use symphonia_core::units::{Duration, Timestamp};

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
const OPUS_RATE: u32 = 48_000;

/// Ogg Opus (RFC 7845): the first logical stream, decoded at 48 kHz, with
/// the encoder's delay (pre-skip) and the end padding trimmed by the last
/// granule position, so the clip is exactly as long as what was encoded and
/// loops are gapless. The header's output gain is applied.
pub fn ogg_opus(bytes: &[u8]) -> Result<Clip, DecodeError> {
    let ogg = |e: ogg::OggReadError| DecodeError::Ogg(e.to_string());
    let opus = |e: symphonia_core::errors::Error| DecodeError::Opus(e.to_string());
    let mut reader = ogg::PacketReader::new(Cursor::new(bytes));
    let head = reader.read_packet().map_err(ogg)?.ok_or(DecodeError::Empty)?;
    let serial = head.stream_serial();
    let head = OpusHead::parse(&head.data)?;
    let n = match head.channels {
        1 | 2 => head.channels as usize,
        n => return Err(DecodeError::Channels(n as u16)),
    };
    let mut decoder = opus_decoder(n)?;
    let mut samples = Vec::new();
    let mut frame: Vec<f32> = Vec::new();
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
        // An empty packet carries no audio. A decoder treats one as a lost
        // packet and conceals it, so skip it.
        if !packet.data.is_empty() {
            let packet_ref = PacketRef::new(0, Timestamp::from(0u32), Duration::from(0u64), &packet.data);
            decoder.decode_ref(&packet_ref).map_err(opus)?.copy_to_vec_interleaved(&mut frame);
            samples.extend_from_slice(&frame);
        }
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

/// An Opus decoder (`symphonia-opus`, safe Rust) for 1 or 2 channels at
/// 48 kHz. It is given no `OpusHead`, so pre-skip and gain are ours to apply.
fn opus_decoder(channels: usize) -> Result<symphonia_opus::OpusDecoder, DecodeError> {
    let layout = match channels {
        1 => Position::FRONT_CENTER,
        _ => Position::FRONT_LEFT | Position::FRONT_RIGHT,
    };
    let mut params = AudioCodecParameters::new();
    params.for_codec(CODEC_ID_OPUS).with_sample_rate(OPUS_RATE).with_channels(Channels::Positioned(layout));
    symphonia_opus::OpusDecoder::try_new(&params, &AudioDecoderOptions::default())
        .map_err(|e| DecodeError::Opus(e.to_string()))
}

/// The identification header.
struct OpusHead {
    channels: u8,
    pre_skip: u16,
    /// Q7.8 dB.
    output_gain: i16,
}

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

    /// Stereo CELT: 0.25 s at 48 kHz, 440 Hz decaying sine on left, 660 Hz on
    /// right. Made with:
    /// `ffmpeg -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)*exp(-6*t)|0.5*sin(2*PI*660*t)*exp(-6*t):s=48000:d=0.25:c=stereo" -c:a pcm_s24le stereo.wav`
    /// and `opusenc --bitrate 96 --comp 10 --discard-comments stereo.wav stereo.opus`.
    const STEREO_OPUS: &[u8] = include_bytes!("../tests/fixtures/stereo.opus");
    /// Mono SILK: 0.25 s at 48 kHz, 300 Hz decaying sine at 12 kbps speech.
    /// Made with:
    /// `ffmpeg -f lavfi -i "aevalsrc=0.5*sin(2*PI*300*t)*exp(-4*t):s=48000:d=0.25" -c:a pcm_s24le silk.wav`
    /// and `opusenc --bitrate 12 --speech --comp 10 --discard-comments silk.wav silk.opus`.
    const SILK_OPUS: &[u8] = include_bytes!("../tests/fixtures/silk.opus");
    /// Mono Hybrid: 0.25 s at 48 kHz, 300 Hz + 6000 Hz tones at 32 kbps speech.
    /// Made with:
    /// `ffmpeg -f lavfi -i "aevalsrc=0.3*sin(2*PI*300*t)+0.2*sin(2*PI*6000*t):s=48000:d=0.25" -c:a pcm_s24le hybrid.wav`
    /// and `opusenc --bitrate 32 --speech --comp 10 --discard-comments hybrid.wav hybrid.opus`.
    const HYBRID_OPUS: &[u8] = include_bytes!("../tests/fixtures/hybrid.opus");

    fn correlation(samples: impl Iterator<Item = f32>, expected: impl Fn(f64) -> f64) -> f64 {
        let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
        for (i, y) in samples.enumerate() {
            let x = expected(i as f64 / 48_000.0);
            xy += x * y as f64;
            xx += x * x;
            yy += (y as f64).powi(2);
        }
        xy / (xx * yy).sqrt()
    }

    #[test]
    fn opus_stereo_celt_decodes_both_channels_accurately() {
        let clip = decode(STEREO_OPUS).unwrap();
        assert_eq!((clip.rate, clip.channels), (48_000, 2));
        assert_eq!(clip.frames(), 12_000, "pre-skip and end padding trimmed");
        let left = |t: f64| 0.5 * (std::f64::consts::TAU * 440.0 * t).sin() * (-6.0 * t).exp();
        let right = |t: f64| 0.5 * (std::f64::consts::TAU * 660.0 * t).sin() * (-6.0 * t).exp();
        let r_left = correlation(clip.samples.iter().step_by(2).copied(), left);
        let r_right = correlation(clip.samples.iter().skip(1).step_by(2).copied(), right);
        let cross = correlation(clip.samples.iter().step_by(2).copied(), right).abs();
        assert!(r_left > 0.99, "left correlation {r_left}");
        assert!(r_right > 0.99, "right correlation {r_right}");
        assert!(cross < 0.05, "left/right crosstalk {cross}");
    }

    #[test]
    fn opus_silk_and_hybrid_modes_decode_accurately() {
        let silk = decode(SILK_OPUS).unwrap();
        assert_eq!((silk.rate, silk.channels), (48_000, 1));
        assert_eq!(silk.frames(), 12_000);
        let r_silk = correlation(silk.samples.iter().copied(), |t| {
            0.5 * (std::f64::consts::TAU * 300.0 * t).sin() * (-4.0 * t).exp()
        });
        assert!(r_silk > 0.99, "SILK correlation {r_silk}");

        let hybrid = decode(HYBRID_OPUS).unwrap();
        assert_eq!((hybrid.rate, hybrid.channels), (48_000, 1));
        assert_eq!(hybrid.frames(), 12_000);
        // Check both tones via peak correlation within ±2 samples (0.04 ms),
        // tolerating minor group-delay differences in the SILK upsampler.
        let expected = |t: f64| {
            0.3 * (std::f64::consts::TAU * 300.0 * t).sin() + 0.2 * (std::f64::consts::TAU * 6000.0 * t).sin()
        };
        let peak = (-2isize..=2)
            .map(|lag| {
                let offset = lag as f64 / 48_000.0;
                correlation(hybrid.samples.iter().copied(), |t| expected(t + offset))
            })
            .fold(f64::NEG_INFINITY, f64::max);
        assert!(peak > 0.97, "Hybrid peak correlation {peak}");
    }

    #[test]
    fn unplayable_opus_headers_are_errors() {
        assert!(matches!(OpusHead::parse(b"not an opus head"), Err(DecodeError::Opus(_))));
        let mut head = [0u8; 19];
        head[..8].copy_from_slice(b"OpusHead");
        head[8] = 1; // version 1
        head[9] = 2; // stereo
        assert!(OpusHead::parse(&head).is_ok());

        head[8] = 0x10; // major version 1 (unsupported)
        assert!(matches!(OpusHead::parse(&head), Err(DecodeError::Opus(_))));
        head[8] = 1;

        head[18] = 1; // channel mapping family 1 (unsupported)
        assert!(matches!(OpusHead::parse(&head), Err(DecodeError::Opus(_))));
    }

    /// RFC 8251's conformance vectors through the decoder `ogg_opus` builds,
    /// in stereo and mono. Each packet's final range must match the
    /// encoder's (the range decoder's state, bit for bit, as `opus_demo`
    /// checks it). Away from losses, the stereo output must be within 40 dB
    /// of one of the two reference decodes RFC 8251 allows (`.dec` and
    /// `m.dec`, both stereo); it is about 85 dB from libopus. Empty packets
    /// are losses and are concealed, as in `opus_demo`.
    /// Needs the vectors unpacked in `OPUS_TESTVECTORS_DIR`; CI fetches them:
    /// `OPUS_TESTVECTORS_DIR=… cargo test -p backstage_audio --lib rfc8251 -- --ignored`.
    #[test]
    #[ignore = "needs the RFC 8251 test vectors"]
    fn rfc8251_vectors_decode_conformantly() {
        let dir = std::env::var_os("OPUS_TESTVECTORS_DIR")
            .map(std::path::PathBuf::from)
            .expect("set OPUS_TESTVECTORS_DIR to the unpacked RFC 8251 test vectors");
        let mut report = Vec::new();
        for vector in 1..=12 {
            let name = format!("testvector{vector:02}");
            let bit = std::fs::read(dir.join(format!("{name}.bit"))).unwrap();
            let (stereo, compared, packets) = decode_vector(&bit, 2, &name);
            let (mono, _, _) = decode_vector(&bit, 1, &name);
            assert_eq!(mono.len() * 2, stereo.len(), "{name}: mono length");
            let snr = |suffix: &str| {
                let pcm = std::fs::read(dir.join(format!("{name}{suffix}.dec"))).unwrap();
                let reference =
                    pcm.as_chunks::<2>().0.iter().map(|&b| i16::from_le_bytes(b) as f64 / 32768.0);
                assert_eq!(reference.len(), stereo.len(), "{name}{suffix}.dec: length");
                let (mut signal, mut noise) = (0.0, 0.0);
                for ((r, &o), _) in reference.zip(&stereo).zip(&compared).filter(|(_, c)| **c) {
                    signal += r * r;
                    noise += (o as f64 - r).powi(2);
                }
                10.0 * (signal / noise.max(1e-12)).log10()
            };
            let (snr, snr_m) = (snr(""), snr("m"));
            report
                .push(format!("{name}: {packets} packets, {snr:.1} dB from .dec, {snr_m:.1} dB from m.dec"));
            assert!(snr.max(snr_m) > 40.0, "{name}: {snr:.1} / {snr_m:.1} dB from the references");
        }
        println!("{}", report.join("\n"));
    }

    /// Decodes an `opus_demo` `.bit` file, checking final ranges: the
    /// interleaved output, which of its samples to compare (concealment isn't
    /// specified bit for bit, and CELT takes a few hundred ms to settle after
    /// one, so a lost packet's output and the next 25 packets' are left out),
    /// and the packet count.
    fn decode_vector(bit: &[u8], channels: usize, name: &str) -> (Vec<f32>, Vec<bool>, usize) {
        const SETTLE: usize = 25;
        let mut decoder = opus_decoder(channels).unwrap();
        let (mut out, mut frame, mut compared) = (Vec::<f32>::new(), Vec::<f32>::new(), Vec::new());
        let (mut rest, mut index, mut lost_before, mut since_loss) = (bit, 0, true, 0usize);
        while rest.len() >= 8 {
            let len = u32::from_be_bytes(rest[..4].try_into().unwrap()) as usize;
            let range = u32::from_be_bytes(rest[4..8].try_into().unwrap());
            let payload = &rest[8..8 + len];
            rest = &rest[8 + len..];
            let packet = PacketRef::new(0, Timestamp::from(0u32), Duration::from(0u64), payload);
            decoder.decode_ref(&packet).unwrap().copy_to_vec_interleaved(&mut frame);
            out.extend_from_slice(&frame);
            let lost = payload.is_empty();
            since_loss = if lost { 0 } else { since_loss + 1 };
            compared.resize(out.len(), since_loss > SETTLE);
            if range != 0 && !lost && !lost_before {
                assert_eq!(
                    decoder.final_range(),
                    range,
                    "{name} ({channels} ch), packet {index}: final range"
                );
            }
            lost_before = lost;
            index += 1;
        }
        (out, compared, index)
    }

    proptest! {
        /// Damaged files are errors (or, rarely, still decode), never
        /// panics.
        #[test]
        fn damaged_files_never_panic(cut in 0usize..6000, flips in proptest::collection::vec((0usize..6000, any::<u8>()), 0..8)) {
            for original in [crate::tests::TONE_OPUS, STEREO_OPUS, SILK_OPUS, HYBRID_OPUS, &crate::tests::tone_wav()[..]] {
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
