//! Songs as the editor makes them: what each change does to one, and an
//! instrument's page in Properties. The song editor in the timeline's place
//! is `song_editor.rs`.

use crate::properties::{ShownEntry, commit_on_leave, key_label, moved, show_number, spare_name, spin};
use crate::synths::{self, SynthEdit, SynthFields};
use backstage_core::{
    Beats, Envelope, Instrument, Note, Part, Pattern, Pitch, Project, Song, SongNote, Sound, SoundId,
    SoundSource, Synth, Time, Voice, Wave,
};
use backstage_edit::{Command, Entry};
use gtk::prelude::*;
use std::cell::Cell;
use std::fmt;
use std::rc::Rc;

/// Beats a new pattern lasts, unless its instrument's last one says.
const NEW_LENGTH: u32 = 4;
/// The most beats the editor makes a pattern last.
pub const MAX_LENGTH: f64 = 256.0;
/// Decimals a volume, the tempo, and a pattern's length show.
const VOLUME_DIGITS: u32 = 2;
pub const TEMPO_DIGITS: u32 = 1;
pub const LENGTH_DIGITS: u32 = 2;

/// A row of the song editor: a part and its instrument, or an instrument that
/// has none, by their places in the song.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Row {
    pub instrument: usize,
    pub part: Option<usize>,
}

impl fmt::Display for Row {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} {:?}", self.instrument, self.part)
    }
}

/// The song's rows: its instruments in order, each with its parts.
pub fn rows(song: &Song) -> Vec<Row> {
    let mut rows = Vec::new();
    for (instrument, i) in song.instruments.iter().enumerate() {
        let parts = song.parts.iter().enumerate().filter(|(_, p)| p.instrument == i.name);
        let mut parts: Vec<_> = parts.map(|(at, _)| Row { instrument, part: Some(at) }).collect();
        if parts.is_empty() {
            parts.push(Row { instrument, part: None });
        }
        rows.extend(parts);
    }
    rows
}

/// The song that sound `id` is, if it's one.
pub fn song(project: &Project, id: SoundId) -> Option<&Song> {
    match &project.sounds.get(&id)?.sources[..] {
        [SoundSource::Song(song)] => Some(song),
        _ => None,
    }
}

/// A change to a song.
#[derive(Debug, Clone, PartialEq)]
pub enum SongEdit {
    Tempo(f64),
    /// Adds one, with a pattern to fill.
    AddInstrument,
    /// Removes a row, and its instrument with the last of them. Its patterns
    /// that have notes stay.
    RemoveRow(Row),
    Instrument(Row, InstrumentField),
    /// Plays a pattern on this row after what's there.
    Play(Row, String),
    /// The same with a new one.
    PlayNew(Row),
    /// Takes the pattern at this place out of the row.
    Unplay(Row, usize),
    /// Moves the pattern at the first place to the second.
    Shift(Row, usize, usize),
    Pattern(String, PatternEdit),
}

/// A change to one of a song's instruments.
#[derive(Debug, Clone, PartialEq)]
pub enum InstrumentField {
    Name(String),
    /// Of the row.
    Volume(f64),
    /// The note the synth sounds as written, as typed.
    Root(String),
    Percussive(bool),
    Synth(SynthEdit),
}

/// A change to one of a song's patterns.
#[derive(Debug, Clone, PartialEq)]
pub enum PatternEdit {
    Rename(String),
    /// In beats.
    Length(f64),
    /// Adds a copy.
    Copy,
    Remove,
    AddNote(SongNote),
    /// Changes this note to that, or removes it.
    Note(SongNote, Option<SongNote>),
}

/// A soft voice for a new instrument.
fn new_instrument(name: String) -> Instrument {
    let envelope =
        Envelope { attack: Time::from_ratio(1, 200), hold: Time::ZERO, decay: Time::from_ratio(3, 20) };
    let voice = Voice { volume: 0.5, ..Voice::new(Wave::Triangle, Pitch::Note(Note(60)), envelope) };
    Instrument { name, synth: Synth::voice(voice), root: Note(60), percussive: false }
}

fn new_pattern(song: &Song, instrument: &str, length: Beats) -> Pattern {
    let taken = |name: &str| song.patterns.iter().any(|p| p.name == name);
    let mut names = (1..).map(|n| format!("{instrument} {n}"));
    let name = names.find(|name| !taken(name)).expect("one is free");
    Pattern { name, length, notes: Vec::new() }
}

/// Adds a song with ID `id` (the caller picks it): an instrument with a
/// pattern to fill.
pub fn add_song(project: &Project, id: SoundId) -> Entry {
    let name = spare_name("song", |name| project.sounds.values().any(|s| s.name == name));
    let mut song = Song {
        tempo: 120.0,
        instruments: vec![new_instrument("lead".into())],
        patterns: Vec::new(),
        parts: Vec::new(),
    };
    let pattern = new_pattern(&song, "lead", Beats::whole(NEW_LENGTH));
    song.parts.push(Part { instrument: "lead".into(), volume: 1.0, patterns: vec![pattern.name.clone()] });
    song.patterns.push(pattern);
    set(id, Sound::song(name, song))
}

fn set(id: SoundId, sound: Sound) -> Entry {
    Entry::Do(Command::SetSound { id, sound: Some(Box::new(sound)) })
}

/// Changes song `id`. `Ok(None)` if nothing would change, and an error to
/// show if it can't.
pub fn song_edit(project: &Project, id: SoundId, edit: SongEdit) -> Result<Option<Entry>, String> {
    let Some(old) = song(project, id) else { return Ok(None) };
    let mut new = old.clone();
    change(&mut new, edit)?;
    if new == *old {
        return Ok(None);
    }
    if let Some(why) = new.problem() {
        return Err(format!("Not changed: {why}"));
    }
    let sources = vec![SoundSource::Song(Box::new(new))];
    Ok(Some(set(id, Sound { sources, ..project.sounds[&id].clone() })))
}

/// Makes `edit`, or explains why it can't. What it's about may be gone: then
/// nothing changes.
fn change(song: &mut Song, edit: SongEdit) -> Result<(), String> {
    match edit {
        SongEdit::Tempo(to) => {
            if moved(song.tempo, to, TEMPO_DIGITS) {
                song.tempo = to as f32;
            }
        }
        SongEdit::AddInstrument => {
            let name = spare_name("instrument", |name| song.instruments.iter().any(|i| i.name == name));
            let pattern = new_pattern(song, &name, Beats::whole(NEW_LENGTH));
            let patterns = vec![pattern.name.clone()];
            song.patterns.push(pattern);
            song.parts.push(Part { instrument: name.clone(), volume: 1.0, patterns });
            song.instruments.push(new_instrument(name));
        }
        SongEdit::RemoveRow(row) => {
            let all = rows(song);
            if !all.contains(&row) {
                return Ok(());
            }
            if let Some(part) = row.part {
                if song.parts.len() == 1 {
                    return Err("Not removed: a song needs an instrument that plays".into());
                }
                let part = song.parts.remove(part);
                let played = |name: &String| song.parts.iter().any(|p| p.patterns.contains(name));
                song.patterns
                    .retain(|p| !p.notes.is_empty() || !part.patterns.contains(&p.name) || played(&p.name));
            }
            if all.iter().filter(|r| r.instrument == row.instrument).count() == 1 {
                song.instruments.remove(row.instrument);
            }
            if song.length() <= 0.0 {
                return Err("Not removed: nothing else in the song plays a pattern".into());
            }
        }
        SongEdit::Instrument(row, field) => return change_instrument(song, row, field),
        SongEdit::Play(row, pattern) => {
            if song.patterns.iter().any(|p| p.name == pattern) {
                play(song, row, pattern);
            }
        }
        SongEdit::PlayNew(row) => {
            let Some(instrument) = song.instruments.get(row.instrument) else { return Ok(()) };
            let last = row.part.and_then(|part| song.parts.get(part)?.patterns.last());
            let last = last.and_then(|name| song.patterns.iter().find(|p| p.name == *name));
            let length = last.map_or(Beats::whole(NEW_LENGTH), |p| p.length);
            let pattern = new_pattern(song, &instrument.name, length);
            let name = pattern.name.clone();
            song.patterns.push(pattern);
            play(song, row, name);
        }
        SongEdit::Unplay(row, at) => {
            if let Some(part) = row.part.and_then(|part| song.parts.get_mut(part))
                && at < part.patterns.len()
            {
                part.patterns.remove(at);
            }
            if song.length() <= 0.0 {
                return Err("Not removed: a song plays at least one pattern".into());
            }
        }
        SongEdit::Shift(row, from, to) => {
            if let Some(part) = row.part.and_then(|part| song.parts.get_mut(part))
                && from.max(to) < part.patterns.len()
            {
                let pattern = part.patterns.remove(from);
                part.patterns.insert(to, pattern);
            }
        }
        SongEdit::Pattern(name, edit) => {
            if let Some(at) = song.patterns.iter().position(|p| p.name == name) {
                return change_pattern(song, at, edit);
            }
        }
    }
    Ok(())
}

/// Adds `pattern` to the end of `row`, which gets a part if it has none.
fn play(song: &mut Song, row: Row, pattern: String) {
    let part = match row.part {
        Some(part) => song.parts.get_mut(part),
        None => song.instruments.get(row.instrument).map(|i| {
            song.parts.push(Part { instrument: i.name.clone(), volume: 1.0, patterns: Vec::new() });
            song.parts.last_mut().expect("just added")
        }),
    };
    if let Some(part) = part {
        part.patterns.push(pattern);
    }
}

fn change_instrument(song: &mut Song, row: Row, field: InstrumentField) -> Result<(), String> {
    let at = row.instrument;
    if at >= song.instruments.len() {
        return Ok(());
    }
    match field {
        InstrumentField::Name(name) => {
            // Not even its spaces change unless it's edited.
            let old = song.instruments[at].name.clone();
            if name == old || name.trim() == old {
                return Ok(());
            }
            let name = name.trim();
            if name.is_empty() {
                return Err("An instrument needs a name".into());
            }
            if song.instruments.iter().any(|i| i.name == name) {
                return Err(format!("There's already an instrument named “{name}”"));
            }
            for part in song.parts.iter_mut().filter(|p| p.instrument == old) {
                part.instrument = name.to_owned();
            }
            song.instruments[at].name = name.to_owned();
        }
        InstrumentField::Volume(to) => {
            if let Some(part) = row.part.and_then(|part| song.parts.get_mut(part))
                && moved(part.volume, to, VOLUME_DIGITS)
            {
                part.volume = to as f32;
            }
        }
        InstrumentField::Root(text) => match synths::read_pitch(&text)? {
            Pitch::Note(note) => song.instruments[at].root = note,
            Pitch::Hz(_) => return Err(format!("“{}” isn't a note: type one like C4 or F#3", text.trim())),
        },
        InstrumentField::Percussive(on) => song.instruments[at].percussive = on,
        InstrumentField::Synth(edit) => synths::edit(&mut song.instruments[at].synth, edit)?,
    }
    Ok(())
}

fn change_pattern(song: &mut Song, at: usize, edit: PatternEdit) -> Result<(), String> {
    let name = song.patterns[at].name.clone();
    let pattern = &mut song.patterns[at];
    match edit {
        PatternEdit::Rename(to) => {
            if to == name || to.trim() == name {
                return Ok(());
            }
            let to = to.trim();
            if to.is_empty() {
                return Err("A pattern needs a name".into());
            }
            if song.patterns.iter().any(|p| p.name == to) {
                return Err(format!("There's already a pattern named “{to}”"));
            }
            for played in song.parts.iter_mut().flat_map(|p| &mut p.patterns).filter(|p| **p == name) {
                *played = to.to_owned();
            }
            song.patterns[at].name = to.to_owned();
        }
        PatternEdit::Length(to) => {
            if !moved(pattern.length.as_f64() as f32, to, LENGTH_DIGITS) {
                return Ok(());
            }
            let Some(length) = Beats::new((to * 100.0).round() as i64, 100) else { return Ok(()) };
            let ends = pattern.notes.iter().filter_map(|n| n.at.checked_add(n.length));
            if let Some(end) = ends.max().filter(|end| *end > length) {
                return Err(format!(
                    "“{name}” has a note until beat {end}: move, shorten, or delete it first"
                ));
            }
            pattern.length = length;
        }
        PatternEdit::Copy => {
            let copy = spare_name(&name, |name| song.patterns.iter().any(|p| p.name == name));
            let copy = Pattern { name: copy, ..song.patterns[at].clone() };
            song.patterns.insert(at + 1, copy);
        }
        PatternEdit::Remove => {
            if let Some(part) = song.parts.iter().find(|p| p.patterns.contains(&name)) {
                return Err(format!("Not deleted: {} plays “{name}”", part.instrument));
            }
            song.patterns.remove(at);
        }
        PatternEdit::AddNote(note) => add_note(pattern, note),
        PatternEdit::Note(old, new) => {
            let Some(place) = pattern.notes.iter().position(|n| *n == old) else { return Ok(()) };
            let there = |n: &SongNote| new.is_some_and(|new| (n.at, n.note) == (new.at, new.note));
            if pattern.notes.iter().enumerate().any(|(i, n)| i != place && there(n)) {
                return Err("There's already a note there".into());
            }
            pattern.notes.remove(place);
            if let Some(new) = new {
                add_note(pattern, new);
            }
        }
    }
    Ok(())
}

/// Puts `note` in its place in time, unless one like it starts there.
fn add_note(pattern: &mut Pattern, note: SongNote) {
    if !pattern.notes.iter().any(|n| (n.at, n.note) == (note.at, note.note)) {
        let after = pattern.notes.iter().position(|n| (n.at, n.note) > (note.at, note.note));
        pattern.notes.insert(after.unwrap_or(pattern.notes.len()), note);
    }
}

/// What Properties shows of a song's instrument.
#[derive(Debug, Clone, PartialEq)]
pub struct InstrumentView {
    pub song: SoundId,
    pub row: Row,
    pub instrument: Instrument,
    /// None if it plays nothing yet.
    pub volume: Option<f32>,
}

impl InstrumentView {
    pub fn build(project: &Project, id: SoundId, row: Row) -> Option<Self> {
        let song = song(project, id)?;
        if !rows(song).contains(&row) {
            return None;
        }
        let instrument = song.instruments[row.instrument].clone();
        let volume = row.part.map(|part| song.parts[part].volume);
        Some(Self { song: id, row, instrument, volume })
    }
}

/// Properties' page for an instrument.
pub(crate) struct InstrumentPage {
    pub(crate) page: gtk::Box,
    name: ShownEntry,
    volume: gtk::SpinButton,
    root: ShownEntry,
    percussive: gtk::CheckButton,
    synth: SynthFields,
}

impl InstrumentPage {
    /// Fills `grid`, with the synth's fields in `synth_grid` under it.
    /// `report` is called for each change asked for, none while `quiet`.
    pub(crate) fn new(
        grid: gtk::Grid,
        synth_grid: gtk::Grid,
        quiet: &Rc<Cell<bool>>,
        report: impl Fn(InstrumentField) + Clone + 'static,
    ) -> Self {
        let q = quiet.clone();
        let edit = move |field: InstrumentField| {
            if !q.get() {
                report(field);
            }
        };
        let name = gtk::Entry::new();
        name.set_hexpand(true);
        let (e, f) = (name.clone(), edit.clone());
        commit_on_leave(&name, move || f(InstrumentField::Name(e.text().into())));
        let volume = spin(0.0, 4.0, 0.05, VOLUME_DIGITS);
        volume.set_tooltip_text(Some("How loud it is in the song. 1 is as loud as its synth is"));
        let f = edit.clone();
        volume.connect_value_changed(move |s| f(InstrumentField::Volume(s.value())));
        let root = gtk::Entry::new();
        root.set_tooltip_text(Some(
            "The note at which the synth sounds as it's written below. Others are that much higher or lower",
        ));
        let (e, f) = (root.clone(), edit.clone());
        commit_on_leave(&root, move || f(InstrumentField::Root(e.text().into())));
        let percussive = gtk::CheckButton::with_label("Ignores note lengths");
        percussive.set_tooltip_text(Some("For drums: a note sounds as long as the synth does"));
        let f = edit.clone();
        percussive.connect_toggled(move |b| f(InstrumentField::Percussive(b.is_active())));
        let rows: [(&str, &gtk::Widget); 4] = [
            ("Name", name.upcast_ref()),
            ("Volume", volume.upcast_ref()),
            ("Synth plays at", root.upcast_ref()),
            ("Percussion", percussive.upcast_ref()),
        ];
        let keys = gtk::SizeGroup::new(gtk::SizeGroupMode::Horizontal);
        for (row, (key, widget)) in rows.into_iter().enumerate() {
            let key = key_label(key);
            keys.add_widget(&key);
            grid.attach(&key, 0, row as i32, 1, 1);
            grid.attach(widget, 1, row as i32, 1, 1);
        }
        let synth =
            SynthFields::new(synth_grid.clone(), quiet, move |change| edit(InstrumentField::Synth(change)));
        synth.align(&keys);
        let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        page.append(&grid);
        page.append(&synth_grid);
        Self { page, name: name.into(), volume, root: root.into(), percussive, synth }
    }

    pub(crate) fn show(&self, view: &InstrumentView) {
        let whose = format!("{} {}", view.song, view.row);
        self.name.show(&whose, &view.instrument.name);
        self.volume.set_sensitive(view.volume.is_some());
        show_number(&self.volume, view.volume.unwrap_or(1.0) as f64);
        self.root.show(&whose, &view.instrument.root.to_string());
        self.percussive.set_active(view.instrument.percussive);
        self.synth.show(&whose, Some(&view.instrument.synth));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample;

    const SONG: SoundId = SoundId::from_raw(1);
    const LEAD: Row = Row { instrument: 0, part: Some(0) };
    const SECOND: Row = Row { instrument: 1, part: Some(1) };

    fn apply(project: &Project, entry: Entry) -> Project {
        let Entry::Do(command) = entry else { panic!("{entry:?}") };
        let mut edited = project.clone();
        let undo = command.apply(&mut edited).unwrap();
        let mut back = edited.clone();
        undo.apply(&mut back).unwrap();
        assert_eq!(back, *project, "undone exactly");
        edited
    }

    fn edited(project: &Project, edit: SongEdit) -> Project {
        apply(project, song_edit(project, SONG, edit).unwrap().unwrap())
    }

    fn refused(project: &Project, edit: SongEdit) -> String {
        song_edit(project, SONG, edit).unwrap_err()
    }

    fn new_song() -> Project {
        let p = sample::bounce();
        apply(&p, add_song(&p, SONG))
    }

    fn b(num: i64, den: i64) -> Beats {
        Beats::new(num, den).unwrap()
    }

    fn note(at: Beats, length: Beats, note: u8) -> SongNote {
        SongNote { at, length, note: Note(note), velocity: 1.0 }
    }

    fn pattern(edit: PatternEdit) -> SongEdit {
        SongEdit::Pattern("lead 1".into(), edit)
    }

    #[test]
    fn a_new_song_can_play_and_grows_by_instruments_and_patterns() {
        let p = new_song();
        assert_eq!((p.sounds[&SONG].name.as_str(), p.sounds[&SONG].looping), ("song", true));
        let p = edited(&p, SongEdit::AddInstrument);
        assert_eq!(rows(song(&p, SONG).unwrap()), [LEAD, SECOND]);
        let p = edited(&p, pattern(PatternEdit::Length(8.0)));
        let p = edited(&p, SongEdit::PlayNew(LEAD));
        let p = edited(&p, SongEdit::PlayNew(SECOND));
        let p = edited(&p, SongEdit::Play(SECOND, "lead 1".into()));
        let p = edited(&p, SongEdit::Tempo(132.0));
        let s = song(&p, SONG).unwrap();
        assert_eq!((s.tempo, s.length()), (132.0, 16.0));
        assert_eq!(s.parts[0].patterns, ["lead 1", "lead 2"]);
        assert_eq!(s.parts[1].patterns, ["instrument 1", "instrument 2", "lead 1"]);
        let lengths: Vec<_> = s.patterns.iter().map(|p| p.length.as_f64()).collect();
        assert_eq!(lengths, [8.0, 4.0, 8.0, 4.0], "as long as the one before it on the row");

        let p = edited(&p, SongEdit::Shift(LEAD, 0, 1));
        assert_eq!(song(&p, SONG).unwrap().parts[0].patterns, ["lead 2", "lead 1"]);
        let p = edited(&p, SongEdit::Unplay(LEAD, 0));
        let s = song(&p, SONG).unwrap();
        assert_eq!((&s.parts[0].patterns[..], s.patterns.len()), (&["lead 1".to_owned()][..], 4));
        for gone in [
            SongEdit::Tempo(132.04),
            SongEdit::Unplay(LEAD, 7),
            SongEdit::Shift(LEAD, 0, 7),
            SongEdit::Play(LEAD, "gone".into()),
            SongEdit::PlayNew(Row { instrument: 7, part: Some(7) }),
            SongEdit::RemoveRow(Row { instrument: 7, part: None }),
            SongEdit::Pattern("gone".into(), PatternEdit::Remove),
        ] {
            assert_eq!(song_edit(&p, SONG, gone.clone()), Ok(None), "{gone:?}");
        }
    }

    #[test]
    fn renaming_keeps_the_parts_playing() {
        let p = edited(&new_song(), SongEdit::AddInstrument);
        let named = |name: &str| SongEdit::Instrument(LEAD, InstrumentField::Name(name.into()));
        assert!(refused(&p, named("instrument")).contains("already an instrument"));
        let p = edited(&p, named(" bass "));
        let p = edited(&p, pattern(PatternEdit::Rename("riff".into())));
        let s = song(&p, SONG).unwrap();
        assert_eq!((s.parts[0].instrument.as_str(), s.parts[0].patterns[0].as_str()), ("bass", "riff"));
        assert_eq!(s.length(), 4.0);
        let p = edited(&p, SongEdit::PlayNew(LEAD));
        let taken = SongEdit::Pattern("riff".into(), PatternEdit::Rename("bass 1".into()));
        assert!(refused(&p, taken).contains("already a pattern"));
    }

    #[test]
    fn what_a_song_needs_cant_be_removed() {
        let p = new_song();
        assert!(refused(&p, SongEdit::RemoveRow(LEAD)).contains("needs an instrument"));
        assert!(refused(&p, SongEdit::Unplay(LEAD, 0)).contains("at least one pattern"));
        assert_eq!(refused(&p, pattern(PatternEdit::Remove)), "Not deleted: lead plays “lead 1”");
        let p = edited(&p, SongEdit::AddInstrument);
        let silent = edited(&p, SongEdit::Unplay(SECOND, 0));
        assert!(refused(&silent, SongEdit::RemoveRow(LEAD)).contains("nothing else"));
        let q = edited(&p, SongEdit::RemoveRow(SECOND));
        assert_eq!(q, new_song());
        let p = edited(&p, pattern(PatternEdit::Copy));
        let p = edited(&p, SongEdit::Pattern("lead 1 2".into(), PatternEdit::Remove));
        assert_eq!(song(&p, SONG).unwrap().patterns.len(), 2);
    }

    /// Two parts on one instrument, which files can have, are two rows, and
    /// an instrument with none is one that can be given patterns.
    #[test]
    fn rows_are_parts_and_instruments_without_one() {
        let mut p = edited(&new_song(), SongEdit::AddInstrument);
        let [SoundSource::Song(s)] = &mut p.sounds.get_mut(&SONG).unwrap().sources[..] else { panic!() };
        s.parts[1].instrument = "lead".into();
        s.parts[1].patterns = vec!["lead 1".into()];
        let bare = Row { instrument: 1, part: None };
        let other = Row { instrument: 0, part: Some(1) };
        assert_eq!(rows(song(&p, SONG).unwrap()), [LEAD, other, bare]);
        assert_eq!(InstrumentView::build(&p, SONG, bare).unwrap().volume, None);
        let one_part = edited(&p, SongEdit::RemoveRow(other));
        assert_eq!(rows(song(&one_part, SONG).unwrap()), [LEAD, bare], "the instrument still plays");
        let q = edited(&p, SongEdit::PlayNew(bare));
        assert_eq!(rows(song(&q, SONG).unwrap())[2], Row { instrument: 1, part: Some(2) });
        assert_eq!(InstrumentView::build(&q, SONG, bare), None);
    }

    #[test]
    fn an_instrument_is_set_field_by_field() {
        let p = new_song();
        let set = |p: &Project, field| edited(p, SongEdit::Instrument(LEAD, field));
        let p = set(&p, InstrumentField::Volume(0.16));
        let p = set(&p, InstrumentField::Root("a3".into()));
        let p = set(&p, InstrumentField::Percussive(true));
        let p = set(&p, InstrumentField::Synth(SynthEdit::AddVoice));
        let view = InstrumentView::build(&p, SONG, LEAD).unwrap();
        assert_eq!(
            (view.volume, view.instrument.root, view.instrument.percussive),
            (Some(0.16), Note(57), true)
        );
        assert_eq!(view.instrument.synth.voices.len(), 2);
        let hz = SongEdit::Instrument(LEAD, InstrumentField::Root("440".into()));
        assert!(refused(&p, hz).contains("isn't a note"));
    }

    #[test]
    fn notes_are_added_moved_and_removed_in_order() {
        let p = new_song();
        let (first, second) = (note(Beats::ZERO, b(1, 2), 60), note(b(1, 1), b(1, 1), 64));
        let p = edited(&p, pattern(PatternEdit::AddNote(second)));
        let p = edited(&p, pattern(PatternEdit::AddNote(first)));
        let notes = |p: &Project| song(p, SONG).unwrap().patterns[0].notes.clone();
        assert_eq!(notes(&p), [first, second]);
        let again = pattern(PatternEdit::AddNote(note(Beats::ZERO, b(1, 1), 60)));
        assert_eq!(song_edit(&p, SONG, again), Ok(None), "one starts there");
        let moved = note(b(2, 1), b(3, 2), 60);
        let q = edited(&p, pattern(PatternEdit::Note(first, Some(moved))));
        assert_eq!(notes(&q), [second, moved]);
        let onto = pattern(PatternEdit::Note(first, Some(note(second.at, b(1, 2), 64))));
        assert!(refused(&p, onto).contains("already a note"));
        let q = edited(&q, pattern(PatternEdit::Note(second, None)));
        assert_eq!(notes(&q), [moved]);
        assert_eq!(song_edit(&q, SONG, pattern(PatternEdit::Note(first, None))), Ok(None), "gone already");

        // It can't end past the pattern, nor the pattern before it.
        assert!(
            refused(&q, pattern(PatternEdit::AddNote(note(b(7, 2), b(1, 1), 60)))).contains("end inside")
        );
        assert!(refused(&q, pattern(PatternEdit::Length(3.0))).contains("a note until beat 3.5"));
        assert_eq!(song(&edited(&q, pattern(PatternEdit::Length(3.5))), SONG).unwrap().length(), 3.5);
    }

    /// The brick breaker's theme can be made from an empty project with what
    /// the editor asks for alone.
    #[test]
    fn the_brick_breakers_theme_can_be_made_from_nothing() {
        let samples = concat!(env!("CARGO_MANIFEST_DIR"), "/../../samples/brick_breaker.bs2d");
        let brick_breaker = backstage_core::io::load(std::path::Path::new(samples)).unwrap();
        let theme = brick_breaker.sounds.keys().find_map(|&id| song(&brick_breaker, id)).unwrap();

        let mut p = new_song();
        let first = SongEdit::Instrument(LEAD, InstrumentField::Name(theme.instruments[0].name.clone()));
        p = edited(&p, first);
        for (i, instrument) in theme.instruments.iter().enumerate().skip(1) {
            let row = Row { instrument: i, part: Some(i) };
            p = edited(&p, SongEdit::AddInstrument);
            p = edited(&p, SongEdit::Instrument(row, InstrumentField::Name(instrument.name.clone())));
        }
        p = edited(&p, SongEdit::Tempo(theme.tempo as f64));
        for (i, instrument) in theme.instruments.iter().enumerate() {
            let row = Row { instrument: i, part: Some(i) };
            let part = &theme.parts[i];
            assert_eq!(part.instrument, instrument.name);
            let mut set = |field| {
                if let Some(entry) = song_edit(&p, SONG, SongEdit::Instrument(row, field)).unwrap() {
                    p = apply(&p, entry);
                }
            };
            set(InstrumentField::Volume(part.volume as f64));
            set(InstrumentField::Root(instrument.root.to_string()));
            set(InstrumentField::Percussive(instrument.percussive));
            for edit in synths::tests::making(
                &instrument.synth,
                &song(&new_song(), SONG).unwrap().instruments[0].synth,
            ) {
                set(InstrumentField::Synth(edit));
            }
        }
        // Each row has its first pattern already.
        for (i, part) in theme.parts.iter().enumerate() {
            let row = Row { instrument: i, part: Some(i) };
            for (k, name) in part.patterns.iter().enumerate() {
                if part.patterns[..k].contains(name) {
                    p = edited(&p, SongEdit::Play(row, name.clone()));
                    continue;
                }
                if k > 0 {
                    p = edited(&p, SongEdit::PlayNew(row));
                }
                let new = song(&p, SONG).unwrap().parts[i].patterns[k].clone();
                if new != *name {
                    p = edited(&p, SongEdit::Pattern(new, PatternEdit::Rename(name.clone())));
                }
                let pattern = theme.patterns.iter().find(|p| p.name == *name).unwrap();
                let change = |edit| SongEdit::Pattern(name.clone(), edit);
                if let Some(entry) =
                    song_edit(&p, SONG, change(PatternEdit::Length(pattern.length.as_f64()))).unwrap()
                {
                    p = apply(&p, entry);
                }
                for note in &pattern.notes {
                    p = edited(&p, change(PatternEdit::AddNote(*note)));
                }
            }
        }
        let made = song(&p, SONG).unwrap();
        assert_eq!((&made.instruments, &made.parts), (&theme.instruments, &theme.parts));
        assert_eq!(made.notes(), theme.notes());
    }
}
