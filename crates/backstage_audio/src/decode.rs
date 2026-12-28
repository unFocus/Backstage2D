//! Sound files into samples: WAV, Ogg Opus, and Ogg Vorbis, the formats the
//! engine plays (ADR 0012). Everything is decoded once, at load, into a [`Clip`].
//!
//! Files are told apart by their first bytes, not their names. Bad files are
//! errors, never panics: they come from users.

use std::io::Cursor;
use std::sync::Arc;

#[cfg(test)]
use symphonia_core::audio::{Channels, Position};
#[cfg(test)]
use symphonia_core::codecs::audio::AudioCodecParameters;
use symphonia_core::codecs::audio::well_known::{CODEC_ID_OPUS, CODEC_ID_VORBIS};
use symphonia_core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia_core::formats::{FormatOptions, FormatReader};
use symphonia_core::io::{BitReaderRtl, MediaSourceStream, ReadBitsRtl};
use symphonia_format_ogg::OggReader;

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
    #[error("not a WAV, Ogg Opus, or Ogg Vorbis file")]
    UnknownFormat,
    #[error("WAV: {0}")]
    Wav(String),
    #[error("Ogg: {0}")]
    Ogg(String),
    #[error("Opus: {0}")]
    Opus(String),
    #[error("Vorbis: {0}")]
    Vorbis(String),
    #[error("{0} channels; only mono and stereo play")]
    Channels(u16),
    #[error("too much sound for the size of the file")]
    TooLong,
    #[error("no audio in the file")]
    Empty,
    #[error("the file is missing")]
    Missing,
}

/// The most memory sound files of `file_bytes` together may decode to: 256 MiB
/// (11 minutes of stereo at 48 kHz) and 500 times their size (Opus at about
/// 6 kbps, its lowest rate). Real files stay under it at any length. Without it
/// a small hostile one could fill the memory: one byte of Opus can stand for
/// 120 ms of sound.
///
/// Never past 512 MiB where memory is 32-bit (the web), whose 4 GiB hold a clip
/// twice while it's decoded, in buffers up to twice its size.
pub fn allowance(file_bytes: usize) -> usize {
    let most = if cfg!(target_pointer_width = "32") { 512 * 1024 * 1024 } else { usize::MAX };
    file_bytes.saturating_mul(500).saturating_add(256 * 1024 * 1024).min(most)
}

/// The most memory a Vorbis file's codebooks may take. Real ones take a few
/// MiB; 20 hostile bytes can ask for 150.
const MAX_CODEBOOKS: usize = 64 * 1024 * 1024;

/// Decodes a WAV, Ogg Opus, or Ogg Vorbis file, within its [`allowance`].
pub fn decode(bytes: &[u8]) -> Result<Clip, DecodeError> {
    decode_within(bytes, allowance(bytes.len()))
}

/// [`decode`], refusing a file as soon as its samples take more than
/// `max_bytes`.
pub fn decode_within(bytes: &[u8], max_bytes: usize) -> Result<Clip, DecodeError> {
    let max_samples = max_bytes / size_of::<f32>();
    match bytes.get(..4) {
        Some(b"RIFF") => wav(bytes, max_samples),
        // Symphonia's Vorbis code panics on some damaged files (found by
        // fuzzing), which would take the player down with it. Nothing it was
        // using outlives the call. `wasm32` can't catch a panic.
        Some(b"OggS") => std::panic::catch_unwind(|| ogg(bytes, max_samples))
            .unwrap_or_else(|_| Err(DecodeError::Ogg("the file is damaged".into()))),
        _ => Err(DecodeError::UnknownFormat),
    }
}

/// WAV: 8-, 16-, 24-, or 32-bit integer PCM, or 32-bit float.
fn wav(bytes: &[u8], max_samples: usize) -> Result<Clip, DecodeError> {
    let err = |e: hound::Error| DecodeError::Wav(e.to_string());
    let reader = hound::WavReader::new(Cursor::new(bytes)).map_err(err)?;
    let spec = reader.spec();
    if !(1..=2).contains(&spec.channels) {
        return Err(DecodeError::Channels(spec.channels));
    }
    if spec.sample_rate == 0 {
        return Err(DecodeError::Wav("a sample rate of 0".into()));
    }
    // Checked first: WAV isn't compressed, so the header says how many.
    if reader.len() as usize > max_samples {
        return Err(DecodeError::TooLong);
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

/// Ogg Opus (RFC 7845) or Ogg Vorbis, read by Symphonia's Ogg reader: the
/// first logical stream, decoded whole. Opus decodes at 48 kHz, Vorbis at
/// its own rate. The encoder's delay (Opus's pre-skip, Vorbis's first lapped
/// half) and the end padding the last granule position marks are trimmed, so
/// the clip is exactly as long as what was encoded and loops are gapless. An
/// Opus header's output gain is applied by the decoder, which the reader
/// hands the header.
fn ogg(bytes: &[u8], max_samples: usize) -> Result<Clip, DecodeError> {
    let ogg = |e: symphonia_core::errors::Error| DecodeError::Ogg(e.to_string());
    let source = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut reader = OggReader::try_new(source, FormatOptions::default()).map_err(ogg)?;
    let track = reader.tracks().first().ok_or(DecodeError::Empty)?;
    let id = track.id;
    let params = track.codec_params.as_ref().and_then(|p| p.audio()).ok_or(DecodeError::UnknownFormat)?;
    let channels = params.channels.as_ref().map_or(0, |c| c.count());
    if !(1..=2).contains(&channels) {
        return Err(DecodeError::Channels(channels as u16));
    }
    let opus = match params.codec {
        CODEC_ID_OPUS => true,
        CODEC_ID_VORBIS => false,
        _ => return Err(DecodeError::UnknownFormat),
    };
    let codec_error = |e: symphonia_core::errors::Error| match opus {
        true => DecodeError::Opus(e.to_string()),
        false => DecodeError::Vorbis(e.to_string()),
    };
    let options = AudioDecoderOptions::default();
    let mut decoder: Box<dyn AudioDecoder> = match opus {
        true => Box::new(symphonia_opus::OpusDecoder::try_new(params, &options).map_err(codec_error)?),
        false => {
            if params.extra_data.as_deref().is_some_and(|headers| codebook_memory(headers) > MAX_CODEBOOKS) {
                return Err(DecodeError::Vorbis("its codebooks are too large".into()));
            }
            Box::new(symphonia_codec_vorbis::VorbisDecoder::try_new(params, &options).map_err(codec_error)?)
        }
    };
    // Opus's pre-skip is the track's delay, not a packet trim: the Opus
    // packets' timestamps count it. Vorbis's delay is already the first
    // packet's `trim_start`, so it isn't dropped twice.
    let delay = if opus { track.delay.unwrap_or(0) as usize } else { 0 };
    let mut rate = params.sample_rate.unwrap_or(OPUS_RATE);
    let mut samples = Vec::new();
    let mut frame: Vec<f32> = Vec::new();
    while let Some(packet) = reader.next_packet().map_err(ogg)? {
        if packet.track_id != id {
            continue;
        }
        // An empty Opus packet carries no audio. A decoder treats one as a
        // lost packet and conceals it, so skip it.
        if opus && packet.data.is_empty() {
            continue;
        }
        let decoded = decoder.decode(&packet).map_err(codec_error)?;
        rate = decoded.spec().rate();
        let decoded_channels = decoded.spec().channels().count();
        if decoded_channels != channels {
            return Err(DecodeError::Channels(decoded_channels as u16));
        }
        decoded.copy_to_vec_interleaved(&mut frame);
        // The packet's trims are frames of its output to drop. Symphonia's
        // Vorbis decoder drops them itself (its output is `dur` frames);
        // symphonia-opus doesn't (its output is `block_dur`), so they're
        // ours to drop when the output is still untrimmed.
        let frames = frame.len() / channels;
        let (start, end) = if frames as u64 == packet.block_dur().get() && frames as u64 != packet.dur.get() {
            let start = (packet.trim_start.get() as usize).min(frames);
            (start, frames.saturating_sub(packet.trim_end.get() as usize).max(start))
        } else {
            (0, frames)
        };
        samples.extend_from_slice(&frame[start * channels..end * channels]);
        // The delay is dropped below, so it isn't the file's to pay for.
        if samples.len() > max_samples.saturating_add(delay * channels) {
            return Err(DecodeError::TooLong);
        }
    }
    if samples.len() <= delay * channels {
        return Err(DecodeError::Empty);
    }
    samples.drain(..delay * channels);
    if rate == 0 {
        return Err(DecodeError::Ogg("a sample rate of 0".into()));
    }
    Ok(Clip { rate, channels: channels as u16, samples: samples.into() })
}

/// About how much memory Symphonia's decoder would take for the codebooks in a
/// Vorbis file's headers, which it unpacks before any sound (section 3.2.1 of
/// the Vorbis I specification). It counts as far as the headers can be read:
/// the decoder stops at the same place, and says why.
fn codebook_memory(headers: &[u8]) -> usize {
    let mut total = 0usize;
    // The identification header is 30 bytes, then the setup header's type and
    // name are 7.
    let Some(setup) = headers.get(37..) else { return 0 };
    let mut bits = BitReaderRtl::new(setup);
    let count = bits.read_bits_leq32(8).unwrap_or(0) + 1;
    for _ in 0..count {
        if codebook(&mut bits, &mut total).is_err() || total > MAX_CODEBOOKS {
            break;
        }
    }
    total
}

/// Reads past one codebook, adding the memory it would take to `total`.
fn codebook(bits: &mut BitReaderRtl<'_>, total: &mut usize) -> std::io::Result<()> {
    let damaged = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    if bits.read_bits_leq32(24)? != 0x564342 {
        return Err(damaged());
    }
    let dimensions = bits.read_bits_leq32(16)?;
    let entries = bits.read_bits_leq32(24)?;
    // What Symphonia refuses.
    if !(1..=32).contains(&dimensions) || entries > 128 * 1024 {
        return Err(damaged());
    }
    // Entries by the length of their code.
    let mut lengths = [0usize; 33];
    if bits.read_bool()? {
        let (mut read, mut length) = (0, bits.read_bits_leq32(5)? as usize + 1);
        while read < entries {
            let left = entries - read;
            let n = bits.read_bits_leq32(u32::BITS - left.leading_zeros())?;
            if n > left || length > 32 {
                return Err(damaged());
            }
            lengths[length] += n as usize;
            read += n;
            length += 1;
        }
    } else {
        let sparse = bits.read_bool()?;
        for _ in 0..entries {
            if !sparse || bits.read_bool()? {
                lengths[bits.read_bits_leq32(5)? as usize + 1] += 1;
            }
        }
    }
    // The codes become a tree of tables, each for 8 bits of a code: 256 entries
    // of 8 bytes. A table under the first holds at least two codes.
    let tables = |bits: usize| (lengths[bits + 1..].iter().sum::<usize>() / 2).min(1 << bits);
    *total += (1 + tables(8) + tables(16) + tables(24)) * 256 * 8;

    let lookup = bits.read_bits_leq32(4)?;
    if lookup == 0 {
        return Ok(());
    }
    // Then a vector of numbers for each entry.
    *total += entries as usize * dimensions as usize * size_of::<f32>();
    bits.ignore_bits(64)?;
    let width = bits.read_bits_leq32(4)? + 1;
    bits.read_bool()?;
    let numbers = match lookup {
        // The most that, multiplied by itself for each dimension, isn't past
        // the number of entries.
        1 => (1..=entries)
            .take_while(|n| n.checked_pow(dimensions).is_some_and(|all| all <= entries))
            .last()
            .unwrap_or(0),
        2 => entries * dimensions,
        _ => return Err(damaged()),
    };
    bits.ignore_bits(numbers * width)
}

/// An Opus decoder (`symphonia-opus`, safe Rust) for 1 or 2 channels at
/// 48 kHz, given no `OpusHead`, for raw packets (the RFC 8251 vectors).
#[cfg(test)]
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ogg_files::ogg_crc;
    use proptest::prelude::*;
    use symphonia_core::packet::PacketRef;
    use symphonia_core::units::{Duration, Timestamp};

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

    /// FNV-1a over the samples' bits, with the frame count and rate.
    fn fingerprint(clip: &Clip) -> (u32, usize, u64) {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for s in clip.samples.iter() {
            for b in s.to_bits().to_le_bytes() {
                h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
            }
        }
        (clip.rate, clip.frames(), h)
    }

    /// The Opus fixtures decode to exactly the samples the `ogg`-crate
    /// decoder produced before Symphonia's Ogg reader replaced it: the same
    /// trims, the gain applied once (unity here), bit for bit.
    #[test]
    fn opus_output_is_locked() {
        let got: Vec<_> = [crate::tests::TONE_OPUS, STEREO_OPUS, SILK_OPUS, HYBRID_OPUS]
            .iter()
            .map(|bytes| fingerprint(&decode(bytes).unwrap()))
            .collect();
        let expected = [
            (48_000, 12_000, 0xf256_aaaa_ce9c_73a8),
            (48_000, 12_000, 0xb1f7_2e1d_7622_7e3d),
            (48_000, 12_000, 0xf812_c9a3_4bb8_20e6),
            (48_000, 12_000, 0x54dc_46b5_6305_3c08),
        ];
        assert_eq!(got, expected);
    }

    /// A copy of an Ogg Opus file with its `OpusHead` changed by `edit`
    /// (the header's bytes, from the magic on), its first page's CRC
    /// recomputed.
    fn with_opus_head(file: &[u8], edit: impl FnOnce(&mut [u8])) -> Vec<u8> {
        let mut bytes = file.to_vec();
        let segments = bytes[26] as usize;
        let body = 27 + segments;
        let len = body + bytes[27..body].iter().map(|&s| s as usize).sum::<usize>();
        assert!(bytes[body..].starts_with(b"OpusHead"));
        edit(&mut bytes[body..len]);
        let crc = ogg_crc(&bytes[..len]);
        bytes[22..26].copy_from_slice(&crc.to_le_bytes());
        bytes
    }

    #[test]
    fn a_recomputed_crc_leaves_the_file_as_it_was() {
        let same = with_opus_head(crate::tests::TONE_OPUS, |_| ());
        assert_eq!(same, crate::tests::TONE_OPUS);
    }

    /// The output gain (Q7.8 dB) is applied once: the decoder applies it
    /// from the header the Ogg reader hands it.
    #[test]
    fn opus_output_gain_is_applied_once() {
        let unity = decode(crate::tests::TONE_OPUS).unwrap();
        let quieter = with_opus_head(crate::tests::TONE_OPUS, |head| {
            head[16..18].copy_from_slice(&(-6i16 * 256).to_le_bytes());
        });
        let quieter = decode(&quieter).unwrap();
        assert_eq!(quieter.frames(), unity.frames());
        let gain = 10f32.powf(-6.0 / 20.0);
        for (q, u) in quieter.samples.iter().zip(unity.samples.iter()) {
            assert!((q - u * gain).abs() < 1e-5, "{q} vs {u} × {gain}");
        }
    }

    #[test]
    fn unplayable_opus_headers_are_errors() {
        let tone = crate::tests::TONE_OPUS;
        let major_version_1 = with_opus_head(tone, |head| head[8] = 0x10);
        assert!(decode(&major_version_1).is_err());
        let mapping_family_2 = with_opus_head(tone, |head| head[18] = 2);
        assert!(decode(&mapping_family_2).is_err());
    }

    /// Mono Vorbis: the tone `tone.opus` holds, 0.25 s at 48 kHz, one audio
    /// page. Made with
    /// `ffmpeg -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)*exp(-6*t):s=48000:d=0.25" -c:a libvorbis -q:a 4 -map_metadata -1 -fflags +bitexact -flags:a +bitexact tone.ogg`.
    const TONE_VORBIS: &[u8] = include_bytes!("../tests/fixtures/tone.ogg");
    /// Stereo Vorbis at 44.1 kHz: 1 s, 440 Hz left and 660 Hz right,
    /// decaying, on 11 pages. Made with
    /// `ffmpeg -f lavfi -i "aevalsrc=0.5*sin(2*PI*440*t)*exp(-2*t)|0.5*sin(2*PI*660*t)*exp(-2*t):s=44100:d=1:c=stereo" -c:a libvorbis -q:a 4 -map_metadata -1 -fflags +bitexact -flags:a +bitexact -page_duration 100000 stereo44.ogg`.
    const STEREO44_VORBIS: &[u8] = include_bytes!("../tests/fixtures/stereo44.ogg");
    /// Three-channel Vorbis, 0.05 s at 8 kHz. Made with
    /// `ffmpeg -f lavfi -i "aevalsrc=0.1*sin(2*PI*440*t)|0.1*sin(2*PI*550*t)|0.1*sin(2*PI*660*t):s=8000:d=0.05" -c:a libvorbis -q:a 0 -map_metadata -1 -fflags +bitexact -flags:a +bitexact three.ogg`.
    const THREE_VORBIS: &[u8] = include_bytes!("../tests/fixtures/three.ogg");
    /// FLAC in Ogg, which the engine doesn't play. Made with
    /// `ffmpeg -f lavfi -i "aevalsrc=0.3*sin(2*PI*300*t):s=48000:d=0.1" -c:a flac -map_metadata -1 -fflags +bitexact flac.ogg`.
    const FLAC_OGG: &[u8] = include_bytes!("../tests/fixtures/flac.ogg");

    /// Correlation with `expected`, sampled at `rate`.
    fn correlation_at(rate: f64, samples: impl Iterator<Item = f32>, expected: impl Fn(f64) -> f64) -> f64 {
        let (mut xy, mut xx, mut yy) = (0.0, 0.0, 0.0);
        for (i, y) in samples.enumerate() {
            let x = expected(i as f64 / rate);
            xy += x * y as f64;
            xx += x * x;
            yy += (y as f64).powi(2);
        }
        xy / (xx * yy).sqrt()
    }

    #[test]
    fn vorbis_decodes_to_exactly_what_was_encoded() {
        let clip = decode(TONE_VORBIS).unwrap();
        assert_eq!((clip.rate, clip.channels), (48_000, 1));
        assert_eq!(clip.frames(), 12_000, "the lapped start and end padding trimmed");
        let r = correlation_at(48_000.0, clip.samples.iter().copied(), crate::tests::tone);
        assert!(r > 0.99, "correlation {r}");
    }

    #[test]
    fn vorbis_stereo_at_its_own_rate_over_many_pages() {
        let clip = decode(STEREO44_VORBIS).unwrap();
        assert_eq!((clip.rate, clip.channels), (44_100, 2));
        assert_eq!(clip.frames(), 44_100, "the lapped start and end padding trimmed");
        let left = |t: f64| 0.5 * (std::f64::consts::TAU * 440.0 * t).sin() * (-2.0 * t).exp();
        let right = |t: f64| 0.5 * (std::f64::consts::TAU * 660.0 * t).sin() * (-2.0 * t).exp();
        let channel = |c: usize| clip.samples.iter().skip(c).step_by(2).copied();
        let r_left = correlation_at(44_100.0, channel(0), left);
        let r_right = correlation_at(44_100.0, channel(1), right);
        let cross = correlation_at(44_100.0, channel(0), right).abs();
        assert!(r_left > 0.99, "left correlation {r_left}");
        assert!(r_right > 0.99, "right correlation {r_right}");
        assert!(cross < 0.05, "left/right crosstalk {cross}");
    }

    #[test]
    fn unplayable_ogg_files_are_errors() {
        assert_eq!(decode(THREE_VORBIS), Err(DecodeError::Channels(3)));
        assert_eq!(decode(FLAC_OGG), Err(DecodeError::UnknownFormat));
        assert!(matches!(decode(b"OggS"), Err(DecodeError::Ogg(_))));
    }

    #[test]
    fn a_small_file_cant_decode_to_gigabytes() {
        // 230 s of sound at 120 ms a byte.
        let bomb = crate::ogg_files::opus_bomb(1_920);
        assert!(bomb.len() < 6_000, "{} bytes", bomb.len());
        let sound = decode(&bomb).unwrap();
        assert!(sound.frames() > 200 * 48_000, "{} frames", sound.frames());
        let size = sound.samples.len() * size_of::<f32>();
        assert!(size > 1_000 * bomb.len(), "{size} bytes from {}", bomb.len());
        assert_eq!(decode_within(&bomb, size / 2), Err(DecodeError::TooLong));

        // Past the 256 MiB any file may use, its size decides.
        let bomb = crate::ogg_files::opus_bomb(6_500);
        assert_eq!(decode(&bomb), Err(DecodeError::TooLong));
    }

    /// Found by fuzzing (docs/testing.md#fuzzing): each panics in Symphonia.
    #[test]
    fn files_that_panic_in_the_decoder_are_errors() {
        for (name, file) in [
            ("codebook-dimensions", &include_bytes!("../tests/fixtures/fuzz/codebook-dimensions.ogg")[..]),
            ("codebook-lengths", include_bytes!("../tests/fixtures/fuzz/codebook-lengths.ogg")),
            ("floor-points", include_bytes!("../tests/fixtures/fuzz/floor-points.ogg")),
        ] {
            let result =
                std::panic::catch_unwind(|| decode(file)).unwrap_or_else(|_| panic!("{name} panicked"));
            assert!(matches!(result, Err(DecodeError::Ogg(_))), "{name}: {result:?}");
        }
    }

    #[test]
    fn a_file_exactly_at_the_limit_decodes() {
        for file in [&crate::tests::tone_wav()[..], TONE_VORBIS, crate::tests::TONE_OPUS] {
            let size = decode(file).unwrap().samples.len() * size_of::<f32>();
            assert!(decode_within(file, size).is_ok());
            assert_eq!(decode_within(file, size - 4), Err(DecodeError::TooLong));
        }
    }

    /// RFC 8251's conformance vectors through the Opus decoder `ogg` builds,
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
            for original in [
                crate::tests::TONE_OPUS,
                STEREO_OPUS,
                SILK_OPUS,
                HYBRID_OPUS,
                TONE_VORBIS,
                STEREO44_VORBIS,
                FLAC_OGG,
                &crate::tests::tone_wav()[..],
            ] {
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
