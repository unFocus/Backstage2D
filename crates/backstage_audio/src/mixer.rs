//! The mixer: voices playing decoded clips at 48 kHz stereo, scheduled by
//! logic tick, following clocks by resampling (ADR 0012, "Output").
//!
//! It is plain code with no device: the player's audio callback calls
//! [`Mixer::render`], and tests call it offline. Neither [`Mixer::send`] nor
//! `render` allocates or frees: voices and pending events live in storage
//! sized up front, and clips are shared with the [`Bank`], which outlives
//! every voice.
//!
//! **Timing.** Everything the player sends is stamped with the tick it
//! happened in, and each frame's messages follow a [`Message::Frame`] naming
//! the last tick the frame ran. The first frame's last tick is placed
//! `latency` frames after the mixer's present, and every tick after that at
//! its distance in ticks from it, so ticks run together in one frame keep
//! their spacing. If the player's clock and the device's drift apart far
//! enough that a frame's last tick would land in the past, or more than
//! twice the latency ahead, it is placed afresh.

use crate::decode::{Clip, DecodeError, allowance, decode_within};
use crate::song::{BankSong, bake_song};
use crate::synth::bake;
use backstage_core::{
    AssetFiles, AssetId, AssetKind, Bus, ClockId, FLICKS_PER_SECOND, MusicId, Project, SoundId, SoundSource,
    Time,
};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The mixer's rate, frames per second (Opus decodes at it too).
pub const RATE: u32 = 48_000;
/// Voices that can sound at once. Past it, a new one-shot replaces the
/// oldest one-shot.
pub const VOICES: usize = 64;
/// Events waiting for their time. Past it, new events are dropped.
pub const PENDING: usize = 1024;
/// Songs that can play at once. Past it, a new one doesn't start.
pub const SONGS: usize = 8;
/// A sound on a clock slower than this fades in proportion, down to
/// silence when the clock stops.
const STOPPING: f32 = 0.1;

/// A project's sounds, decoded and ready to play.
#[derive(Debug, Clone, Default)]
pub struct Bank {
    sounds: BTreeMap<SoundId, BankSound>,
    clocks: Vec<ClockId>,
}

/// A sound as the mixer plays it: its decoded sources and its settings.
#[derive(Debug, Clone)]
pub struct BankSound {
    /// Those that decoded; a sound with none is silent (unless it's a song).
    pub clips: Vec<Clip>,
    /// A song plays notes by beat instead of a clip.
    pub song: Option<Arc<BankSong>>,
    pub volume: f32,
    pub pitch_variation: f32,
    pub volume_variation: f32,
    pub bus: Bus,
    pub clock: Option<ClockId>,
    pub looping: bool,
}

impl BankSound {
    /// The seconds until it has rung out, played once at its lowest pitch, on
    /// a clock at `speed` (over 0). A song's notes start by its clock, and
    /// ring in real time.
    pub fn seconds(&self, speed: f64) -> f64 {
        let clip = |c: &Clip| c.frames() as f64 / c.rate.max(1) as f64;
        let slowest = 2f64.powf(self.pitch_variation as f64 / 12.0);
        let clips = self.clips.iter().map(|c| clip(c) * slowest / speed);
        let song = self.song.as_ref().map(|song| {
            let secs = |beats: f64| beats / song.beats_per_frame / RATE as f64 / speed;
            let ends = song.onsets.iter().map(|o| secs(o.beat) + clip(&song.clips[o.clip]));
            ends.fold(secs(song.length), f64::max)
        });
        clips.chain(song).fold(0.0, f64::max)
    }
}

/// A source that didn't load: it plays nothing.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum LoadProblem {
    #[error("asset {asset} ({path}): {error}")]
    File { asset: AssetId, path: String, error: DecodeError },
    /// Only in a project that wasn't validated.
    #[error("sound {sound}'s synth: {problem}")]
    Synth { sound: SoundId, problem: &'static str },
    /// Only in a project that wasn't validated.
    #[error("sound {sound}'s song: {problem}")]
    Song { sound: SoundId, problem: &'static str },
}

impl Bank {
    /// Decodes every file the project's sounds play (each once) and bakes
    /// their synths. Sources that fail are reported, and play nothing. The
    /// files share one [`allowance`], so many small ones can't fill the memory
    /// either.
    pub fn load(project: &Project, files: &AssetFiles) -> (Bank, Vec<LoadProblem>) {
        let mut decoded: BTreeMap<AssetId, Option<Clip>> = BTreeMap::new();
        let audio = project.assets.iter().filter(|(_, a)| a.kind == AssetKind::Audio);
        let mut left = allowance(audio.filter_map(|(&id, _)| files.get(id)).map(<[u8]>::len).sum());
        let mut problems = Vec::new();
        let mut sounds = BTreeMap::new();
        for (&id, sound) in &project.sounds {
            let mut clips = Vec::new();
            let mut song = None;
            for source in &sound.sources {
                let asset = match source {
                    SoundSource::File(asset) => *asset,
                    SoundSource::Synth(synth) => {
                        match synth.problem() {
                            None => clips.push(bake(synth)),
                            Some(problem) => problems.push(LoadProblem::Synth { sound: id, problem }),
                        }
                        continue;
                    }
                    SoundSource::Song(s) => {
                        match s.problem() {
                            None => song = Some(Arc::new(bake_song(s))),
                            Some(problem) => problems.push(LoadProblem::Song { sound: id, problem }),
                        }
                        continue;
                    }
                };
                let clip = decoded.entry(asset).or_insert_with(|| {
                    let path =
                        project.assets.get(&asset).map(|a| a.path.display().to_string()).unwrap_or_default();
                    let result = match (files.get(asset), project.assets.get(&asset)) {
                        (Some(bytes), Some(a)) if a.kind == AssetKind::Audio => decode_within(bytes, left),
                        (Some(_), _) => Err(DecodeError::UnknownFormat),
                        (None, _) => Err(DecodeError::Missing),
                    };
                    if let Ok(clip) = &result {
                        left -= size_of_val(&*clip.samples);
                    }
                    result.map_err(|error| problems.push(LoadProblem::File { asset, path, error })).ok()
                });
                clips.extend(clip.clone());
            }
            let entry = BankSound {
                clips,
                song,
                volume: sound.volume,
                pitch_variation: sound.pitch_variation,
                volume_variation: sound.volume_variation,
                bus: sound.bus,
                clock: sound.clock,
                looping: sound.looping,
            };
            sounds.insert(id, entry);
        }
        (Bank { sounds, clocks: project.clocks.keys().copied().collect() }, problems)
    }

    pub fn sound(&self, id: SoundId) -> Option<&BankSound> {
        self.sounds.get(&id)
    }
}

/// What the player tells the mixer. Plain values, so they cross to the
/// audio thread without allocating.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Message {
    /// A frame ran ticks up to this one: places them in time. Sent before
    /// the frame's other messages.
    Frame(u64),
    /// How fast a clock ran during a tick (its advance over the tick's real
    /// time): sounds on it play this much faster, reached gradually over
    /// the tick.
    Rate {
        tick: u64,
        clock: ClockId,
        rate: f32,
    },
    /// A one-shot.
    Play {
        tick: u64,
        sound: SoundId,
    },
    StartMusic {
        tick: u64,
        id: MusicId,
        sound: SoundId,
    },
    /// Fades music out over real time.
    StopMusic {
        tick: u64,
        id: MusicId,
        fade: Time,
    },
    /// Silence, holding every voice where it is (the player paused).
    Pause,
    Resume,
    BusVolume(Bus, f32),
}

#[derive(Debug, Clone, Copy)]
enum Event {
    Rate(ClockId, f32),
    Play(SoundId),
    StartMusic(MusicId, SoundId),
    StopMusic(MusicId, u64),
}

#[derive(Debug, Clone)]
struct Voice {
    clip: Clip,
    /// In the clip's frames.
    pos: f64,
    /// Clip frames per output frame at speed 1: the clip's rate and the
    /// play's pitch.
    step: f64,
    gain: f32,
    bus: usize,
    /// An index into `Mixer::clocks`.
    clock: Option<usize>,
    looping: bool,
    music: Option<MusicId>,
    /// The fade-out's current level and how much it drops each frame.
    fade: Option<(f32, f32)>,
    /// When it started, for stealing the oldest.
    order: u64,
}

/// A song playing: where it is, in beats, and its next onset.
#[derive(Debug, Clone)]
struct Sequencer {
    song: Arc<BankSong>,
    beat: f64,
    next: usize,
    gain: f32,
    bus: usize,
    /// An index into `Mixer::clocks`: its speed scales the tempo.
    clock: Option<usize>,
    looping: bool,
    music: Option<MusicId>,
}

/// A clock's playback speed, eased towards each tick's rate.
#[derive(Debug, Clone, Copy)]
struct Speed {
    clock: ClockId,
    now: f32,
    target: f32,
    per_frame: f32,
}

pub struct Mixer {
    bank: Arc<Bank>,
    frames_per_tick: f64,
    latency: u64,
    /// Frames rendered (not counting paused ones).
    now: u64,
    /// A tick and the frame it starts on.
    anchor: Option<(u64, u64)>,
    pending: Vec<(u64, Event)>,
    voices: Vec<Option<Voice>>,
    songs: Vec<Option<Sequencer>>,
    clocks: Vec<Speed>,
    buses: [f32; 2],
    paused: bool,
    rng: u64,
    started: u64,
}

impl Mixer {
    /// A mixer for `bank`'s sounds, for a project whose ticks are `tick`
    /// long, placing ticks `latency` frames ahead.
    pub fn new(bank: Arc<Bank>, tick: Time, latency: u32) -> Self {
        let clocks =
            bank.clocks.iter().map(|&clock| Speed { clock, now: 1.0, target: 1.0, per_frame: 0.0 }).collect();
        Mixer {
            frames_per_tick: tick.flicks() as f64 * RATE as f64 / FLICKS_PER_SECOND as f64,
            latency: latency as u64,
            now: 0,
            anchor: None,
            pending: Vec::with_capacity(PENDING),
            voices: vec![None; VOICES],
            songs: vec![None; SONGS],
            clocks,
            buses: [1.0, 1.0],
            paused: false,
            rng: 0x9e37_79b9_7f4a_7c15,
            started: 0,
            bank,
        }
    }

    /// Seeds the random choices (sources, pitch, volume), for tests that
    /// compare renders.
    pub fn seed(&mut self, seed: u64) {
        self.rng = seed | 1;
    }

    /// Frames rendered so far.
    pub fn now(&self) -> u64 {
        self.now
    }

    /// Voices sounding now.
    pub fn voices(&self) -> usize {
        self.voices.iter().filter(|v| v.is_some()).count()
    }

    /// Songs playing now (their notes may ring on after).
    pub fn songs(&self) -> usize {
        self.songs.iter().filter(|s| s.is_some()).count()
    }

    /// The frame `tick` starts on, once a tick has been placed.
    /// (Before the mixer's start counts as its start.)
    pub fn tick_start(&self, tick: u64) -> Option<u64> {
        let (t0, f0) = self.anchor?;
        let ticks = tick as f64 - t0 as f64;
        Some((f0 as f64 + ticks * self.frames_per_tick).round().max(0.0) as u64)
    }

    pub fn send(&mut self, message: Message) {
        let (tick, event) = match message {
            Message::Frame(tick) => {
                let late_or_far = |at: u64| at < self.now || at > self.now + 2 * self.latency;
                if self.tick_start(tick).is_none_or(late_or_far) {
                    self.anchor = Some((tick, self.now + self.latency));
                }
                return;
            }
            Message::Pause => return self.paused = true,
            Message::Resume => return self.paused = false,
            Message::BusVolume(bus, volume) => return self.buses[bus as usize] = volume.max(0.0),
            Message::Rate { tick, clock, rate } => (tick, Event::Rate(clock, rate.max(0.0))),
            Message::Play { tick, sound } => (tick, Event::Play(sound)),
            Message::StartMusic { tick, id, sound } => (tick, Event::StartMusic(id, sound)),
            Message::StopMusic { tick, id, fade } => {
                let frames = (fade.flicks().max(0) as i128 * RATE as i128 / FLICKS_PER_SECOND as i128) as u64;
                (tick, Event::StopMusic(id, frames))
            }
        };
        if self.anchor.is_none() {
            self.anchor = Some((tick, self.now + self.latency));
        }
        let at = self.tick_start(tick).unwrap_or(self.now).max(self.now);
        if self.pending.len() < PENDING {
            self.pending.push((at, event));
        }
    }

    /// Mixes the next `out.len() / 2` stereo frames into `out`
    /// (interleaved, left first), replacing what was there.
    pub fn render(&mut self, out: &mut [f32]) {
        out.fill(0.0);
        if self.paused {
            return;
        }
        let frames = out.len() / 2;
        let mut done = 0;
        while done < frames {
            self.apply_due();
            let next = self.pending.iter().map(|&(at, _)| at).min().unwrap_or(u64::MAX);
            let n = (frames - done).min((next - self.now) as usize);
            self.mix(&mut out[2 * done..2 * (done + n)]);
            done += n;
            self.now += n as u64;
        }
    }

    fn apply_due(&mut self) {
        let now = self.now;
        for i in 0..self.pending.len() {
            let (at, event) = self.pending[i];
            if at <= now {
                self.apply(event);
            }
        }
        self.pending.retain(|&(at, _)| at > now);
    }

    fn apply(&mut self, event: Event) {
        match event {
            Event::Rate(clock, rate) => {
                let ease = self.frames_per_tick.max(1.0) as f32;
                if let Some(speed) = self.clocks.iter_mut().find(|s| s.clock == clock) {
                    speed.target = rate;
                    speed.per_frame = (rate - speed.now) / ease;
                }
            }
            Event::Play(sound) => self.start(sound, None),
            Event::StartMusic(id, sound) => self.start(sound, Some(id)),
            Event::StopMusic(id, frames) => {
                for song in self.songs.iter_mut() {
                    if song.as_ref().is_some_and(|s| s.music == Some(id)) {
                        *song = None;
                    }
                }
                for voice in self.voices.iter_mut() {
                    if let Some(v) = voice
                        && v.music == Some(id)
                    {
                        match frames {
                            0 => *voice = None,
                            n => v.fade = Some((v.fade.map_or(1.0, |f| f.0), 1.0 / n as f32)),
                        }
                    }
                }
            }
        }
    }

    fn start(&mut self, sound: SoundId, music: Option<MusicId>) {
        let bank = Arc::clone(&self.bank);
        let Some(sound) = bank.sound(sound) else { return };
        let clock = sound.clock.and_then(|c| self.clocks.iter().position(|s| s.clock == c));
        if let Some(song) = &sound.song {
            if let Some(free) = self.songs.iter_mut().find(|s| s.is_none()) {
                *free = Some(Sequencer {
                    song: Arc::clone(song),
                    beat: 0.0,
                    next: 0,
                    gain: sound.volume,
                    bus: sound.bus as usize,
                    clock,
                    looping: music.is_some() && sound.looping,
                    music,
                });
            }
            return;
        }
        if sound.clips.is_empty() {
            return;
        }
        let clip = &sound.clips[(self.random() * sound.clips.len() as f32) as usize % sound.clips.len()];
        let semitones = (self.random() * 2.0 - 1.0) * sound.pitch_variation;
        let gain = sound.volume * (1.0 + (self.random() * 2.0 - 1.0) * sound.volume_variation);
        let voice = Voice {
            clip: clip.clone(),
            pos: 0.0,
            step: clip.rate as f64 / RATE as f64 * 2f64.powf(semitones as f64 / 12.0),
            gain,
            bus: sound.bus as usize,
            clock,
            looping: music.is_some() && sound.looping,
            music,
            fade: None,
            order: self.started,
        };
        self.started += 1;
        place(&mut self.voices, voice);
    }

    /// Starts the notes each song has reached, then moves it on a frame.
    fn sequence(&mut self) {
        for slot in self.songs.iter_mut() {
            let Some(seq) = slot.as_mut() else { continue };
            let song = &seq.song;
            while let Some(onset) = song.onsets.get(seq.next).filter(|o| o.beat <= seq.beat) {
                let clip = &song.clips[onset.clip];
                let voice = Voice {
                    clip: clip.clone(),
                    pos: 0.0,
                    step: clip.rate as f64 / RATE as f64,
                    gain: seq.gain * onset.gain,
                    bus: seq.bus,
                    // Notes play in real time: a slower clock slows the
                    // tempo, never the pitch.
                    clock: None,
                    looping: false,
                    music: seq.music,
                    fade: None,
                    order: self.started,
                };
                self.started += 1;
                place(&mut self.voices, voice);
                seq.next += 1;
            }
            let speed = seq.clock.map_or(1.0, |c| self.clocks[c].now) as f64;
            seq.beat += song.beats_per_frame * speed;
            if seq.beat >= song.length {
                if seq.looping {
                    seq.beat -= song.length;
                    seq.next = 0;
                } else {
                    *slot = None;
                }
            }
        }
    }

    /// A uniform number in [0, 1) from a xorshift generator. Heard, never
    /// replayed, so it lives here rather than in the world.
    fn random(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 40) as f32 / (1u64 << 24) as f32
    }

    fn mix(&mut self, out: &mut [f32]) {
        for frame in out.as_chunks_mut::<2>().0 {
            for speed in &mut self.clocks {
                if speed.now != speed.target {
                    speed.now += speed.per_frame;
                    let passed = (speed.per_frame > 0.0) == (speed.now > speed.target);
                    if passed || speed.per_frame == 0.0 {
                        speed.now = speed.target;
                    }
                }
            }
            self.sequence();
            let (mut left, mut right) = (0.0, 0.0);
            for slot in self.voices.iter_mut() {
                let Some(v) = slot.as_mut() else { continue };
                let (l, r) = sample(&v.clip, v.pos, v.looping);
                let speed = v.clock.map_or(1.0, |c| self.clocks[c].now);
                // Below a tenth of its speed a sound fades away, so a
                // stopped clock is silent rather than a held level.
                let mut gain = v.gain * self.buses[v.bus] * (speed / STOPPING).min(1.0);
                let mut over = false;
                if let Some((level, drop)) = v.fade.as_mut() {
                    gain *= *level;
                    *level -= *drop;
                    over = *level <= 0.0;
                }
                left += l * gain;
                right += r * gain;
                v.pos += v.step * speed as f64;
                let len = v.clip.frames() as f64;
                if v.pos >= len {
                    if v.looping {
                        v.pos %= len;
                    } else {
                        over = true;
                    }
                }
                if over {
                    *slot = None;
                }
            }
            frame[0] = left.clamp(-1.0, 1.0);
            frame[1] = right.clamp(-1.0, 1.0);
        }
    }
}

/// Puts `voice` in a free slot. With none free, a one-shot replaces the
/// oldest one-shot, and a piece of music's note its own oldest note; other
/// music is never cut.
fn place(voices: &mut [Option<Voice>], voice: Voice) {
    let slot = match voices.iter().position(Option::is_none) {
        Some(free) => free,
        None => {
            let oldest = voices.iter().enumerate().filter_map(|(i, v)| {
                let v = v.as_ref()?;
                (v.music == voice.music).then_some((v.order, i))
            });
            match oldest.min() {
                Some((_, i)) => i,
                None => return,
            }
        }
    };
    voices[slot] = Some(voice);
}

/// The clip at a fractional frame, by cubic (Catmull-Rom) interpolation.
/// A looping clip wraps around its end; another is silent past it.
fn sample(clip: &Clip, pos: f64, looping: bool) -> (f32, f32) {
    let i = pos.floor() as isize;
    let t = (pos - i as f64) as f32;
    let len = clip.frames() as isize;
    let at = |k: isize| clip.frame(if looping { (i + k).rem_euclid(len) } else { i + k });
    if t == 0.0 {
        return at(0);
    }
    let (p0, p1, p2, p3) = (at(-1), at(0), at(1), at(2));
    let cubic = |a: f32, b: f32, c: f32, d: f32| {
        b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * (3.0 * (b - c) + d - a)))
    };
    (cubic(p0.0, p1.0, p2.0, p3.0), cubic(p0.1, p1.1, p2.1, p3.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::{Asset, Sound};

    /// Any one of these fits; together they don't.
    #[test]
    fn a_projects_files_share_one_allowance() {
        let mut project = backstage_core::sample::bounce();
        let mut files = AssetFiles::new();
        let sounds = [
            crate::ogg_files::opus_bomb(3_500),
            crate::ogg_files::opus_bomb(3_500),
            crate::tests::TONE_OPUS.to_vec(),
        ];
        for (i, bytes) in (1..).zip(sounds) {
            let (asset, name) = (AssetId::from_raw(i), format!("{i}.opus"));
            let path = format!("assets/{name}").into();
            assert!(decode_within(&bytes, allowance(0)).is_ok());
            project.assets.insert(asset, Asset { name: name.clone(), path, kind: AssetKind::Audio });
            project.sounds.insert(SoundId::from_raw(i), Sound::file(&name, asset));
            files.insert(asset, bytes);
        }
        let (bank, problems) = Bank::load(&project, &files);
        let refused = LoadProblem::File {
            asset: AssetId::from_raw(2),
            path: "assets/2.opus".into(),
            error: DecodeError::TooLong,
        };
        assert_eq!(problems, [refused]);
        let clips = |i| bank.sound(SoundId::from_raw(i)).unwrap().clips.len();
        assert_eq!([clips(1), clips(2), clips(3)], [1, 0, 1], "the rest still play");
    }
}
