//! Sounds in the Library and Properties: a name, how loud and how varied each
//! play is, the bus and clock it's on, and the synth that makes it. The stage
//! plays it (`ToStage::Listen`): this process never links audio.

use crate::clocks;
use crate::properties::{
    ShownEntry, commit_on_leave, key_label, moved, show_choices, show_number, spare_name, spin,
};
use crate::synths::{self, SynthEdit, SynthFields};
use backstage_core::{Bus, ClockId, Project, Sound, SoundId, SoundSource, Synth};
use backstage_edit::{Command, Entry};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Decimals the levels show.
const LEVEL_DIGITS: u32 = 2;

/// What Properties shows of a sound.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundView {
    pub id: SoundId,
    pub sound: Sound,
    /// The project's clocks, by name.
    pub clocks: Vec<(ClockId, String)>,
    /// What it's made of, as the Library says it.
    pub made_of: String,
}

impl SoundView {
    pub fn build(project: &Project, id: SoundId) -> Option<Self> {
        let sound = project.sounds.get(&id)?.clone();
        let made_of = crate::library::sound_detail(project, &sound.sources);
        Some(Self { id, sound, clocks: clocks::by_name(project), made_of })
    }

    /// The synth the fields edit: the first there is.
    fn synth(&self) -> Option<&Synth> {
        self.sound.sources.iter().find_map(|s| match s {
            SoundSource::Synth(synth) => Some(&**synth),
            _ => None,
        })
    }

    pub(crate) fn is_song(&self) -> bool {
        matches!(self.sound.sources[..], [SoundSource::Song(_)])
    }

    /// What the fields leave out, and how code plays it.
    pub fn note(&self) -> String {
        let call = if self.is_song() { "play_music" } else { "play_sound" };
        let code = format!("Game code plays it with cx.{call}({:?}).", self.sound.name);
        match (self.sound.sources.len(), self.synth()) {
            (1, Some(_)) => code,
            (1, None) if self.is_song() => code,
            (1, None) => format!("Plays {}. {code}", self.made_of.trim_start_matches("from ")),
            (n, Some(_)) => format!("One of {n} is picked each time; this is the first synth. {code}"),
            (n, None) => format!("One of {n} is picked each time. {code}"),
        }
    }

    fn clock_choices(&self) -> Vec<String> {
        let clocks = self.clocks.iter().map(|(_, name)| name.clone());
        std::iter::once("Real time".to_owned()).chain(clocks).collect()
    }

    fn clock_choice(&self) -> u32 {
        let at = self.sound.clock.and_then(|id| self.clocks.iter().position(|(clock, _)| *clock == id));
        at.map_or(0, |i| i as u32 + 1)
    }
}

/// One of a sound's fields, as its widget shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum SoundField {
    Name(String),
    Volume(f64),
    PitchVariation(f64),
    VolumeVariation(f64),
    Bus(Bus),
    Clock(Option<ClockId>),
    Loops(bool),
    Synth(SynthEdit),
}

/// Adds a sound with ID `id` (the caller picks it): a short blip.
pub fn add_sound(project: &Project, id: SoundId) -> Entry {
    let name = spare_name("sound", |name| project.sounds.values().any(|s| s.name == name));
    set(id, Sound::synth(name, Synth::voice(synths::blip())))
}

fn set(id: SoundId, sound: Sound) -> Entry {
    Entry::Do(Command::SetSound { id, sound: Some(Box::new(sound)) })
}

/// Changes one of sound `id`'s fields. `Ok(None)` if nothing would change,
/// and an error to show if it can't.
pub fn sound_edit(project: &Project, id: SoundId, field: SoundField) -> Result<Option<Entry>, String> {
    let Some(old) = project.sounds.get(&id) else { return Ok(None) };
    let mut sound = old.clone();
    let level = |level: &mut f32, to: f64| {
        if moved(*level, to, LEVEL_DIGITS) {
            *level = to as f32;
        }
    };
    match field {
        SoundField::Name(name) => {
            // Not even its spaces change unless it's edited.
            if name == sound.name {
                return Ok(None);
            }
            let name = name.trim();
            if name.is_empty() {
                return Err("A sound needs a name".into());
            }
            if project.sounds.iter().any(|(&other, s)| other != id && s.name == name) {
                return Err(format!("There's already a sound named “{name}”"));
            }
            sound.name = name.to_owned();
        }
        SoundField::Volume(to) => level(&mut sound.volume, to),
        SoundField::PitchVariation(to) => level(&mut sound.pitch_variation, to),
        SoundField::VolumeVariation(to) => level(&mut sound.volume_variation, to),
        SoundField::Bus(bus) => sound.bus = bus,
        SoundField::Clock(clock) => sound.clock = clock.filter(|id| project.clocks.contains_key(id)),
        SoundField::Loops(loops) => sound.looping = loops,
        SoundField::Synth(edit) => {
            let synth = sound.sources.iter_mut().find_map(|s| match s {
                SoundSource::Synth(synth) => Some(synth),
                _ => None,
            });
            let Some(synth) = synth else { return Ok(None) };
            synths::edit(synth, edit)?;
        }
    }
    Ok((sound != *old).then(|| set(id, sound)))
}

/// Removes sound `id`. Only game code can be using it.
pub fn remove_sound(project: &Project, id: SoundId) -> Option<Entry> {
    project.sounds.contains_key(&id).then_some(Entry::Do(Command::SetSound { id, sound: None }))
}

/// What a sound's page asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum SoundAsk {
    Edit(SoundField),
    /// Play it (`true`), or stop.
    Listen(bool),
    /// Edit the song's notes.
    Open,
}

/// Properties' page for a sound.
pub(crate) struct SoundPage {
    pub(crate) page: gtk::Box,
    /// Listen and stop, for over the fields: they stay while those scroll.
    pub(crate) hear: gtk::Box,
    name: ShownEntry,
    volume: gtk::SpinButton,
    pitch_variation: gtk::SpinButton,
    volume_variation: gtk::SpinButton,
    bus: gtk::DropDown,
    clocks: gtk::StringList,
    clock: gtk::DropDown,
    /// The clocks `clock` lists after real time.
    clock_ids: Rc<RefCell<Vec<ClockId>>>,
    loops: gtk::CheckButton,
    synth: SynthFields,
    note: gtk::Label,
    open: gtk::Button,
}

const BUSES: [(&str, Bus); 2] = [("Effects", Bus::Effects), ("Music", Bus::Music)];

impl SoundPage {
    /// Fills `grid`, with the synth's fields in `synth_grid` under it. `ask`
    /// is called for each thing asked for, no edit while `quiet`.
    pub(crate) fn new(
        grid: gtk::Grid,
        synth_grid: gtk::Grid,
        quiet: &Rc<Cell<bool>>,
        ask: impl Fn(SoundAsk) + Clone + 'static,
    ) -> Self {
        let (q, a) = (quiet.clone(), ask.clone());
        let edit = move |field: SoundField| {
            if !q.get() {
                a(SoundAsk::Edit(field));
            }
        };
        let name = gtk::Entry::new();
        name.set_hexpand(true);
        let (e, f) = (name.clone(), edit.clone());
        commit_on_leave(&name, move || f(SoundField::Name(e.text().to_string())));

        let listen = gtk::Button::with_label("Listen");
        listen.set_hexpand(true);
        listen.set_tooltip_text(Some("Play it as the game would"));
        let a = ask.clone();
        listen.connect_clicked(move |_| a(SoundAsk::Listen(true)));
        let stop = gtk::Button::from_icon_name("media-playback-stop-symbolic");
        stop.set_tooltip_text(Some("Stop playing it"));
        let a = ask.clone();
        stop.connect_clicked(move |_| a(SoundAsk::Listen(false)));
        let hear = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        hear.set_margin_start(8);
        hear.set_margin_end(8);
        hear.set_margin_bottom(4);
        let open = gtk::Button::with_label("Edit Song");
        open.set_tooltip_text(Some("Show its notes in the timeline's place"));
        let a = ask.clone();
        open.connect_clicked(move |_| a(SoundAsk::Open));
        hear.append(&open);
        hear.append(&listen);
        hear.append(&stop);

        let level = |max: f64, step: f64, tip: &str, field: fn(f64) -> SoundField| {
            let spin = spin(0.0, max, step, LEVEL_DIGITS);
            spin.set_tooltip_text(Some(tip));
            let f = edit.clone();
            spin.connect_value_changed(move |s| f(field(s.value())));
            spin
        };
        let volume = level(4.0, 0.05, "1 is as loud as it's made", SoundField::Volume);
        let pitch_variation = level(
            24.0,
            0.25,
            "Each play is up to this many semitones higher or lower, at random",
            SoundField::PitchVariation,
        );
        let volume_variation = level(
            1.0,
            0.05,
            "Each play is up to this much louder or quieter, at random: 0.1 is a tenth",
            SoundField::VolumeVariation,
        );
        let bus = gtk::DropDown::from_strings(&BUSES.map(|(name, _)| name));
        bus.set_tooltip_text(Some("Which volume it follows: the effects' or the music's"));
        let f = edit.clone();
        bus.connect_selected_notify(move |d| {
            if let Some((_, bus)) = BUSES.get(d.selected() as usize) {
                f(SoundField::Bus(*bus));
            }
        });
        let clocks = gtk::StringList::new(&[]);
        let clock = gtk::DropDown::new(Some(clocks.clone()), None::<gtk::Expression>);
        clock.set_tooltip_text(Some(
            "A slowed clock slows and lowers what's on it, and a stopped one stops it",
        ));
        let clock_ids: Rc<RefCell<Vec<ClockId>>> = Rc::default();
        let (f, of) = (edit.clone(), clock_ids.clone());
        clock.connect_selected_notify(move |d| {
            if d.selected() != gtk::INVALID_LIST_POSITION {
                let id = d.selected().checked_sub(1).and_then(|i| of.borrow().get(i as usize).copied());
                f(SoundField::Clock(id));
            }
        });
        let loops = gtk::CheckButton::with_label("Loops when played as music");
        let f = edit.clone();
        loops.connect_toggled(move |b| f(SoundField::Loops(b.is_active())));
        let note = gtk::Label::new(None);
        note.set_xalign(0.0);
        note.set_wrap(true);
        note.add_css_class("dim-label");
        let rows: [(&str, &gtk::Widget); 8] = [
            ("Sound", name.upcast_ref()),
            ("", note.upcast_ref()),
            ("Volume", volume.upcast_ref()),
            ("Pitch varies", pitch_variation.upcast_ref()),
            ("Volume varies", volume_variation.upcast_ref()),
            ("Bus", bus.upcast_ref()),
            ("Clock", clock.upcast_ref()),
            ("", loops.upcast_ref()),
        ];
        let keys = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        for (row, (key, widget)) in rows.into_iter().enumerate() {
            let key = key_label(key);
            keys.add_widget(&key);
            grid.attach(&key, 0, row as i32, 1, 1);
            grid.attach(widget, 1, row as i32, 1, 1);
        }
        let synth =
            SynthFields::new(synth_grid.clone(), quiet, move |change| edit(SoundField::Synth(change)));
        synth.align(&keys);
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.append(&grid);
        page.append(&synth_grid);
        Self {
            page,
            hear,
            name: name.into(),
            volume,
            pitch_variation,
            volume_variation,
            bus,
            clocks,
            clock,
            clock_ids,
            loops,
            synth,
            note,
            open,
        }
    }

    /// Whether there's a song to open.
    pub(crate) fn show_open(&self, on: bool) {
        self.open.set_visible(on);
    }

    pub(crate) fn show(&self, view: &SoundView) {
        self.show_open(view.is_song());
        let sound = &view.sound;
        self.name.show(view.id, &sound.name);
        show_number(&self.volume, sound.volume as f64);
        show_number(&self.pitch_variation, sound.pitch_variation as f64);
        show_number(&self.volume_variation, sound.volume_variation as f64);
        self.bus.set_selected(BUSES.iter().position(|(_, bus)| *bus == sound.bus).unwrap_or(0) as u32);
        *self.clock_ids.borrow_mut() = view.clocks.iter().map(|(id, _)| *id).collect();
        show_choices(&self.clocks, &view.clock_choices());
        self.clock.set_selected(view.clock_choice());
        self.loops.set_active(sound.looping);
        self.synth.show(view.id, view.synth());
        self.note.set_label(&view.note());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synths::VoiceEdit;
    use backstage_core::{Asset, AssetId, AssetKind, ClockDef, Wave, sample};

    const HIT: SoundId = SoundId::from_raw(1);
    const PLAY: ClockId = ClockId::from_raw(2);

    fn apply(project: &Project, entry: Entry) -> Project {
        let Entry::Do(command) = entry else { panic!("{entry:?}") };
        let mut edited = project.clone();
        let undo = command.apply(&mut edited).unwrap();
        let mut back = edited.clone();
        undo.apply(&mut back).unwrap();
        assert_eq!(back, *project, "undone exactly");
        edited
    }

    fn edited(project: &Project, field: SoundField) -> Project {
        apply(project, sound_edit(project, HIT, field).unwrap().unwrap())
    }

    /// The sample with a clock and a new sound.
    fn with_sound() -> Project {
        let mut p = sample::bounce();
        p.clocks.insert(PLAY, ClockDef::new("play"));
        apply(&p, add_sound(&p, HIT))
    }

    #[test]
    fn a_sound_is_made_and_set_field_by_field() {
        let p = with_sound();
        assert_eq!(p.sounds[&HIT].name, "sound");
        let p = edited(&p, SoundField::Name(" hit ".into()));
        let p = edited(&p, SoundField::Volume(0.5));
        let p = edited(&p, SoundField::PitchVariation(1.5));
        let p = edited(&p, SoundField::VolumeVariation(0.25));
        let p = edited(&p, SoundField::Bus(Bus::Music));
        let p = edited(&p, SoundField::Clock(Some(PLAY)));
        let p = edited(&p, SoundField::Loops(true));
        let p = edited(&p, SoundField::Synth(SynthEdit::Voice(0, VoiceEdit::Wave(0))));
        let sound = &p.sounds[&HIT];
        let synth = Synth::voice(backstage_core::Voice { wave: Wave::Sine, ..synths::blip() });
        let expected = Sound {
            volume: 0.5,
            pitch_variation: 1.5,
            volume_variation: 0.25,
            bus: Bus::Music,
            clock: Some(PLAY),
            looping: true,
            ..Sound::synth("hit", synth)
        };
        assert_eq!(*sound, expected);
        for same in [
            SoundField::Name("hit".into()),
            SoundField::Volume(0.5),
            SoundField::Loops(true),
            SoundField::Synth(SynthEdit::Voice(0, VoiceEdit::Wave(0))),
        ] {
            assert_eq!(sound_edit(&p, HIT, same.clone()), Ok(None), "{same:?}");
        }
        let view = SoundView::build(&p, HIT).unwrap();
        assert_eq!((view.clock_choices(), view.clock_choice()), (vec!["Real time".into(), "play".into()], 1));
        assert_eq!(view.note(), "Game code plays it with cx.play_sound(\"hit\").");
        assert!(apply(&p, remove_sound(&p, HIT).unwrap()).sounds.is_empty());
        assert_eq!(remove_sound(&p, SoundId::from_raw(9)), None);
        assert!(sound_edit(&p, HIT, SoundField::Name(" ".into())).is_err());
    }

    #[test]
    fn names_that_are_taken_and_synths_that_cant_play_are_refused() {
        let p = with_sound();
        let p = apply(&p, add_sound(&p, SoundId::from_raw(3)));
        let taken = sound_edit(&p, HIT, SoundField::Name("sound 2".into()));
        assert_eq!(taken, Err("There's already a sound named “sound 2”".into()));
        let pitch = SynthEdit::Voice(0, VoiceEdit::Pitch("30000".into()));
        assert!(sound_edit(&p, HIT, SoundField::Synth(pitch)).is_err());
    }

    #[test]
    fn a_sound_of_files_or_several_sources_says_so() {
        let mut p = with_sound();
        let (asset, kind) = (AssetId::from_raw(5), AssetKind::Audio);
        p.assets.insert(asset, Asset { name: "zap".into(), path: "assets/zap.wav".into(), kind });
        let file = SoundSource::File(asset);
        let sources = &mut p.sounds.get_mut(&HIT).unwrap().sources;
        sources.insert(0, file.clone());
        let view = SoundView::build(&p, HIT).unwrap();
        assert!(view.synth().is_some() && view.note().starts_with("One of 2 is picked each time; this is"));
        // The synth changes, wherever it is.
        let q = edited(&p, SoundField::Synth(SynthEdit::AddVoice));
        assert_eq!(q.sounds[&HIT].sources[0], file);
        p.sounds.get_mut(&HIT).unwrap().sources = vec![file];
        let view = SoundView::build(&p, HIT).unwrap();
        assert!(view.synth().is_none() && view.note().starts_with("Plays zap.wav. "), "{}", view.note());
        assert_eq!(sound_edit(&p, HIT, SoundField::Synth(SynthEdit::AddVoice)), Ok(None));
    }
}
