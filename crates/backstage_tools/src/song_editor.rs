//! The song editor, in the timeline's place while a song is open: a row for
//! each instrument with the patterns it plays in order, and under them the
//! notes of one pattern on a grid, pitches down and steps across.
//!
//! What's shown and picked ([`View`]) and what the pointer does to notes are
//! plain data, tested without GTK. The [`SongEditor`] draws them with cairo
//! and asks the app for each change ([`SongEdit`]), one entry each.

use crate::context_menu;
use crate::delete_key::DeleteKey;
use crate::properties::{ShownEntry, commit_on_leave, commit_typing, show_choices, show_number, spin};
use crate::songs::{LENGTH_DIGITS, MAX_LENGTH, PatternEdit, Row, SongEdit, TEMPO_DIGITS, rows};
use crate::timeline::{Palette, Rgb, rgb, theme_palette};
use backstage_core::song::{MAX_TEMPO, MIN_TEMPO};
use backstage_core::{Beats, Note, Pattern, Song, SongNote, SoundId};
use gtk::glib;
use gtk::prelude::*;
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

/// The names' column, as wide as the timeline's outliner starts.
const NAMES_W: i32 = 240;
/// An instrument's row, and the beats' numbers over them.
const ROW_H: f64 = 26.0;
const RULER_H: f64 = 20.0;
/// What a beat is at least wide over there, and the + after a row's patterns.
const MIN_BEAT: f64 = 6.0;
const PLUS_W: f64 = 34.0;
/// A pitch's row in the grid, the keys beside them, and what a step is at
/// least wide.
const PITCH_H: f64 = 13.0;
const KEYS_W: f64 = 52.0;
const MIN_STEP: f64 = 7.0;
/// Space after the end of the pattern.
const PAD_R: f64 = 14.0;
/// How near a note's end a press takes that, to change its length.
const EDGE: f64 = 6.0;
/// How far the pointer goes before a pressed pattern moves.
const DRAG_START: f64 = 4.0;
const PITCHES: u8 = 128;

/// The steps notes snap to, in beats.
const STEPS: [(&str, i64, i64); 6] = [
    ("1 beat", 1, 1),
    ("1/2 beat", 1, 2),
    ("1/3 beat", 1, 3),
    ("1/4 beat", 1, 4),
    ("1/6 beat", 1, 6),
    ("1/8 beat", 1, 8),
];
const FIRST_STEP: usize = 1;

/// The instruments' colours, by their places; white text reads on each.
const COLORS: [(u8, u8, u8); 8] = [
    (0x7a, 0x5c, 0xc4),
    (0x1a, 0x7f, 0x8c),
    (0xb5, 0x54, 0x2a),
    (0x8a, 0x68, 0x11),
    (0x5b, 0x6b, 0x7d),
    (0x4a, 0x7d, 0x2f),
    (0xb0, 0x41, 0x7f),
    (0x3a, 0x66, 0xb8),
];

fn color(instrument: usize) -> Rgb {
    let (r, g, b) = COLORS[instrument % COLORS.len()];
    let part = |c: u8| c as f64 / 255.0;
    (part(r), part(g), part(b))
}

/// The open song.
#[derive(Debug, Clone, PartialEq)]
pub struct SongModel {
    pub id: SoundId,
    pub name: String,
    pub song: Song,
    /// How fast its clock starts out, for the playhead.
    pub speed: f64,
}

/// A song being heard, as it was when it started: changes to it are heard the
/// next time.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Playing {
    pub id: SoundId,
    since: Instant,
    beats_per_second: f64,
    beats: f64,
}

impl Playing {
    /// It starts now.
    pub fn now(song: &SongModel) -> Self {
        let beats_per_second = song.song.tempo as f64 / 60.0 * song.speed;
        Self { id: song.id, since: Instant::now(), beats_per_second, beats: song.song.length() }
    }

    /// The beat it's at `seconds` after it started, until it's over.
    fn beat(&self, seconds: f64) -> Option<f64> {
        Some(seconds * self.beats_per_second).filter(|beat| *beat < self.beats)
    }
}

/// A pattern where a row plays it, in beats from the song's start.
#[derive(Debug, Clone, PartialEq)]
struct Block {
    pattern: String,
    start: f64,
    length: f64,
}

fn pattern<'a>(song: &'a Song, name: &str) -> Option<&'a Pattern> {
    song.patterns.iter().find(|p| p.name == name)
}

/// The patterns `row` plays, by name.
fn played(song: &Song, row: Row) -> &[String] {
    row.part.and_then(|part| song.parts.get(part)).map_or(&[], |p| &p.patterns)
}

/// `names` back to back.
fn blocks(song: &Song, names: &[String]) -> Vec<Block> {
    let mut start = 0.0;
    let lengths = names.iter().map(|name| (name, pattern(song, name).map_or(0.0, |p| p.length.as_f64())));
    lengths
        .map(|(name, length)| {
            let block = Block { pattern: name.clone(), start, length };
            start += length;
            block
        })
        .collect()
}

/// What of the song is shown and picked.
#[derive(Debug, Default)]
struct View {
    song: Option<SongModel>,
    row: Row,
    /// The picked pattern of the row, by its place there.
    block: Option<usize>,
    /// The pattern whose notes show.
    pattern: Option<String>,
    note: Option<SongNote>,
}

impl View {
    fn shown(&self) -> Option<&Pattern> {
        pattern(&self.song.as_ref()?.song, self.pattern.as_ref()?)
    }

    fn pick_row(&mut self, row: Row) {
        self.row = row;
        self.pick_block(0);
        self.block = None;
    }

    /// Picks the row's pattern at `at`, if there's one, and shows its notes.
    fn pick_block(&mut self, at: usize) {
        let Some(open) = &self.song else { return };
        let Some(name) = played(&open.song, self.row).get(at).cloned() else {
            self.block = None;
            return;
        };
        self.block = Some(at);
        self.pick_pattern(name);
    }

    /// Picks the pattern at `at` if it's the one shown: a moved one.
    fn keep_block(&mut self, at: usize) {
        let Some(open) = &self.song else { return };
        let there = played(&open.song, self.row).get(at);
        self.block = (there.is_some() && there == self.pattern.as_ref()).then_some(at);
    }

    fn pick_pattern(&mut self, name: String) {
        if self.pattern.as_ref() != Some(&name) {
            self.note = None;
        }
        self.pattern = Some(name);
    }

    /// Shows `new`. What was picked stays, unless it's gone; what was just
    /// added is picked. Whether that's another instrument.
    fn show(&mut self, new: Option<SongModel>) -> bool {
        let old = std::mem::replace(&mut self.song, new);
        let Some(open) = &self.song else {
            *self = Self::default();
            return false;
        };
        let (song, all) = (open.song.clone(), rows(&open.song));
        let song = &song;
        let Some(old) = old.filter(|old| old.id == open.id) else {
            *self = Self { song: self.song.take(), ..Self::default() };
            self.pick_row(all[0]);
            self.block = Some(0);
            return false;
        };
        let count = old.song.instruments.len();
        let added = song.instruments.len() == count + 1
            && song.instruments[..count].iter().map(|i| &i.name).eq(old
                .song
                .instruments
                .iter()
                .map(|i| &i.name));
        let mut fresh = song.patterns.iter().filter(|p| pattern(&old.song, &p.name).is_none());
        let fresh = fresh.next().filter(|_| fresh.next().is_none()).map(|p| p.name.clone());
        if added {
            self.row = *all.last().expect("it has instruments");
            self.block = None;
        } else if !all.contains(&self.row) || song.instruments.len() < count {
            // It got its first part, or one is gone: the next takes its place.
            let same = all.iter().find(|r| r.instrument == self.row.instrument);
            let row = *same.unwrap_or(&all[all.len() - 1]);
            self.pick_row(row);
            return true;
        }
        let now = played(song, self.row).to_vec();
        if let Some(name) = fresh {
            if now.last() == Some(&name) && !played(&old.song, self.row).contains(&name) {
                self.block = Some(now.len() - 1);
            }
            self.pick_pattern(name);
        }
        if self.shown().is_none() {
            self.pattern = now.first().or(Some(&self.any_pattern())).cloned();
        }
        self.block = self.block.filter(|at| now.get(*at) == self.pattern.as_ref());
        self.note = self.note.filter(|n| self.shown().is_some_and(|p| p.notes.contains(n)));
        added
    }

    fn any_pattern(&self) -> String {
        let first = self.song.as_ref().and_then(|s| s.song.patterns.first());
        first.map(|p| p.name.clone()).unwrap_or_default()
    }

    /// The instrument whose notes the pattern's are: the picked row's if that
    /// plays it, or else the first that does.
    fn instrument(&self) -> usize {
        let (Some(open), Some(name)) = (&self.song, &self.pattern) else { return self.row.instrument };
        let plays = |row: &Row| played(&open.song, *row).contains(name);
        let row = Some(self.row).filter(plays).or_else(|| rows(&open.song).into_iter().find(plays));
        row.unwrap_or(self.row).instrument
    }

    /// How often the song plays the pattern shown.
    fn uses(&self) -> String {
        let (Some(open), Some(name)) = (&self.song, &self.pattern) else { return String::new() };
        match open.song.parts.iter().flat_map(|p| &p.patterns).filter(|p| *p == name).count() {
            0 => "Not played in this song yet".into(),
            1 => "Played once in this song".into(),
            n => format!("Played {n} times in this song"),
        }
    }

    /// Where in the pattern shown the song is at `beat`, if the row is playing
    /// it then.
    fn beat_in_pattern(&self, beat: f64) -> Option<f64> {
        let song = &self.song.as_ref()?.song;
        let blocks = blocks(song, played(song, self.row));
        let now = blocks.iter().find(|b| (b.start..b.start + b.length).contains(&beat))?;
        (Some(&now.pattern) == self.pattern.as_ref()).then_some(beat - now.start)
    }
}

/// Maps beats to x over the rows: the song fits the width, unless its beats
/// would be too narrow.
#[derive(Debug, Clone, Copy, PartialEq)]
struct RowsLayout {
    width: f64,
    beats: f64,
}

impl RowsLayout {
    fn beat_w(&self) -> f64 {
        ((self.width - PLUS_W) / self.beats.max(1.0)).max(MIN_BEAT)
    }

    fn least_width(beats: f64) -> f64 {
        beats * MIN_BEAT + PLUS_W
    }
}

/// What's under the pointer among the rows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum RowsHit {
    Block(Row, usize),
    Plus(Row),
    Row(Row),
}

fn rows_hit(song: &Song, layout: RowsLayout, x: f64, y: f64) -> Option<RowsHit> {
    let all = rows(song);
    let row = *all.get(((y - RULER_H) / ROW_H).floor() as usize).filter(|_| y >= RULER_H)?;
    let blocks = blocks(song, played(song, row));
    let beat = x / layout.beat_w();
    if let Some(at) = blocks.iter().position(|b| (b.start..b.start + b.length).contains(&beat)) {
        return Some(RowsHit::Block(row, at));
    }
    let end = blocks.last().map_or(0.0, |b| b.start + b.length) * layout.beat_w();
    Some(if (end..end + PLUS_W).contains(&x) { RowsHit::Plus(row) } else { RowsHit::Row(row) })
}

/// Where the pattern at `from` goes when it's dragged by `by` beats: past
/// those whose middles its own passes.
fn dropped_at(blocks: &[Block], from: usize, by: f64) -> usize {
    let middle = |b: &Block| b.start + b.length / 2.0;
    let Some(held) = blocks.get(from).map(|b| middle(b) + by) else { return from };
    blocks.iter().enumerate().filter(|(i, b)| *i != from && middle(b) < held).count()
}

/// Maps the pattern's beats and pitches to the grid, which is scrolled.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct GridLayout {
    width: f64,
    scroll: (f64, f64),
    beats: f64,
    step: f64,
}

impl GridLayout {
    fn beat_w(&self) -> f64 {
        ((self.width - KEYS_W - PAD_R) / self.beats.max(0.01)).max(MIN_STEP / self.step.max(0.01))
    }

    /// How wide and high all of it is.
    fn size(&self) -> (f64, f64) {
        (KEYS_W + self.beats * self.beat_w() + PAD_R, PITCHES as f64 * PITCH_H)
    }

    fn x_of(&self, beat: f64) -> f64 {
        KEYS_W + beat * self.beat_w() - self.scroll.0
    }

    fn beat_at(&self, x: f64) -> f64 {
        (x + self.scroll.0 - KEYS_W) / self.beat_w()
    }

    /// The top of a pitch's row: high ones come first.
    fn y_of(&self, note: Note) -> f64 {
        (PITCHES - 1 - note.0) as f64 * PITCH_H - self.scroll.1
    }

    fn note_at(&self, y: f64) -> Note {
        let row = ((y + self.scroll.1) / PITCH_H).floor().clamp(0.0, (PITCHES - 1) as f64);
        Note(PITCHES - 1 - row as u8)
    }
}

/// What's under the pointer in the grid.
#[derive(Debug, Clone, Copy, PartialEq)]
enum GridHit {
    /// The keys beside it.
    Key(Note),
    Note(SongNote),
    /// A note's end.
    End(SongNote),
    /// Nothing, in the pattern.
    Empty,
}

fn grid_hit(pattern: &Pattern, layout: &GridLayout, x: f64, y: f64) -> Option<GridHit> {
    let pitch = layout.note_at(y);
    if x < KEYS_W {
        return Some(GridHit::Key(pitch));
    }
    let end = |n: &SongNote| layout.x_of(n.at.as_f64() + n.length.as_f64());
    let mut here = pattern.notes.iter().rev().filter(|n| n.note == pitch);
    if let Some(note) = here.find(|n| (layout.x_of(n.at.as_f64())..end(n)).contains(&x)) {
        let edge = EDGE.min((end(note) - layout.x_of(note.at.as_f64())) / 3.0);
        return Some(if end(note) - x <= edge { GridHit::End(*note) } else { GridHit::Note(*note) });
    }
    (0.0..layout.beats).contains(&layout.beat_at(x)).then_some(GridHit::Empty)
}

/// What the held button does in the grid.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Held {
    /// A new note, from where it was pressed.
    Placing(SongNote),
    /// This note, taken at that beat and pitch.
    Moving(SongNote, f64, Note),
    /// This note's end.
    Stretching(SongNote),
}

impl Held {
    /// The note it's about, unless that's a new one.
    fn note(&self) -> Option<SongNote> {
        match *self {
            Held::Placing(_) => None,
            Held::Moving(note, ..) | Held::Stretching(note) => Some(note),
        }
    }

    /// Whether it can go on now that its pattern is `pattern`: with the note
    /// it's about there, or room for the new one.
    fn fits(&self, pattern: &Pattern) -> bool {
        let Held::Placing(new) = self else { return self.note().is_some_and(|n| pattern.notes.contains(&n)) };
        let covers = |n: &SongNote| {
            let start = n.at.as_f64();
            n.note == new.note && (start..start + n.length.as_f64()).contains(&new.at.as_f64())
        };
        new.at < pattern.length && !pattern.notes.iter().any(covers)
    }

    /// The note as the pointer at (`x`, `y`) has it.
    fn dragged(&self, pattern: &Pattern, layout: &GridLayout, step: Beats, x: f64, y: f64) -> SongNote {
        let steps = |beats: f64| (beats / step.as_f64()).clamp(-1e5, 1e5);
        match *self {
            Held::Placing(note) => {
                let count = steps(layout.beat_at(x) - note.at.as_f64()).floor() as i64 + 1;
                let length = Beats::ZERO.moved(count.max(1), step).unwrap_or(step);
                SongNote { length: length.min(room(pattern, &note)), ..note }
            }
            Held::Stretching(note) => {
                let end = note.at.as_f64() + note.length.as_f64();
                let count = steps(layout.beat_at(x) - end).round() as i64;
                let least = step.min(note.length);
                let length = note.length.moved(count, step).unwrap_or(least).max(least);
                SongNote { length: length.min(room(pattern, &note).max(note.length)), ..note }
            }
            Held::Moving(note, beat, pitch) => {
                let up = layout.note_at(y).0 as i32 - pitch.0 as i32;
                let to = Note((note.note.0 as i32 + up).clamp(0, PITCHES as i32 - 1) as u8);
                let mut count = steps(layout.beat_at(x) - beat).round() as i64;
                let at = loop {
                    let at = note.at.moved(count, step);
                    let fits = |at: &Beats| at.checked_add(note.length).is_some_and(|e| e <= pattern.length);
                    match at.filter(fits) {
                        Some(at) => break at,
                        None if count == 0 => break note.at,
                        None => count -= count.signum(),
                    }
                };
                SongNote { at, note: to, ..note }
            }
        }
    }
}

/// How long a note can be from where `note` starts: to the next of its pitch,
/// or the pattern's end.
fn room(pattern: &Pattern, note: &SongNote) -> Beats {
    let next = pattern.notes.iter().filter(|n| n.note == note.note && n.at > note.at).map(|n| n.at).min();
    next.unwrap_or(pattern.length).moved(-1, note.at).unwrap_or(pattern.length)
}

/// The step of the grid at `beat`, a new note's start.
fn step_at(beat: f64, step: Beats) -> Beats {
    Beats::ZERO.moved((beat / step.as_f64()).floor().clamp(0.0, 1e5) as i64, step).unwrap_or(Beats::ZERO)
}

/// What the draw functions read.
#[derive(Default)]
struct Drawn {
    view: View,
    step: usize,
    held: Option<Held>,
    /// Where the pointer has it, and how many beats the grid had when it was
    /// pressed: what was typed before may change that only now.
    pointer: (f64, f64),
    beats: f64,
    /// The held note as it's dragged. It stays once it's let go, until the
    /// model has it.
    dragged: Option<(Option<SongNote>, SongNote)>,
    /// A pattern held on its row, by its place there, where it was taken, and
    /// where it goes.
    block: Option<HeldBlock>,
    /// A + pressed after a row, there in the area. Its menu opens once it's let
    /// go, which would close it again.
    plus: Option<(Row, f64, f64)>,
    /// The song that's heard, which may be another one than the one shown.
    heard: Option<Playing>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct HeldBlock {
    from: usize,
    x: f64,
    to: usize,
}

impl Drawn {
    fn song(&self) -> Option<&Song> {
        self.view.song.as_ref().map(|s| &s.song)
    }

    fn step(&self) -> Beats {
        let (_, num, den) = STEPS[self.step];
        Beats::new(num, den).expect("they're above zero")
    }

    fn rows_layout(&self, width: f64) -> RowsLayout {
        RowsLayout { width, beats: self.song().map_or(0.0, Song::length) }
    }

    fn grid_layout(&self, width: f64, scroll: (f64, f64)) -> GridLayout {
        let beats = self.view.shown().map_or(0.0, |p| p.length.as_f64());
        GridLayout { width, scroll, beats, step: self.step().as_f64() }
    }

    /// The beat the song shown is at, while it's heard.
    fn beat(&self) -> Option<f64> {
        let open = self.view.song.as_ref()?;
        let heard = self.heard.filter(|heard| heard.id == open.id)?;
        heard.beat(heard.since.elapsed().as_secs_f64())
    }

    /// Shows `new` (`View::show`). What's held goes on if it still can: a field
    /// left by the press may commit only now.
    fn show(&mut self, new: Option<SongModel>, layout: GridLayout) -> bool {
        let before = self.view.shown().cloned();
        let old = self.view.song.clone();
        let added = self.view.show(new);
        self.dragged = self.dragged.filter(|_| self.held.is_some());
        let shown = self.view.shown();
        if shown != before.as_ref() {
            let same = |now: &Pattern| {
                let (Some(old), Some(new), Some(before)) = (&old, &self.view.song, &before) else {
                    return false;
                };
                let renamed = pattern(&new.song, &before.name).is_none()
                    && new.song.patterns.len() == old.song.patterns.len();
                old.id == new.id && (now.name == before.name || renamed)
            };
            let shown = shown.filter(|now| same(now));
            let kept = self.held.zip(shown).filter(|(held, now)| held.fits(now));
            let (x, y) = self.pointer;
            let layout = GridLayout { beats: self.beats, ..layout };
            let dragged =
                kept.map(|(held, now)| (held.note(), held.dragged(now, &layout, self.step(), x, y)));
            (self.held, self.dragged) = (kept.map(|(held, _)| held), dragged);
        }
        let order = |song: Option<&SongModel>| -> Vec<Vec<String>> {
            song.map(|s| s.song.parts.iter().map(|p| p.patterns.clone()).collect()).unwrap_or_default()
        };
        if order(self.view.song.as_ref()) != order(old.as_ref())
            && let Some(moved) = self.block.take()
        {
            self.view.keep_block(moved.to);
        }
        added
    }

    /// Lets go of the pattern held on its row. Where that moves it, if it does:
    /// then it's drawn there until the model has it so.
    fn drop_block(&mut self) -> Option<SongEdit> {
        let (row, held) = (self.view.row, self.block?);
        if self.song().is_some_and(|song| self.order(row) != played(song, row)) {
            return Some(SongEdit::Shift(row, held.from, held.to));
        }
        self.block = None;
        if held.from != held.to {
            // Past others of the same name.
            self.view.keep_block(held.to);
        }
        None
    }

    /// What `row` plays, as a drag shows it.
    fn order(&self, row: Row) -> Vec<String> {
        let mut names = self.song().map(|s| played(s, row).to_vec()).unwrap_or_default();
        if let Some(HeldBlock { from, to, .. }) = self.block.filter(|_| row == self.view.row)
            && from.max(to) < names.len()
        {
            let name = names.remove(from);
            names.insert(to, name);
        }
        names
    }
}

pub struct SongEditor {
    drawn: Rc<RefCell<Drawn>>,
    rows: gtk::DrawingArea,
    grid: gtk::DrawingArea,
    across: gtk::Adjustment,
    down: gtk::Adjustment,
    /// The pattern the grid was last scrolled to.
    scrolled: RefCell<Option<(SoundId, String)>>,
    input: relm4::Sender<SongMsg>,
    delete_key: DeleteKey,
    quiet: Rc<Cell<bool>>,
}

#[derive(Debug)]
pub enum SongMsg {
    /// The grid has another size.
    Resized,
    /// Shows this song, or nothing.
    Show(Option<Box<SongModel>>),
    /// This song starts to be heard, or whatever was is over.
    Heard(Option<Playing>),
    PickRow(Row),
    RowsPress {
        x: f64,
        y: f64,
    },
    RowsDrag {
        x: f64,
    },
    RowsRelease,
    RowsMenu {
        x: f64,
        y: f64,
        at: (f32, f32),
    },
    NamesMenu {
        row: Row,
        at: (f32, f32),
    },
    RemoveRow(Row),
    /// Delete, where the rows are.
    DeleteBlock,
    GridPress {
        x: f64,
        y: f64,
    },
    GridDrag {
        x: f64,
        y: f64,
    },
    GridRelease,
    /// Leave what's held where it was: Escape, or the press was taken away.
    CancelDrag,
    /// Delete, where the notes are.
    DeleteNote,
    PatternPicked(u32),
    StepPicked(u32),
    /// Changes the pattern shown.
    Pattern(PatternEdit),
    /// Changes the song shown.
    Edit(SongEdit),
    Ask(SongOutput),
}

#[derive(Debug, Clone, PartialEq)]
pub enum SongOutput {
    /// Change this song: another may be open by the time it's done.
    Edit(SoundId, SongEdit),
    /// Show this row's instrument in Properties.
    Inspect(Row),
    /// Play the song (`true`), or stop.
    Listen(bool),
    /// Play a note on the instrument at this place.
    Note(usize, Note),
    /// Back to the timeline.
    Close,
    /// Something is held, to drag: Escape is its (`SongMsg::CancelDrag`).
    Held(bool),
    /// Open the menu that adds a pattern to this row, or that of the pattern
    /// at a place on it, here in the window.
    Menu { row: Row, block: Option<usize>, at: (f32, f32) },
    /// Open an instrument's.
    RowMenu { row: Row, at: (f32, f32) },
}

struct NameRow {
    button: gtk::Button,
    name: gtk::Label,
    volume: gtk::Label,
}

pub struct SongWidgets {
    title: gtk::Label,
    tempo: gtk::SpinButton,
    names: gtk::Box,
    name_rows: Vec<(Row, NameRow)>,
    patterns: gtk::StringList,
    pattern: gtk::DropDown,
    pattern_name: ShownEntry,
    remove: gtk::Button,
    length: gtk::SpinButton,
    uses: gtk::Label,
}

/// Reports the primary button's press, drag, and release on `area`.
fn drag_on(
    area: &gtk::DrawingArea,
    sender: &ComponentSender<SongEditor>,
    press: fn(f64, f64) -> SongMsg,
    moved: fn(f64, f64) -> SongMsg,
    release: fn() -> SongMsg,
) {
    let drag = gtk::GestureDrag::new();
    let s = sender.clone();
    drag.connect_drag_begin(move |g, x, y| {
        if let Some(area) = g.widget() {
            commit_typing(&area);
            area.grab_focus();
        }
        s.input(press(x, y));
    });
    let s = sender.clone();
    drag.connect_drag_update(move |g, dx, dy| {
        if let Some((x, y)) = g.start_point() {
            s.input(moved(x + dx, y + dy));
        }
    });
    let s = sender.clone();
    drag.connect_drag_end(move |_, _, _| s.input(release()));
    let s = sender.clone();
    drag.connect_cancel(move |_, _| s.input(SongMsg::CancelDrag));
    area.add_controller(drag);
}

fn dim(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("dim-label");
    label
}

fn title(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("backstage-panel-title");
    label
}

fn bar() -> gtk::Box {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    bar.set_margin_start(8);
    bar.set_margin_end(8);
    bar.set_margin_top(4);
    bar.set_margin_bottom(4);
    bar
}

impl SimpleComponent for SongEditor {
    type Init = DeleteKey;
    type Input = SongMsg;
    type Output = SongOutput;
    type Root = gtk::Box;
    type Widgets = SongWidgets;

    fn init_root() -> Self::Root {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("backstage-panel");
        root
    }

    fn init(delete_key: DeleteKey, root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let drawn = Rc::new(RefCell::new(Drawn { step: FIRST_STEP, ..Drawn::default() }));
        let quiet: Rc<Cell<bool>> = Rc::default();
        let ask = |out: SongOutput| {
            let (s, q) = (sender.clone(), quiet.clone());
            move || {
                if !q.get() {
                    s.input(SongMsg::Ask(out.clone()))
                }
            }
        };

        // The song: listening to it, and its tempo.
        let top = bar();
        let name = gtk::Label::new(None);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        name.set_xalign(0.0);
        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        heading.append(&title("Song"));
        heading.append(&name);
        heading.set_width_request(NAMES_W - 8);
        let listen = gtk::Button::with_label("Listen");
        listen.set_tooltip_text(Some("Play the song from its start (Enter)"));
        let f = ask(SongOutput::Listen(true));
        listen.connect_clicked(move |_| f());
        let stop = gtk::Button::from_icon_name("media-playback-stop-symbolic");
        stop.set_tooltip_text(Some("Stop playing it (Enter)"));
        let f = ask(SongOutput::Listen(false));
        stop.connect_clicked(move |_| f());
        let tempo = spin(MIN_TEMPO as f64, MAX_TEMPO as f64, 1.0, TEMPO_DIGITS);
        tempo.set_hexpand(false);
        tempo.set_width_chars(5);
        tempo.set_tooltip_text(Some("Beats a minute"));
        let (s, q) = (sender.clone(), quiet.clone());
        tempo.connect_value_changed(move |t| {
            if !q.get() {
                s.input(SongMsg::Edit(SongEdit::Tempo(t.value())));
            }
        });
        let close = gtk::Button::with_label("Back to Timeline");
        close.set_hexpand(true);
        close.set_halign(gtk::Align::End);
        let f = ask(SongOutput::Close);
        close.connect_clicked(move |_| f());
        for w in [
            heading.upcast_ref::<gtk::Widget>(),
            listen.upcast_ref(),
            stop.upcast_ref(),
            dim("Tempo").upcast_ref(),
            tempo.upcast_ref(),
            close.upcast_ref(),
        ] {
            top.append(w);
        }

        // The instruments and what they play share a scroller.
        let names = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let instruments = dim("Instruments");
        instruments.set_xalign(0.0);
        instruments.set_margin_start(10);
        instruments.set_height_request(RULER_H as i32);
        names.append(&instruments);
        let add = gtk::Button::with_label("Add Instrument");
        add.add_css_class("flat");
        add.add_css_class("backstage-song-row");
        add.set_halign(gtk::Align::Start);
        let s = sender.clone();
        add.connect_clicked(move |_| s.input(SongMsg::Edit(SongEdit::AddInstrument)));
        let left = gtk::Box::new(gtk::Orientation::Vertical, 0);
        left.set_width_request(NAMES_W);
        // Its names take what room there is, but only in it.
        left.set_hexpand(false);
        left.append(&names);
        left.append(&add);
        let area = |tip: Option<&str>| {
            let area = gtk::DrawingArea::new();
            area.set_focusable(true);
            area.set_hexpand(true);
            area.set_tooltip_text(tip);
            area
        };
        let rows_area = area(None);
        let d = drawn.clone();
        rows_area.set_draw_func(move |area, cr, w, h| {
            let _ = draw_rows(cr, &d.borrow(), theme_palette(area), w as f64, h as f64);
        });
        drag_on(
            &rows_area,
            &sender,
            |x, y| SongMsg::RowsPress { x, y },
            |x, _| SongMsg::RowsDrag { x },
            || SongMsg::RowsRelease,
        );
        let (a, s) = (rows_area.clone(), sender.clone());
        context_menu::on_right_click(&rows_area, move |x, y| {
            // The menu gives it back, and Delete is for what was pressed.
            commit_typing(&a);
            a.grab_focus();
            s.input(SongMsg::RowsMenu { x, y, at: context_menu::in_window(&a, x, y) });
        });
        let s = sender.clone();
        delete_key.connect(
            &rows_area,
            || true,
            move |repeat, _| {
                if !repeat {
                    s.input(SongMsg::DeleteBlock);
                }
            },
        );
        let sideways = gtk::ScrolledWindow::new();
        sideways.set_vscrollbar_policy(gtk::PolicyType::Never);
        sideways.set_child(Some(&rows_area));
        let both = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        both.append(&left);
        both.append(&sideways);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_propagate_natural_height(true);
        scroller.set_min_content_height((RULER_H + ROW_H * 2.0) as i32);
        scroller.set_max_content_height((RULER_H + ROW_H * 7.0) as i32);
        scroller.set_child(Some(&both));

        // The pattern whose notes show.
        let middle = bar();
        let patterns = gtk::StringList::new(&[]);
        let pattern = gtk::DropDown::new(Some(patterns.clone()), None::<gtk::Expression>);
        pattern.set_width_request(150);
        pattern.set_tooltip_text(Some("The pattern whose notes show below"));
        let (s, q) = (sender.clone(), quiet.clone());
        pattern.connect_selected_notify(move |d| {
            if !q.get() {
                s.input(SongMsg::PatternPicked(d.selected()));
            }
        });
        let (menu, pattern_name, remove) = pattern_menu(&sender);
        let length = spin(0.25, MAX_LENGTH, 1.0, LENGTH_DIGITS);
        length.set_hexpand(false);
        length.set_width_chars(5);
        length.set_tooltip_text(Some("How many beats the pattern lasts"));
        let (s, q) = (sender.clone(), quiet.clone());
        length.connect_value_changed(move |l| {
            if !q.get() {
                s.input(SongMsg::Pattern(PatternEdit::Length(l.value())));
            }
        });
        let step = gtk::DropDown::from_strings(&STEPS.map(|(name, ..)| name));
        step.set_selected(FIRST_STEP as u32);
        step.set_tooltip_text(Some("What notes snap to"));
        let s = sender.clone();
        step.connect_selected_notify(move |d| s.input(SongMsg::StepPicked(d.selected())));
        let uses = dim("");
        for w in [
            title("Pattern").upcast_ref::<gtk::Widget>(),
            pattern.upcast_ref(),
            menu.upcast_ref(),
            dim("Beats").upcast_ref(),
            length.upcast_ref(),
            dim("Step").upcast_ref(),
            step.upcast_ref(),
            uses.upcast_ref(),
        ] {
            middle.append(w);
        }

        // Its notes. The area is only as big as what shows of the grid, and
        // is drawn anew for each scroll.
        let grid = area(None);
        grid.set_vexpand(true);
        grid.set_content_height(100);
        let across = gtk::Adjustment::new(0.0, 0.0, 0.0, 20.0, 100.0, 0.0);
        let down = gtk::Adjustment::new(0.0, 0.0, 0.0, PITCH_H, PITCH_H * 8.0, 0.0);
        let (d, a, b) = (drawn.clone(), across.clone(), down.clone());
        grid.set_draw_func(move |area, cr, w, h| {
            let drawn = d.borrow();
            let layout = drawn.grid_layout(w as f64, (a.value(), b.value()));
            let _ = draw_grid(cr, &drawn, &layout, theme_palette(area), h as f64);
        });
        drag_on(
            &grid,
            &sender,
            |x, y| SongMsg::GridPress { x, y },
            |x, y| SongMsg::GridDrag { x, y },
            || SongMsg::GridRelease,
        );
        let s = sender.clone();
        delete_key.connect(
            &grid,
            || true,
            move |repeat, _| {
                if !repeat {
                    s.input(SongMsg::DeleteNote);
                }
            },
        );
        for adjustment in [&across, &down] {
            let g = grid.clone();
            adjustment.connect_value_changed(move |_| g.queue_draw());
        }
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let (a, b) = (across.clone(), down.clone());
        wheel.connect_scroll(move |c, dx, dy| {
            let notches = c.unit() == gtk::gdk::ScrollUnit::Wheel;
            let scale = if notches { PITCH_H * 3.0 } else { 1.0 };
            let shift = c.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK);
            let (dx, dy) = if shift { (dx + dy, 0.0) } else { (dx, dy) };
            a.set_value(a.value() + dx * scale);
            b.set_value(b.value() + dy * scale);
            glib::Propagation::Stop
        });
        grid.add_controller(wheel);
        // A note's end shows that it can be dragged.
        let motion = gtk::EventControllerMotion::new();
        let (d, a, b, g) = (drawn.clone(), across.clone(), down.clone(), grid.clone());
        motion.connect_motion(move |_, x, y| {
            let drawn = d.borrow();
            if drawn.held.is_some() {
                return;
            }
            let layout = drawn.grid_layout(g.width() as f64, (a.value(), b.value()));
            let hit = drawn.view.shown().and_then(|p| grid_hit(p, &layout, x, y));
            g.set_cursor_from_name(matches!(hit, Some(GridHit::End(_))).then_some("ew-resize"));
        });
        grid.add_controller(motion);
        let hint =
            dim("Click to place a note.\nDrag to lengthen it.\nDrag a note to move it.\nDelete removes it.");
        hint.set_xalign(0.0);
        hint.set_yalign(0.0);
        hint.set_margin_start(12);
        hint.set_margin_top(10);
        hint.set_width_request(NAMES_W - 12 - KEYS_W as i32);
        let table = gtk::Grid::new();
        table.attach(&hint, 0, 0, 1, 2);
        table.attach(&grid, 1, 0, 1, 1);
        table.attach(&gtk::Scrollbar::new(gtk::Orientation::Vertical, Some(&down)), 2, 0, 1, 1);
        let bottom = gtk::Scrollbar::new(gtk::Orientation::Horizontal, Some(&across));
        across.connect_changed({
            let bottom = bottom.clone();
            move |a| bottom.set_visible(a.upper() > a.page_size())
        });
        bottom.set_visible(false);
        table.attach(&bottom, 1, 1, 1, 1);
        // The rest may be tight when the window is low: the hint goes first.
        let holder = gtk::ScrolledWindow::new();
        holder.set_policy(gtk::PolicyType::Never, gtk::PolicyType::External);
        holder.set_min_content_height(90);
        holder.set_vexpand(true);
        holder.set_child(Some(&table));

        root.append(&top);
        root.append(&scroller);
        root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        root.append(&middle);
        root.append(&holder);

        let model = SongEditor {
            drawn,
            rows: rows_area,
            grid: grid.clone(),
            across,
            down,
            scrolled: RefCell::default(),
            input: sender.input_sender().clone(),
            delete_key,
            quiet,
        };
        // The scrollbars follow the size.
        let (d, a, b) = (model.drawn.clone(), model.across.clone(), model.down.clone());
        let s = sender.clone();
        grid.connect_resize(move |_, w, h| {
            fit_scroll(&d.borrow(), &a, &b, w as f64, h as f64);
            s.input(SongMsg::Resized);
        });
        let widgets = SongWidgets {
            title: name,
            tempo,
            names,
            name_rows: Vec::new(),
            patterns,
            pattern,
            pattern_name,
            remove,
            length,
            uses,
        };
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: SongMsg, sender: ComponentSender<Self>) {
        let output = |out| {
            let _ = sender.output(out);
        };
        let grid_layout =
            |d: &Drawn| d.grid_layout(self.grid.width() as f64, (self.across.value(), self.down.value()));
        let mut drawn = self.drawn.borrow_mut();
        let open = drawn.view.song.as_ref().map(|song| song.id);
        let edit = |edit| {
            if let Some(id) = open {
                output(SongOutput::Edit(id, edit));
            }
        };
        match msg {
            SongMsg::Show(song) => {
                let held = drawn.held.is_some() || drawn.block.is_some();
                let layout = grid_layout(&drawn);
                let added = drawn.show(song.map(|s| *s), layout);
                if held && drawn.held.is_none() && drawn.block.is_none() {
                    output(SongOutput::Held(false));
                }
                if added {
                    output(SongOutput::Inspect(drawn.view.row));
                }
            }
            SongMsg::Resized => {} // the view is refreshed, which scrolls it
            SongMsg::Heard(song) => {
                // It goes on until nothing is heard.
                if std::mem::replace(&mut drawn.heard, song).is_none() && song.is_some() {
                    self.follow();
                }
            }
            SongMsg::PickRow(row) => {
                drawn.view.pick_row(row);
                output(SongOutput::Inspect(row));
            }
            SongMsg::RowsPress { x, y } => {
                // The last one moved may not have come back from the stage.
                drawn.block = None;
                let layout = drawn.rows_layout(self.rows.width() as f64);
                let Some(hit) = drawn.song().and_then(|s| rows_hit(s, layout, x, y)) else { return };
                let (RowsHit::Block(row, _) | RowsHit::Plus(row) | RowsHit::Row(row)) = hit;
                drawn.view.pick_row(row);
                output(SongOutput::Inspect(row));
                match hit {
                    RowsHit::Block(_, at) => {
                        drawn.view.pick_block(at);
                        drawn.block = Some(HeldBlock { from: at, x, to: at });
                        output(SongOutput::Held(true));
                    }
                    RowsHit::Plus(_) => drawn.plus = Some((row, x, y)),
                    RowsHit::Row(_) => {}
                }
            }
            SongMsg::RowsDrag { x } => {
                let layout = drawn.rows_layout(self.rows.width() as f64);
                let Some(held) = drawn.block else { return };
                let to = drawn.song().filter(|_| (x - held.x).abs() >= DRAG_START).map(|song| {
                    let blocks = blocks(song, played(song, drawn.view.row));
                    dropped_at(&blocks, held.from, (x - held.x) / layout.beat_w())
                });
                drawn.block = Some(HeldBlock { to: to.unwrap_or(held.from), ..held });
            }
            SongMsg::RowsRelease => {
                if let Some((row, x, y)) = drawn.plus.take() {
                    let at = context_menu::in_window(&self.rows, x, y);
                    output(SongOutput::Menu { row, block: None, at });
                }
                if drawn.block.is_none() {
                    return;
                }
                output(SongOutput::Held(false));
                if let Some(shift) = drawn.drop_block() {
                    edit(shift);
                }
            }
            SongMsg::RowsMenu { x, y, at } => {
                let layout = drawn.rows_layout(self.rows.width() as f64);
                let hit = drawn.song().and_then(|s| rows_hit(s, layout, x, y));
                let (row, block) = match hit {
                    Some(RowsHit::Block(row, at)) => (row, Some(at)),
                    Some(RowsHit::Plus(row) | RowsHit::Row(row)) => (row, None),
                    None => return,
                };
                drawn.view.pick_row(row);
                if let Some(at) = block {
                    drawn.view.pick_block(at);
                }
                output(SongOutput::Inspect(row));
                output(SongOutput::Menu { row, block, at });
            }
            SongMsg::NamesMenu { row, at } => {
                drawn.view.pick_row(row);
                output(SongOutput::Inspect(row));
                output(SongOutput::RowMenu { row, at });
            }
            SongMsg::RemoveRow(row) => edit(SongEdit::RemoveRow(row)),
            SongMsg::DeleteBlock => {
                if let Some(at) = drawn.view.block {
                    edit(SongEdit::Unplay(drawn.view.row, at));
                }
            }
            SongMsg::GridPress { x, y } => {
                let layout = grid_layout(&drawn);
                let step = drawn.step();
                let instrument = drawn.view.instrument();
                let Some(pattern) = drawn.view.shown() else { return };
                let pitch = layout.note_at(y);
                let held = match grid_hit(pattern, &layout, x, y) {
                    None => return,
                    Some(GridHit::Key(note)) => return output(SongOutput::Note(instrument, note)),
                    Some(GridHit::Note(note)) => Held::Moving(note, layout.beat_at(x), pitch),
                    Some(GridHit::End(note)) => Held::Stretching(note),
                    Some(GridHit::Empty) => {
                        let at = step_at(layout.beat_at(x), step);
                        Held::Placing(SongNote { at, length: step, note: pitch, velocity: 1.0 })
                    }
                };
                let now = held.dragged(pattern, &layout, step, x, y);
                let old = held.note();
                (drawn.held, drawn.dragged) = (Some(held), Some((old, now)));
                (drawn.pointer, drawn.beats) = ((x, y), layout.beats);
                drawn.view.note = old;
                output(SongOutput::Held(true));
                output(SongOutput::Note(instrument, pitch));
            }
            SongMsg::GridDrag { x, y } => {
                drawn.pointer = (x, y);
                let layout = GridLayout { beats: drawn.beats, ..grid_layout(&drawn) };
                let step = drawn.step();
                let now =
                    drawn.held.and_then(|held| Some(held.dragged(drawn.view.shown()?, &layout, step, x, y)));
                if let (Some(now), Some((_, shown))) = (now, &mut drawn.dragged) {
                    *shown = now;
                }
            }
            SongMsg::GridRelease => {
                if drawn.held.take().is_none() {
                    return;
                }
                output(SongOutput::Held(false));
                let (Some((old, now)), Some(name)) = (drawn.dragged, drawn.view.pattern.clone()) else {
                    return;
                };
                if old == Some(now) {
                    drawn.dragged = None;
                    return;
                }
                let change = match old {
                    None => PatternEdit::AddNote(now),
                    Some(old) => PatternEdit::Note(old, Some(now)),
                };
                if old.is_some_and(|old| old.note != now.note) {
                    output(SongOutput::Note(drawn.view.instrument(), now.note));
                }
                // Picked once the model has it.
                drawn.view.note = Some(now);
                edit(SongEdit::Pattern(name, change));
            }
            SongMsg::CancelDrag => {
                if drawn.held.take().is_some() || drawn.block.is_some() {
                    output(SongOutput::Held(false));
                }
                (drawn.block, drawn.dragged, drawn.plus) = (None, None, None);
            }
            SongMsg::DeleteNote => {
                if let (Some(note), Some(name)) = (drawn.view.note, drawn.view.pattern.clone())
                    && drawn.held.is_none()
                {
                    edit(SongEdit::Pattern(name, PatternEdit::Note(note, None)));
                }
            }
            SongMsg::PatternPicked(i) => {
                let name = drawn.song().and_then(|s| s.patterns.get(i as usize)).map(|p| p.name.clone());
                if let Some(name) = name.filter(|name| drawn.view.pattern.as_ref() != Some(name)) {
                    drawn.view.block = None;
                    drawn.view.pick_pattern(name);
                }
            }
            SongMsg::StepPicked(i) => drawn.step = (i as usize).min(STEPS.len() - 1),
            SongMsg::Pattern(change) => {
                if let Some(name) = drawn.view.pattern.clone() {
                    edit(SongEdit::Pattern(name, change));
                }
            }
            SongMsg::Edit(change) => edit(change),
            SongMsg::Ask(out) => output(out),
        }
    }

    fn update_view(&self, w: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        self.quiet.set(true);
        {
            let drawn = self.drawn.borrow();
            if let Some(open) = &drawn.view.song {
                w.title.set_label(&open.name);
                show_number(&w.tempo, open.song.tempo as f64);
                self.show_names(w, &open.song, drawn.view.row);
                let names: Vec<_> = open.song.patterns.iter().map(|p| p.name.clone()).collect();
                show_choices(&w.patterns, &names);
                let at = names.iter().position(|name| Some(name) == drawn.view.pattern.as_ref());
                w.pattern.set_selected(at.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
                if let Some(pattern) = drawn.view.shown() {
                    w.pattern_name.show(format!("{} {}", open.id, pattern.name), &pattern.name);
                    show_number(&w.length, pattern.length.as_f64());
                    let unused = open.song.parts.iter().all(|p| !p.patterns.contains(&pattern.name));
                    w.remove.set_sensitive(unused);
                }
                w.uses.set_label(&drawn.view.uses());
                let all = rows(&open.song).len() as f64;
                self.rows.set_content_height((RULER_H + all * ROW_H) as i32);
                self.rows.set_content_width(RowsLayout::least_width(open.song.length()) as i32);
            }
        }
        self.fit();
        self.quiet.set(false);
        self.rows.queue_draw();
        self.grid.queue_draw();
    }
}

impl SongEditor {
    /// The instruments' names, volumes, and which is picked.
    fn show_names(&self, w: &mut SongWidgets, song: &Song, picked: Row) {
        let all = rows(song);
        if !w.name_rows.iter().map(|(row, _)| row).eq(&all) {
            for (_, row) in w.name_rows.drain(..) {
                w.names.remove(&row.button);
            }
            w.name_rows = all.iter().map(|&row| (row, self.name_row(row))).collect();
            for (_, row) in &w.name_rows {
                w.names.append(&row.button);
            }
        }
        for (row, widgets) in &w.name_rows {
            let (r, g, b) = COLORS[row.instrument % COLORS.len()];
            let name = glib::markup_escape_text(&song.instruments[row.instrument].name);
            widgets.name.set_markup(&format!("<span foreground=\"#{r:02x}{g:02x}{b:02x}\">⬤</span>  {name}"));
            let volume = row.part.map(|part| format!("{:.2}", song.parts[part].volume));
            widgets.volume.set_label(&volume.unwrap_or_default());
            if *row == picked {
                widgets.button.add_css_class("backstage-song-picked");
            } else {
                widgets.button.remove_css_class("backstage-song-picked");
            }
        }
    }

    fn name_row(&self, row: Row) -> NameRow {
        let button = gtk::Button::new();
        button.add_css_class("flat");
        button.add_css_class("backstage-song-row");
        button.set_height_request(ROW_H as i32);
        button.set_tooltip_text(Some("Click to edit in Properties; Delete removes it"));
        let name = gtk::Label::new(None);
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let volume = dim("");
        let line = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        line.append(&name);
        line.append(&volume);
        button.set_child(Some(&line));
        let s = self.input.clone();
        button.connect_clicked(move |b| {
            commit_typing(b);
            s.emit(SongMsg::PickRow(row));
        });
        let (b, s) = (button.clone(), self.input.clone());
        context_menu::on_right_click(&button, move |x, y| {
            commit_typing(&b);
            b.grab_focus();
            s.emit(SongMsg::NamesMenu { row, at: context_menu::in_window(&b, x, y) });
        });
        let s = self.input.clone();
        self.delete_key.connect(
            &button,
            || true,
            move |repeat, _| {
                if !repeat {
                    s.emit(SongMsg::RemoveRow(row));
                }
            },
        );
        NameRow { button, name, volume }
    }

    /// Fits the scrollbars, and scrolls to the notes of a pattern that wasn't
    /// shown before.
    fn fit(&self) {
        let drawn = self.drawn.borrow();
        let (width, height) = (self.grid.width() as f64, self.grid.height() as f64);
        fit_scroll(&drawn, &self.across, &self.down, width, height);
        let shown = drawn.view.song.as_ref().map(|s| s.id).zip(drawn.view.pattern.clone());
        // Not laid out yet: the resize that's coming shows it again.
        if height > 0.0 && *self.scrolled.borrow() != shown {
            let pitches = drawn.view.shown().into_iter().flat_map(|p| &p.notes).map(|n| n.note);
            let (low, high) = (pitches.clone().min(), pitches.max());
            let middle = low.zip(high).map_or(60.0, |(l, h)| (l.0 as f64 + h.0 as f64) / 2.0);
            self.down.set_value((PITCHES as f64 - 0.5 - middle) * PITCH_H - height / 2.0);
            self.across.set_value(0.0);
            self.scrolled.replace(shown);
        }
    }

    /// Redraws while a song is heard.
    fn follow(&self) {
        let (drawn, rows) = (self.drawn.clone(), self.rows.clone());
        self.grid.add_tick_callback(move |grid, _| {
            grid.queue_draw();
            rows.queue_draw();
            if drawn.borrow().heard.is_some() {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }
}

fn fit_scroll(drawn: &Drawn, across: &gtk::Adjustment, down: &gtk::Adjustment, width: f64, height: f64) {
    let (w, h) = drawn.grid_layout(width, (0.0, 0.0)).size();
    for (adjustment, all, page) in [(across, w, width), (down, h, height)] {
        let value = adjustment.value().clamp(0.0, (all - page).max(0.0));
        let (step, by) = (adjustment.step_increment(), page * 0.8);
        adjustment.configure(value, 0.0, all.max(page), step, by, page);
    }
}

/// The menu beside the pattern's name: renames, adds, copies, and deletes.
fn pattern_menu(sender: &ComponentSender<SongEditor>) -> (gtk::MenuButton, ShownEntry, gtk::Button) {
    let popover = gtk::Popover::new();
    let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let name = gtk::Entry::new();
    name.set_tooltip_text(Some("The pattern's name"));
    let (e, s) = (name.clone(), sender.clone());
    commit_on_leave(&name, move || s.input(SongMsg::Pattern(PatternEdit::Rename(e.text().into()))));
    list.append(&name);
    let button = |label: &str, tip: &str, edit: PatternEdit| {
        let button = gtk::Button::with_label(label);
        button.add_css_class("flat");
        button.set_tooltip_text(Some(tip));
        let (s, p) = (sender.clone(), popover.clone());
        button.connect_clicked(move |_| {
            p.popdown();
            s.input(SongMsg::Pattern(edit.clone()));
        });
        list.append(&button);
        button
    };
    button("Make a Copy", "Another pattern with the same notes, to change", PatternEdit::Copy);
    let remove = button("Delete Pattern", "Only one that nothing plays", PatternEdit::Remove);
    popover.set_child(Some(&list));
    // Enter in the name leaves the focus here, not on the stage behind.
    popover.set_focusable(true);
    popover.connect_closed(|popover| {
        // GTK gives it to the button first.
        let popover = popover.clone();
        glib::idle_add_local_once(move || {
            let _ = popover.activate_action(crate::app::FOCUS_STAGE, None);
        });
    });
    let menu = gtk::MenuButton::new();
    menu.set_icon_name("view-more-symbolic");
    menu.set_tooltip_text(Some("Rename, copy, or delete the pattern"));
    menu.set_popover(Some(&popover));
    (menu, name.into(), remove)
}

const PLAYHEAD: Rgb = (0.88, 0.11, 0.14);
const PICKED: Rgb = (0.21, 0.52, 0.89);

fn rounded(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::{FRAC_PI_2, PI};
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, PI);
    cr.arc(x + r, y + r, r, PI, PI + FRAC_PI_2);
    cr.close_path();
}

/// The rows: beat numbers, each instrument's patterns, a + after them, and
/// the playhead.
fn draw_rows(
    cr: &gtk::cairo::Context,
    drawn: &Drawn,
    pal: &Palette,
    width: f64,
    height: f64,
) -> Result<(), gtk::cairo::Error> {
    rgb(cr, pal.background);
    cr.paint()?;
    let Some(song) = drawn.song() else { return Ok(()) };
    let layout = drawn.rows_layout(width);
    let beat_w = layout.beat_w();
    cr.set_font_size(11.0);
    cr.set_line_width(1.0);
    let every = [4.0, 8.0, 16.0, 32.0, 64.0].into_iter().find(|n| n * beat_w >= 30.0).unwrap_or(128.0);
    let mut beat = 0.0;
    while beat < layout.beats {
        rgb(cr, pal.label);
        cr.move_to(beat * beat_w + 3.0, RULER_H - 6.0);
        cr.show_text(&format!("{}", beat + 1.0))?;
        rgb(cr, pal.minor_tick);
        cr.move_to((beat * beat_w).floor() + 0.5, RULER_H);
        cr.line_to((beat * beat_w).floor() + 0.5, height);
        cr.stroke()?;
        beat += every;
    }
    for (i, row) in rows(song).into_iter().enumerate() {
        let top = RULER_H + i as f64 * ROW_H;
        rgb(cr, pal.separator);
        cr.move_to(0.0, top + ROW_H - 0.5);
        cr.line_to(width, top + ROW_H - 0.5);
        cr.stroke()?;
        let blocks = blocks(song, &drawn.order(row));
        let picked =
            if row == drawn.view.row { drawn.block.map(|b| b.to).or(drawn.view.block) } else { None };
        for (at, block) in blocks.iter().enumerate() {
            let (x, w) = (block.start * beat_w + 1.0, block.length * beat_w - 2.0);
            let (r, g, b) = color(row.instrument);
            let on = picked == Some(at);
            cr.set_source_rgba(r, g, b, if on { 1.0 } else { 0.82 });
            rounded(cr, x, top + 2.0, w, ROW_H - 5.0, 4.0);
            cr.fill()?;
            cr.save()?;
            rounded(cr, x, top + 2.0, w, ROW_H - 5.0, 4.0);
            cr.clip();
            if let Some(pattern) = pattern(song, &block.pattern) {
                draw_small_notes(cr, pattern, (x, top + 5.0), beat_w)?;
            }
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.move_to(x + 6.0, top + 16.0);
            cr.show_text(&block.pattern)?;
            cr.restore()?;
            if on {
                rgb(cr, PICKED);
                cr.set_line_width(2.0);
                rounded(cr, x, top + 2.0, w, ROW_H - 5.0, 4.0);
                cr.stroke()?;
                cr.set_line_width(1.0);
            }
        }
        let end = blocks.last().map_or(0.0, |b| b.start + b.length) * beat_w;
        let (x, y) = ((end + PLUS_W / 2.0).floor() + 0.5, (top + ROW_H / 2.0).floor() - 0.5);
        rgb(cr, pal.label);
        cr.set_line_width(1.5);
        cr.move_to(x - 5.0, y);
        cr.line_to(x + 5.0, y);
        cr.move_to(x, y - 5.0);
        cr.line_to(x, y + 5.0);
        cr.stroke()?;
        cr.set_line_width(1.0);
    }
    if let Some(beat) = drawn.beat() {
        rgb(cr, PLAYHEAD);
        cr.rectangle((beat * beat_w).floor(), 0.0, 2.0, height);
        cr.fill()?;
    }
    Ok(())
}

/// A pattern's notes in its block: their shape, not to be read.
fn draw_small_notes(
    cr: &gtk::cairo::Context,
    pattern: &Pattern,
    (x, y): (f64, f64),
    beat_w: f64,
) -> Result<(), gtk::cairo::Error> {
    let pitches = pattern.notes.iter().map(|n| n.note.0 as f64);
    let (low, high) = pitches.fold((127.0, 0.0), |(l, h), p| (p.min(l), p.max(h)));
    cr.set_source_rgba(1.0, 1.0, 1.0, 0.45);
    for n in &pattern.notes {
        let down = (high - n.note.0 as f64) / (high - low).max(1.0) * 12.0;
        let w = (n.length.as_f64() * beat_w - 1.0).max(1.0);
        cr.rectangle(x + n.at.as_f64() * beat_w, y + down, w, 2.5);
    }
    cr.fill()
}

/// The grid: the keys, a row for each pitch, the steps, the notes, and the
/// playhead.
fn draw_grid(
    cr: &gtk::cairo::Context,
    drawn: &Drawn,
    layout: &GridLayout,
    pal: &Palette,
    height: f64,
) -> Result<(), gtk::cairo::Error> {
    rgb(cr, pal.name_column);
    cr.paint()?;
    let Some(pattern) = drawn.view.shown() else { return Ok(()) };
    let sharp = |n: Note| matches!(n.0 % 12, 1 | 3 | 6 | 8 | 10);
    let (top, bottom) = (layout.note_at(0.0).0, layout.note_at(height).0);
    let end = layout.x_of(layout.beats);
    cr.set_line_width(1.0);

    // Under the keys, which cover what's scrolled away.
    cr.save()?;
    cr.rectangle(KEYS_W, 0.0, (layout.width - KEYS_W).max(0.0), height);
    cr.clip();
    for note in (bottom..=top).map(Note) {
        let y = layout.y_of(note);
        if !sharp(note) {
            rgb(cr, pal.background);
            cr.rectangle(KEYS_W, y, end - KEYS_W, PITCH_H);
            cr.fill()?;
        }
        rgb(cr, if note.0 % 12 == 0 { pal.major_tick } else { pal.minor_tick });
        cr.move_to(KEYS_W, y + PITCH_H - 0.5);
        cr.line_to(end, y + PITCH_H - 0.5);
        cr.stroke()?;
    }
    let steps = (layout.beats / layout.step + 1e-6).floor() as i64;
    let per_beat = (1.0 / layout.step).round() as i64;
    for i in 0..=steps {
        let x = layout.x_of(i as f64 * layout.step).floor() + 0.5;
        rgb(cr, if i % per_beat == 0 { pal.major_tick } else { pal.minor_tick });
        cr.set_line_width(if i % (per_beat * 4) == 0 { 2.0 } else { 1.0 });
        cr.move_to(x, 0.0);
        cr.line_to(x, height);
        cr.stroke()?;
    }
    let hidden = drawn.dragged.and_then(|(old, _)| old);
    let moving = drawn.dragged.map(|(_, now)| now);
    let still = pattern.notes.iter().filter(|n| Some(**n) != hidden).copied();
    for note in still.chain(moving) {
        let x = layout.x_of(note.at.as_f64()) + 1.0;
        let w = (note.length.as_f64() * layout.beat_w() - 2.0).max(2.0);
        let y = layout.y_of(note.note);
        rgb(cr, color(drawn.view.instrument()));
        rounded(cr, x, y + 0.5, w, PITCH_H - 2.0, 3.0);
        cr.fill()?;
        if Some(note) == moving || (moving.is_none() && Some(note) == drawn.view.note) {
            rgb(cr, PICKED);
            cr.set_line_width(2.0);
            rounded(cr, x, y + 0.5, w, PITCH_H - 2.0, 3.0);
            cr.stroke()?;
        }
    }
    if let Some(beat) = drawn.beat().and_then(|beat| drawn.view.beat_in_pattern(beat)) {
        rgb(cr, PLAYHEAD);
        cr.rectangle(layout.x_of(beat).floor(), 0.0, 2.0, height);
        cr.fill()?;
    }
    cr.restore()?;

    cr.set_font_size(9.5);
    for note in (bottom..=top).map(Note) {
        let y = layout.y_of(note);
        let (key, ink) = if sharp(note) { (0.2, 0.85) } else { (0.98, 0.35) };
        cr.set_source_rgb(key, key, key);
        cr.rectangle(0.0, y, KEYS_W - 1.0, PITCH_H - 1.0);
        cr.fill()?;
        cr.set_source_rgb(ink, ink, ink);
        let name = note.to_string();
        let w = cr.text_extents(&name)?.x_advance();
        cr.move_to(KEYS_W - 6.0 - w, y + PITCH_H - 3.5);
        cr.show_text(&name)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::songs::{add_song, song, song_edit};
    use backstage_core::{Project, sample};
    use backstage_edit::Entry;

    const SONG: SoundId = SoundId::from_raw(1);
    const LEAD: Row = Row { instrument: 0, part: Some(0) };
    const SECOND: Row = Row { instrument: 1, part: Some(1) };

    fn b(num: i64, den: i64) -> Beats {
        Beats::new(num, den).unwrap()
    }

    fn note(at: Beats, length: Beats, note: u8) -> SongNote {
        SongNote { at, length, note: Note(note), velocity: 1.0 }
    }

    fn apply(project: &mut Project, entry: Entry) {
        let Entry::Do(command) = entry else { panic!("{entry:?}") };
        command.apply(project).unwrap();
    }

    fn edit(project: &mut Project, edit: SongEdit) {
        let entry = song_edit(project, SONG, edit).unwrap().unwrap();
        apply(project, entry);
    }

    fn model(project: &Project) -> Option<SongModel> {
        Some(SongModel { id: SONG, name: "song".into(), song: song(project, SONG)?.clone(), speed: 1.0 })
    }

    /// A lead that plays "lead 1", "lead 2" (8 beats), and "lead 1".
    fn with_song() -> Project {
        let mut p = sample::bounce();
        let add = add_song(&p, SONG);
        apply(&mut p, add);
        edit(&mut p, SongEdit::PlayNew(LEAD));
        edit(&mut p, SongEdit::Pattern("lead 2".into(), PatternEdit::Length(8.0)));
        edit(&mut p, SongEdit::Play(LEAD, "lead 1".into()));
        p
    }

    #[test]
    fn whats_added_is_picked_and_whats_gone_isnt() {
        let mut p = with_song();
        let mut view = View::default();
        view.show(model(&p));
        assert_eq!((view.row, view.block, view.pattern.as_deref()), (LEAD, Some(0), Some("lead 1")));
        assert_eq!(view.uses(), "Played 2 times in this song");

        edit(&mut p, SongEdit::PlayNew(LEAD));
        assert!(!view.show(model(&p)));
        assert_eq!((view.block, view.pattern.as_deref()), (Some(3), Some("lead 3")));
        edit(&mut p, SongEdit::Pattern("lead 3".into(), PatternEdit::Rename("end".into())));
        view.show(model(&p));
        assert_eq!((view.block, view.pattern.as_deref()), (Some(3), Some("end")), "still the one");
        edit(&mut p, SongEdit::Pattern("end".into(), PatternEdit::Copy));
        view.show(model(&p));
        assert_eq!((view.block, view.pattern.as_deref()), (None, Some("end 2")));
        assert_eq!(view.uses(), "Not played in this song yet");
        edit(&mut p, SongEdit::Pattern("end 2".into(), PatternEdit::Remove));
        view.show(model(&p));
        assert_eq!(view.pattern.as_deref(), Some("lead 1"));

        edit(&mut p, SongEdit::AddInstrument);
        assert!(view.show(model(&p)), "its page opens");
        assert_eq!((view.row, view.block, view.pattern.as_deref()), (SECOND, Some(0), Some("instrument 1")));
        view.pick_pattern("lead 1".into());
        assert_eq!(view.instrument(), 0, "its own, whichever row is picked");
        edit(&mut p, SongEdit::RemoveRow(SECOND));
        view.pick_pattern("instrument 1".into());
        assert!(view.show(model(&p)));
        assert_eq!((view.row, view.pattern.as_deref()), (LEAD, Some("lead 1")));

        view.pick_block(1);
        edit(&mut p, SongEdit::Shift(LEAD, 1, 0));
        view.show(model(&p));
        view.keep_block(0);
        assert_eq!((view.block, view.pattern.as_deref()), (Some(0), Some("lead 2")), "moved");
        edit(&mut p, SongEdit::Shift(LEAD, 0, 1));
        view.show(model(&p));
        view.keep_block(1);
        edit(&mut p, SongEdit::Unplay(LEAD, 1));
        view.show(model(&p));
        assert_eq!((view.block, view.pattern.as_deref()), (None, Some("lead 2")), "its notes stay");
        view.show(None);
        assert!(view.song.is_none() && view.pattern.is_none());
    }

    #[test]
    fn a_note_stays_picked_while_the_pattern_has_it() {
        let mut p = with_song();
        let mut view = View::default();
        view.show(model(&p));
        let placed = note(b(1, 2), b(1, 2), 64);
        edit(&mut p, SongEdit::Pattern("lead 1".into(), PatternEdit::AddNote(placed)));
        view.note = Some(placed);
        view.show(model(&p));
        assert_eq!(view.note, Some(placed));
        edit(&mut p, SongEdit::Pattern("lead 1".into(), PatternEdit::Note(placed, None)));
        view.show(model(&p));
        assert_eq!(view.note, None);
    }

    #[test]
    fn the_rows_say_whats_under_the_pointer() {
        let p = with_song();
        let song = song(&p, SONG).unwrap();
        let layout = RowsLayout { width: PLUS_W + 160.0, beats: 16.0 };
        assert_eq!(layout.beat_w(), 10.0);
        let hit = |x, y| rows_hit(song, layout, x, y);
        let y = RULER_H + 5.0;
        assert_eq!(hit(39.0, y), Some(RowsHit::Block(LEAD, 0)));
        assert_eq!(hit(41.0, y), Some(RowsHit::Block(LEAD, 1)));
        assert_eq!(hit(159.0, y), Some(RowsHit::Block(LEAD, 2)));
        assert_eq!(hit(165.0, y), Some(RowsHit::Plus(LEAD)));
        assert_eq!(hit(300.0, y), Some(RowsHit::Row(LEAD)));
        assert_eq!((hit(39.0, 5.0), hit(39.0, y + ROW_H)), (None, None));
    }

    #[test]
    fn a_dragged_pattern_passes_those_whose_middles_it_passes() {
        let p = with_song();
        let song = song(&p, SONG).unwrap();
        // 4, 8, and 4 beats: their middles are at 2, 8, and 14.
        let blocks = blocks(song, played(song, LEAD));
        let to = |from, by| dropped_at(&blocks, from, by);
        assert_eq!([to(0, 0.0), to(0, 5.0), to(0, 7.0), to(0, 13.0)], [0, 0, 1, 2]);
        assert_eq!([to(1, -5.0), to(1, -7.0), to(1, 7.0)], [1, 0, 2]);
        assert_eq!(to(2, -100.0), 0);
    }

    /// 4 beats at 80 pixels each, with half-beat steps, at the top.
    fn layout() -> GridLayout {
        GridLayout { width: KEYS_W + PAD_R + 320.0, scroll: (0.0, 0.0), beats: 4.0, step: 0.5 }
    }

    fn at(beat: f64, note: u8) -> (f64, f64) {
        (layout().x_of(beat), layout().y_of(Note(note)) + 3.0)
    }

    fn pattern_of(notes: &[SongNote]) -> Pattern {
        Pattern { name: "a".into(), length: Beats::whole(4), notes: notes.to_vec() }
    }

    #[test]
    fn the_grid_says_whats_under_the_pointer() {
        let held = note(b(1, 1), b(1, 1), 100);
        let p = pattern_of(&[held]);
        let hit = |(x, y): (f64, f64)| grid_hit(&p, &layout(), x, y);
        assert_eq!(hit(at(1.1, 100)), Some(GridHit::Note(held)));
        assert_eq!(hit(at(1.95, 100)), Some(GridHit::End(held)));
        assert_eq!(hit(at(2.0, 100)), Some(GridHit::Empty));
        assert_eq!(hit(at(1.1, 101)), Some(GridHit::Empty));
        assert_eq!(hit((5.0, at(0.0, 99).1)), Some(GridHit::Key(Note(99))));
        assert_eq!(hit(at(4.01, 100)), None);
        assert_eq!(step_at(1.74, b(1, 2)), b(3, 2));
        let scrolled = GridLayout { scroll: (40.0, PITCH_H * 10.0), ..layout() };
        assert_eq!((scrolled.note_at(3.0), scrolled.beat_at(KEYS_W + 40.0)), (Note(117), 1.0));
        assert_eq!(scrolled.x_of(1.0), KEYS_W + 40.0);
        // Steps too narrow to press widen the grid instead.
        let narrow = GridLayout { width: KEYS_W + PAD_R + 10.0, ..layout() };
        assert_eq!(narrow.size().0, KEYS_W + PAD_R + 8.0 * MIN_STEP);
    }

    #[test]
    fn a_new_note_is_dragged_as_long_as_theres_room() {
        let next = note(b(3, 1), b(1, 1), 100);
        let p = pattern_of(&[next]);
        let start = note(b(1, 1), b(1, 2), 100);
        let to = |beat| {
            let (x, y) = at(beat, 100);
            Held::Placing(start).dragged(&p, &layout(), b(1, 2), x, y).length
        };
        assert_eq!([to(1.1), to(1.6), to(0.0), to(2.4)], [b(1, 2), b(1, 1), b(1, 2), b(3, 2)]);
        assert_eq!(to(3.9), b(2, 1), "up to the next one of its pitch");
        let low = Held::Placing(note(b(1, 1), b(1, 2), 90));
        let (x, y) = at(9.0, 90);
        assert_eq!(low.dragged(&p, &layout(), b(1, 2), x, y).length, b(3, 1), "up to the end");
        // A step that doesn't fit the pattern is cut short there.
        let last = Held::Placing(note(b(18, 5), b(3, 5), 90));
        assert_eq!(last.dragged(&p, &layout(), b(3, 5), x, y).length, b(2, 5));
    }

    #[test]
    fn a_note_moves_by_whole_steps_and_stays_inside() {
        // Off the grid, which it keeps.
        let held = note(b(1, 3), b(1, 1), 100);
        let p = pattern_of(&[held]);
        let to = |beat, pitch| {
            let (x, y) = at(beat, pitch);
            let now = Held::Moving(held, 1.0, Note(100)).dragged(&p, &layout(), b(1, 2), x, y);
            assert_eq!(now.length, held.length);
            (now.at, now.note.0)
        };
        assert_eq!(to(1.1, 100), (b(1, 3), 100));
        assert_eq!(to(1.6, 97), (b(5, 6), 97));
        assert_eq!(to(-50.0, 100), (b(1, 3), 100), "a step back is before the start");
        assert_eq!(to(50.0, 127), (b(17, 6), 127), "the last that fits");
    }

    #[test]
    fn a_notes_end_moves_by_steps() {
        let held = note(b(1, 1), b(1, 1), 100);
        let p = pattern_of(&[held, note(b(5, 2), b(1, 2), 100)]);
        let to = |beat| {
            let (x, y) = at(beat, 100);
            Held::Stretching(held).dragged(&p, &layout(), b(1, 2), x, y).length
        };
        assert_eq!(
            [to(2.0), to(1.6), to(0.0), to(2.5), to(4.0)],
            [b(1, 1), b(1, 2), b(1, 2), b(3, 2), b(3, 2)]
        );
        // One that overlaps the next already, as files can have, keeps its
        // length when its end is only pressed.
        let long = note(b(1, 1), b(2, 1), 100);
        let p = pattern_of(&[long, note(b(5, 2), b(1, 2), 100)]);
        let (x, y) = at(3.0, 100);
        assert_eq!(Held::Stretching(long).dragged(&p, &layout(), b(1, 2), x, y), long);
    }

    fn drawn(project: &Project) -> Drawn {
        let mut drawn = Drawn { step: FIRST_STEP, ..Drawn::default() };
        drawn.show(model(project), layout());
        drawn
    }

    /// What was typed before the press may come back from the stage after it.
    #[test]
    fn a_held_note_outlives_an_edit_that_leaves_it_room() {
        let mut p = with_song();
        let placed = note(b(1, 1), b(1, 1), 100);
        let press = |p: &Project, held| {
            let mut drawn = drawn(p);
            (drawn.held, drawn.pointer, drawn.beats) = (Some(held), at(1.1, 100), 4.0);
            drawn
        };
        let change = |p: &mut Project, change| edit(p, SongEdit::Pattern("lead 1".into(), change));

        let mut placing = press(&p, Held::Placing(placed));
        change(&mut p, PatternEdit::Length(8.0));
        placing.show(model(&p), layout());
        let step = placing.step();
        let one_step = SongNote { length: step, ..placed };
        assert_eq!(placing.dragged, Some((None, one_step)), "as it was pressed, in the narrower grid too");
        change(&mut p, PatternEdit::Rename("verse".into()));
        placing.show(model(&p), layout());
        assert_eq!((placing.held.is_some(), placing.view.pattern.as_deref()), (true, Some("verse")));

        let change = |p: &mut Project, change| edit(p, SongEdit::Pattern("verse".into(), change));
        change(&mut p, PatternEdit::AddNote(placed));
        placing.show(model(&p), layout());
        assert_eq!((placing.held, placing.dragged), (None, None), "one is there now");
        let mut moving = press(&p, Held::Moving(placed, 1.1, Note(100)));
        change(&mut p, PatternEdit::AddNote(note(b(3, 1), b(1, 1), 90)));
        moving.show(model(&p), layout());
        assert_eq!(moving.dragged, Some((Some(placed), placed)));
        change(&mut p, PatternEdit::Note(placed, None));
        moving.show(model(&p), layout());
        assert_eq!((moving.held, moving.dragged), (None, None), "it's gone");
    }

    #[test]
    fn a_pattern_dragged_past_its_like_is_let_go() {
        let mut p = with_song();
        edit(&mut p, SongEdit::Play(LEAD, "lead 1".into()));
        // "lead 1", "lead 2", "lead 1", "lead 1"
        let mut drawn = drawn(&p);
        drawn.view.pick_block(2);
        drawn.block = Some(HeldBlock { from: 2, x: 0.0, to: 3 });
        assert_eq!(drawn.drop_block(), None, "nothing to change");
        assert_eq!((drawn.block, drawn.view.block), (None, Some(3)));
        drawn.block = Some(HeldBlock { from: 3, x: 0.0, to: 0 });
        assert_eq!(drawn.drop_block(), Some(SongEdit::Shift(LEAD, 3, 0)));
        assert!(drawn.block.is_some(), "until the model has it so");
        edit(&mut p, SongEdit::Tempo(90.0));
        drawn.show(model(&p), layout());
        assert!(drawn.block.is_some(), "that isn't it");
        edit(&mut p, SongEdit::Shift(LEAD, 3, 0));
        drawn.show(model(&p), layout());
        assert_eq!((drawn.block, drawn.view.block), (None, Some(0)));
        assert_eq!(dropped_at(&[], 1, 1.0), 1, "nothing there");
    }

    #[test]
    fn the_playhead_is_the_heard_songs_as_it_started() {
        let mut p = with_song(); // 120 beats a minute
        let mut open = model(&p).unwrap();
        open.speed = 0.5;
        let playing = Playing::now(&open);
        assert_eq!((playing.beat(3.0), playing.beat(16.0)), (Some(3.0), None), "over after 16 beats");
        let mut drawn = drawn(&p);
        drawn.heard = Some(playing);
        assert!(drawn.beat().is_some());
        edit(&mut p, SongEdit::Tempo(60.0));
        drawn.show(model(&p), layout());
        assert_eq!(drawn.heard, Some(playing), "at the tempo it's heard at");
        drawn.show(Some(SongModel { id: SoundId::from_raw(2), ..open.clone() }), layout());
        assert_eq!(drawn.beat(), None, "another song's");
        drawn.show(model(&p), layout());
        assert!(drawn.beat().is_some(), "back to it");
    }

    #[test]
    fn the_playhead_shows_where_the_row_plays_the_pattern() {
        let p = with_song();
        let mut view = View::default();
        view.show(model(&p));
        assert_eq!(view.beat_in_pattern(1.5), Some(1.5));
        assert_eq!(view.beat_in_pattern(5.0), None, "that's the other one");
        assert_eq!(view.beat_in_pattern(13.0), Some(1.0), "its second time");
        assert_eq!(view.beat_in_pattern(16.0), None);
    }
}
