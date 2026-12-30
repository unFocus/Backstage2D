//! Plays a sound of the project once, for the editor's Listen button, as game
//! code's `play_sound` would. Decoding, the device, and waiting for the sound
//! to end happen on a thread of their own: a device can take a while to open.
//! It's closed again once the sound has rung out.

use backstage_audio::{Bank, Message, Output};
use backstage_core::{AssetFiles, Project, SoundId};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

/// How long the device stays open after the sound, for what it holds back.
const TAIL: Duration = Duration::from_millis(500);

/// What's playing, if anything, and what went wrong.
pub struct Listen {
    /// The sound, and what stops it when it's dropped.
    playing: Option<(SoundId, mpsc::Sender<()>)>,
    /// The last sound's thread, which may still have the device open.
    last: Option<JoinHandle<()>>,
    say: mpsc::Sender<String>,
    said: mpsc::Receiver<String>,
}

impl Default for Listen {
    fn default() -> Self {
        let (say, said) = mpsc::channel();
        Self { playing: None, last: None, say, said }
    }
}

impl Listen {
    /// Plays `sound` in place of what's playing, or only stops that.
    pub fn play(&mut self, project: &Project, files: &AssetFiles, sound: Option<SoundId>) {
        self.playing = None;
        let Some(sound) = sound.filter(|id| project.sounds.contains_key(id)) else { return };
        let project = only(project, sound);
        let (files, say) = (files.clone(), self.say.clone());
        let (playing, stopped) = mpsc::channel();
        self.playing = Some((sound, playing));
        let last = self.last.take();
        self.last = Some(std::thread::spawn(move || {
            // Some devices can be opened only once.
            if let Some(last) = last {
                let _ = last.join();
            }
            if let Err(why) = play(&project, &files, sound, &stopped) {
                let _ = say.send(format!("Can't play it: {why}"));
            }
        }));
    }

    pub fn stop(&mut self) {
        self.playing = None;
    }

    /// Stops a sound that `project` no longer has.
    pub fn keep_to(&mut self, project: &Project) {
        self.playing.take_if(|(sound, _)| !project.sounds.contains_key(sound));
    }

    /// Why a sound couldn't be played, once.
    pub fn problem(&self) -> Option<String> {
        self.said.try_iter().last()
    }
}

/// `project` with no sound but this one, and nothing to draw.
fn only(project: &Project, sound: SoundId) -> Project {
    let sounds = project.sounds.iter().filter(|(id, _)| **id == sound);
    Project {
        sounds: sounds.map(|(&id, s)| (id, s.clone())).collect(),
        compositions: Default::default(),
        ..project.clone()
    }
}

/// Plays `sound` to its end, or until `stopped` hangs up.
fn play(
    project: &Project,
    files: &AssetFiles,
    sound: SoundId,
    stopped: &mpsc::Receiver<()>,
) -> Result<(), String> {
    let (bank, problems) = Bank::load(project, files);
    let seconds = |speed| bank.sound(sound).map_or(0.0, |s| s.seconds(speed));
    let clock = project.sounds.get(&sound).and_then(|s| s.clock);
    let speed = project.clock_speed(clock);
    if let Some(problem) = problems.first().filter(|_| seconds(1.0) == 0.0) {
        return Err(problem.to_string());
    }
    if speed == 0.0 {
        return Err("its clock is stopped".into());
    }
    if stopped.try_recv() == Err(mpsc::TryRecvError::Disconnected) {
        return Ok(());
    }
    let rings = Duration::try_from_secs_f64(seconds(speed)).unwrap_or(Duration::MAX);
    let mut output = Output::open(Arc::new(bank), project.tick()).map_err(|e| e.to_string())?;
    output.send(Message::Frame(0));
    if let Some(clock) = clock {
        output.send(Message::Rate { tick: 0, clock, rate: speed as f32 });
    }
    output.send(Message::Play { tick: 0, sound });
    let _ = stopped.recv_timeout(rings.saturating_add(TAIL));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::{
        ClockDef, ClockId, Envelope, Note, Pitch, Rate, Sound, Synth, Time, Voice, Wave, sample,
    };

    const HIT: SoundId = SoundId::from_raw(1);

    fn with_sound() -> Project {
        let envelope = Envelope { decay: Time::from_ratio(1, 10), ..Envelope::default() };
        let synth = Synth::voice(Voice::new(Wave::Sine, Pitch::Note(Note(60)), envelope));
        let mut project = sample::bounce();
        project.sounds.insert(HIT, Sound::synth("hit", synth));
        project
    }

    #[test]
    fn a_sound_stops_once_its_gone_from_the_project() {
        let mut project = with_sound();
        let (playing, stopped) = mpsc::channel();
        let mut listen = Listen { playing: Some((HIT, playing)), ..Listen::default() };
        listen.keep_to(&project);
        assert_eq!(stopped.try_recv(), Err(mpsc::TryRecvError::Empty));
        project.sounds.clear();
        listen.keep_to(&project);
        assert_eq!(stopped.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[test]
    fn a_sound_on_a_stopped_clock_says_so() {
        let mut project = with_sound();
        let clock = ClockId::from_raw(1);
        project.clocks.insert(clock, ClockDef::new("frozen").with_rate(Rate::ZERO));
        project.sounds.get_mut(&HIT).unwrap().clock = Some(clock);
        let (_playing, stopped) = mpsc::channel();
        let why = play(&project, &AssetFiles::default(), HIT, &stopped);
        assert_eq!(why, Err("its clock is stopped".into()));
    }
}
