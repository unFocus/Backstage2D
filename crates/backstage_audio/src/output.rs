//! The audio device: the mixer running on cpal's audio thread, fed through a
//! lock-free queue (ADR 0012, "Output").
//!
//! [`Output`] is the seam: the player sends it [`Message`]s and never touches
//! the device. Behind it, the audio callback drains the queue into the
//! mixer, renders, and converts to the device's rate, channels, and sample
//! format with an [`Adapter`]. Nothing in the callback allocates or frees:
//! the queue is fixed, the adapter's buffer is sized up front, and the
//! [`Bank`] that voices share clips with is kept alive here too.
//!
//! `BACKSTAGE_AUDIO=off` opens no device (tests set it). So does a project
//! with no sounds.

use crate::mixer::{Bank, Message, Mixer, RATE};
use backstage_core::Time;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use std::hash::{BuildHasher, RandomState};
use std::sync::Arc;

/// How far ahead of the device the mixer places ticks: 50 ms. Long enough
/// for a frame's ticks and a device buffer, short enough to feel immediate.
/// To be settled by listening (ADR 0012's open questions).
pub const LATENCY: u32 = RATE / 20;
/// Messages that can wait for the audio thread.
const QUEUE: usize = 4096;
/// Mixer frames the adapter renders at a time.
const CHUNK: usize = 256;

#[derive(Debug, thiserror::Error)]
pub enum OutputError {
    #[error("audio is off (BACKSTAGE_AUDIO=off)")]
    Off,
    #[error("no audio output device")]
    NoDevice,
    #[error("the audio device: {0}")]
    Device(String),
}

/// The device, playing a mixer.
pub struct Output {
    queue: rtrb::Producer<Message>,
    stream: cpal::Stream,
    /// The clips voices play; the audio thread must never be the one to
    /// free them.
    _bank: Arc<Bank>,
    /// What the device runs at, for the player's log.
    pub description: String,
}

impl Output {
    /// Opens the default output device and starts a mixer of `bank`'s sounds
    /// on it, for a project whose ticks are `tick` long.
    pub fn open(bank: Arc<Bank>, tick: Time) -> Result<Output, OutputError> {
        if std::env::var("BACKSTAGE_AUDIO").is_ok_and(|v| v == "off") {
            return Err(OutputError::Off);
        }
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or(OutputError::NoDevice)?;
        let (config, format) = choose_config(&device)?;
        let (producer, consumer) = rtrb::RingBuffer::new(QUEUE);
        let mut mixer = Mixer::new(Arc::clone(&bank), tick, LATENCY);
        // Other choices of source, pitch, and volume each time.
        mixer.seed(RandomState::new().hash_one(0));
        let adapter = Adapter::new(config.sample_rate, config.channels as usize);
        let state = Callback { mixer, queue: consumer, adapter };
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, &config, state),
            SampleFormat::I16 => build::<i16>(&device, &config, state),
            SampleFormat::I32 => build::<i32>(&device, &config, state),
            SampleFormat::U16 => build::<u16>(&device, &config, state),
            other => return Err(OutputError::Device(format!("unsupported sample format {other}"))),
        }?;
        stream.play().map_err(|e| OutputError::Device(e.to_string()))?;
        let description = format!(
            "{} Hz, {} channels, {format}, {} ms ahead",
            config.sample_rate,
            config.channels,
            LATENCY * 1000 / RATE
        );
        Ok(Output { queue: producer, stream, _bank: bank, description })
    }

    /// Resumes the output stream if the platform suspended it (for example,
    /// a browser `AudioContext` waiting for the first user gesture).
    pub fn resume(&self) {
        let _ = self.stream.play();
    }

    /// Queues a message for the mixer. False if the queue was full and it
    /// was dropped (the audio thread has stalled).
    pub fn send(&mut self, message: Message) -> bool {
        self.queue.push(message).is_ok()
    }
}

/// The mixer's rate if the device takes it, else its default rate (the
/// adapter resamples). `f32` if it can, and stereo if it can.
fn choose_config(device: &cpal::Device) -> Result<(StreamConfig, SampleFormat), OutputError> {
    let err = |e: cpal::Error| OutputError::Device(e.to_string());
    let score = |c: &cpal::SupportedStreamConfigRange| {
        (c.sample_format() == SampleFormat::F32, c.channels() == 2, c.channels() >= 2)
    };
    let mut at_rate: Vec<_> = device
        .supported_output_configs()
        .map_err(err)?
        .filter(|c| c.min_sample_rate() <= RATE && RATE <= c.max_sample_rate())
        .collect();
    at_rate.sort_by_key(score);
    let chosen = match at_rate.pop() {
        Some(range) => range.with_sample_rate(RATE),
        None => device.default_output_config().map_err(err)?,
    };
    Ok((chosen.config(), chosen.sample_format()))
}

struct Callback {
    mixer: Mixer,
    queue: rtrb::Consumer<Message>,
    adapter: Adapter,
}

fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut state: Callback,
) -> Result<cpal::Stream, OutputError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    let data = move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
        while let Ok(message) = state.queue.pop() {
            state.mixer.send(message);
        }
        let Callback { mixer, adapter, .. } = &mut state;
        adapter
            .fill(mixer, out.len() / channels, |i, c, value| out[i * channels + c] = T::from_sample(value));
    };
    let error = |e: cpal::Error| eprintln!("backstage_audio: {e}");
    device.build_output_stream(*config, data, error, None).map_err(|e| OutputError::Device(e.to_string()))
}

/// Turns the mixer's 48 kHz stereo into what the device wants: its rate (by
/// linear interpolation, if it isn't 48 kHz) and its channels (mono mixes
/// left and right; past two, the rest are silent).
pub struct Adapter {
    /// Mixer frames per device frame.
    step: f64,
    channels: usize,
    chunk: Vec<f32>,
    /// The next unread frame in `chunk`.
    read: usize,
    /// The two mixer frames the device's position lies between, and how far.
    a: (f32, f32),
    b: (f32, f32),
    frac: f64,
}

impl Adapter {
    pub fn new(device_rate: u32, channels: usize) -> Self {
        Adapter {
            step: RATE as f64 / device_rate.max(1) as f64,
            channels: channels.max(1),
            chunk: vec![0.0; 2 * CHUNK],
            read: CHUNK,
            a: (0.0, 0.0),
            b: (0.0, 0.0),
            frac: 1.0,
        }
    }

    /// Fills `frames` device frames, calling `write(frame, channel, value)`
    /// for each sample.
    pub fn fill(&mut self, mixer: &mut Mixer, frames: usize, mut write: impl FnMut(usize, usize, f32)) {
        for i in 0..frames {
            while self.frac >= 1.0 {
                self.a = self.b;
                self.b = self.next(mixer);
                self.frac -= 1.0;
            }
            let t = self.frac as f32;
            let l = self.a.0 + (self.b.0 - self.a.0) * t;
            let r = self.a.1 + (self.b.1 - self.a.1) * t;
            self.frac += self.step;
            match self.channels {
                1 => write(i, 0, 0.5 * (l + r)),
                n => {
                    write(i, 0, l);
                    write(i, 1, r);
                    for c in 2..n {
                        write(i, c, 0.0);
                    }
                }
            }
        }
    }

    fn next(&mut self, mixer: &mut Mixer) -> (f32, f32) {
        if self.read == CHUNK {
            mixer.render(&mut self.chunk);
            self.read = 0;
        }
        let frame = (self.chunk[2 * self.read], self.chunk[2 * self.read + 1]);
        self.read += 1;
        frame
    }
}
