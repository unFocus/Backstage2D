//! Plays a sound of the project once, for the editor's Listen button, as game
//! code's `play_sound` would, or one note of a song's instrument. Decoding,
//! the device, and waiting for the sound to end happen on a thread of their
//! own: a device can take a while to open. It's closed again once the sound
//! has rung out.

use backstage_audio::{Bank, Message, Output};
use backstage_core::{
    AssetFiles, Beats, Part, Pattern, Project, Song, SongNote, Sound, SoundId, SoundSource,
};
use backstage_protocol::{Heard, ToTools};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::Duration;

/// How long the device stays open after the sound, for what it holds back.
const TAIL: Duration = Duration::from_millis(500);

/// What a playing thread says.
enum Said {
    Started,
    /// The sound has rung out, or why it couldn't be heard.
    Over(Option<String>),
}

/// What's playing, if anything.
#[derive(Default)]
pub struct Listen {
    playing: Option<Playing>,
    /// The last sound's thread, which may still have the device open.
    last: Option<JoinHandle<()>>,
}

struct Playing {
    /// The sound, or the song that a note is of.
    id: SoundId,
    /// The editor follows it: not a note.
    followed: bool,
    /// The editor was told that it plays.
    told: bool,
    said: mpsc::Receiver<Said>,
    /// Dropped, it stops the sound.
    _stop: mpsc::Sender<()>,
}

impl Listen {
    /// Plays `what` in place of what's playing, or only stops that. What the
    /// editor hears of it, if that was a sound it follows.
    pub fn play(&mut self, project: &Project, files: &AssetFiles, what: Option<Heard>) -> Option<ToTools> {
        let over = self.stop();
        let Some((id, sound)) = what.and_then(|what| heard(project, what)) else { return over };
        let project = Project {
            sounds: [(id, sound)].into_iter().collect(),
            compositions: Default::default(),
            ..project.clone()
        };
        let files = files.clone();
        let (say, said) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let followed = matches!(what, Some(Heard::Sound(_)));
        self.playing = Some(Playing { id, followed, told: false, said, _stop: stop });
        let last = self.last.take();
        self.last = Some(std::thread::spawn(move || {
            // Some devices can be opened only once.
            if let Some(last) = last {
                let _ = last.join();
            }
            let started = || drop(say.send(Said::Started));
            let why = play(&project, &files, id, started, &stopped).err();
            let _ = say.send(Said::Over(why));
        }));
        over
    }

    /// Stops what's playing. What the editor hears of that, if it followed it.
    pub fn stop(&mut self) -> Option<ToTools> {
        self.playing.take().filter(|was| was.told).map(|_| ToTools::Listening(None))
    }

    /// Stops a sound that `project` no longer has.
    pub fn keep_to(&mut self, project: &Project) -> Option<ToTools> {
        let gone = self.playing.as_ref().is_some_and(|p| !project.sounds.contains_key(&p.id));
        if gone { self.stop() } else { None }
    }

    /// Whether there's still something to hear of.
    pub fn is_busy(&self) -> bool {
        self.playing.is_some()
    }

    /// What there is to tell the editor since the last time.
    pub fn news(&mut self) -> Vec<ToTools> {
        let mut news = Vec::new();
        while let Some(playing) = &mut self.playing {
            match playing.said.try_recv() {
                Ok(Said::Started) => {
                    playing.told = playing.followed;
                    news.extend(playing.told.then_some(ToTools::Listening(Some(playing.id))));
                }
                Ok(Said::Over(why)) => {
                    news.extend(playing.told.then_some(ToTools::Listening(None)));
                    news.extend(why.map(|why| ToTools::Notice(format!("Can't play it: {why}"))));
                    self.playing = None;
                }
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    news.extend(playing.told.then_some(ToTools::Listening(None)));
                    self.playing = None;
                }
            }
        }
        news
    }
}

/// The sound to play for `what`, if the project has it: a note is a song of
/// its own.
fn heard(project: &Project, what: Heard) -> Option<(SoundId, Sound)> {
    match what {
        Heard::Sound(id) => Some((id, project.sounds.get(&id)?.clone())),
        Heard::Note { song: id, instrument, note } => {
            let sound = project.sounds.get(&id)?;
            let [SoundSource::Song(song)] = &sound.sources[..] else { return None };
            let instrument = song.instruments.get(instrument as usize)?.clone();
            let volume =
                song.parts.iter().find(|p| p.instrument == instrument.name).map_or(1.0, |p| p.volume);
            let (name, beat) = (instrument.name.clone(), Beats::whole(1));
            let notes = vec![SongNote { at: Beats::ZERO, length: beat, note, velocity: 1.0 }];
            let song = Song {
                tempo: song.tempo,
                parts: vec![Part { instrument: name.clone(), volume, patterns: vec![name.clone()] }],
                patterns: vec![Pattern { name, length: beat, notes }],
                instruments: vec![instrument],
            };
            Some((id, Sound { sources: vec![SoundSource::Song(Box::new(song))], ..sound.clone() }))
        }
    }
}

/// Plays `sound` to its end, or until `stopped` hangs up.
fn play(
    project: &Project,
    files: &AssetFiles,
    sound: SoundId,
    started: impl Fn(),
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
    started();
    let _ = stopped.recv_timeout(rings.saturating_add(TAIL));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::{
        ClockDef, ClockId, Envelope, Instrument, Note, Pitch, Rate, Synth, Time, Voice, Wave, sample,
    };

    const SONG: SoundId = SoundId::from_raw(1);

    fn with_song() -> Project {
        let envelope = Envelope { decay: Time::from_ratio(1, 10), ..Envelope::default() };
        let synth = Synth::voice(Voice::new(Wave::Sine, Pitch::Note(Note(60)), envelope));
        let instrument = |name: &str| Instrument {
            name: name.into(),
            synth: synth.clone(),
            root: Note(60),
            percussive: false,
        };
        let song = Song {
            tempo: 90.0,
            instruments: vec![instrument("bass"), instrument("lead")],
            patterns: vec![Pattern { name: "a".into(), length: Beats::whole(4), notes: vec![] }],
            parts: vec![Part { instrument: "lead".into(), volume: 0.25, patterns: vec!["a".into()] }],
        };
        let mut project = sample::bounce();
        project.sounds.insert(SONG, Sound::song("theme", song));
        project
    }

    #[test]
    fn a_note_is_a_beat_of_its_instrument_as_loud_as_its_part() {
        let project = with_song();
        let note = |instrument| Heard::Note { song: SONG, instrument, note: Note(64) };
        let (_, sound) = heard(&project, note(1)).unwrap();
        let [SoundSource::Song(song)] = &sound.sources[..] else { panic!("{sound:?}") };
        assert_eq!((song.problem(), song.length(), song.tempo), (None, 1.0, 90.0));
        let notes = song.notes();
        assert_eq!((notes.len(), notes[0].note, notes[0].gain), (1, Note(64), 0.25));
        assert_eq!(song.instruments[0].name, "lead");
        assert!(heard(&project, note(0)).is_some(), "one that plays nothing yet can be heard");
        assert_eq!(heard(&project, note(2)), None);
        assert_eq!(heard(&project, Heard::Sound(SoundId::from_raw(9))), None);
    }

    /// The editor follows a sound from when it starts to when it's over,
    /// whatever ends it, and no more.
    #[test]
    fn the_editor_hears_when_a_sound_starts_and_ends() {
        let playing = |followed| {
            let ((say, said), (stop, _)) = (mpsc::channel(), mpsc::channel());
            let playing = Playing { id: SONG, followed, told: false, said, _stop: stop };
            (say, Listen { playing: Some(playing), last: None })
        };
        let (project, files) = (sample::bounce(), AssetFiles::default());
        let (on, off) = (ToTools::Listening(Some(SONG)), ToTools::Listening(None));

        let (say, mut listen) = playing(true);
        assert_eq!(listen.news(), []);
        say.send(Said::Started).unwrap();
        assert_eq!(listen.news(), [on]);
        say.send(Said::Over(None)).unwrap();
        assert_eq!((listen.news(), listen.is_busy()), (vec![off.clone()], false));

        // Stopped while it plays, and before it does.
        let (say, mut listen) = playing(true);
        assert_eq!(listen.play(&project, &files, None), None);
        assert!(say.send(Said::Started).is_err());
        let (say, mut listen) = playing(true);
        say.send(Said::Started).unwrap();
        listen.news();
        assert_eq!(listen.play(&project, &files, None), Some(off.clone()));

        // Its sound is removed.
        let (say, mut listen) = playing(true);
        say.send(Said::Started).unwrap();
        listen.news();
        assert_eq!(listen.keep_to(&with_song()), None);
        assert_eq!((listen.keep_to(&project), listen.is_busy()), (Some(off), false));

        // A note, and what can't be heard.
        let (say, mut listen) = playing(false);
        say.send(Said::Started).unwrap();
        say.send(Said::Over(None)).unwrap();
        assert_eq!(listen.news(), []);
        let (say, mut listen) = playing(true);
        say.send(Said::Over(Some("no device".into()))).unwrap();
        assert_eq!(listen.news(), [ToTools::Notice("Can't play it: no device".into())]);
    }

    #[test]
    fn a_sound_on_a_stopped_clock_says_so() {
        let mut project = with_song();
        let clock = ClockId::from_raw(1);
        project.clocks.insert(clock, ClockDef::new("frozen").with_rate(Rate::ZERO));
        project.sounds.get_mut(&SONG).unwrap().clock = Some(clock);
        let (_playing, stopped) = mpsc::channel();
        let why = play(&project, &AssetFiles::default(), SONG, || (), &stopped);
        assert_eq!(why, Err("its clock is stopped".into()));
    }
}
