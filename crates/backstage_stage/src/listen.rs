//! Plays a sound of the project once, for the editor's Listen button, as game
//! code's `play_sound` would. Decoding, the device, and waiting for the sound
//! to end happen on a thread of their own: a device can take a while to open.
//! It's closed again once the sound has rung out.

use backstage_audio::{Bank, Message, Output};
use backstage_core::{AssetFiles, Project, SoundId};
use std::sync::{Arc, mpsc};
use std::time::Duration;

/// How long the device stays open after the sound, for what it holds back.
const TAIL: Duration = Duration::from_millis(500);

/// What's playing, if anything, and what went wrong.
pub struct Listen {
    /// Dropped, it stops the sound.
    playing: Option<mpsc::Sender<()>>,
    say: mpsc::Sender<String>,
    said: mpsc::Receiver<String>,
}

impl Default for Listen {
    fn default() -> Self {
        let (say, said) = mpsc::channel();
        Self { playing: None, say, said }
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
        self.playing = Some(playing);
        std::thread::spawn(move || {
            if let Err(why) = play(&project, &files, sound, &stopped) {
                let _ = say.send(format!("Can't play it: {why}"));
            }
        });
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
    let seconds = bank.sound(sound).map_or(0.0, |s| s.seconds());
    if let Some(problem) = problems.first().filter(|_| seconds == 0.0) {
        return Err(problem.to_string());
    }
    let mut output = Output::open(Arc::new(bank), project.tick()).map_err(|e| e.to_string())?;
    output.send(Message::Frame(0));
    output.send(Message::Play { tick: 0, sound });
    let _ = stopped.recv_timeout(Duration::from_secs_f64(seconds) + TAIL);
    Ok(())
}
