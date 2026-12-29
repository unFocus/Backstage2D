//! A text's fields in Properties: its words, font, size, weight, colour,
//! alignment, and digits. Each edit is one `SetNodeKind`. And the texts the
//! Text tool adds (EP-35).

use crate::fonts;
use crate::import::{self, FontImport};
use crate::properties::{
    KeyRow, commit_on_leave, from_rgba, key_label, moved, show_choices, show_color, show_number, spin,
};
use backstage_core::{
    Align, AssetFiles, AssetId, AssetKind, Color, CompId, Figures, NodeId, NodeKind, Project, Text, Vec2,
};
use backstage_edit::{self as edit, Command, Entry};
use gtk::prelude::*;
use relm4::gtk;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Decimals the size shows.
pub const SIZE_DIGITS: u32 = 1;

/// A font the project has.
#[derive(Debug, Clone, PartialEq)]
pub struct FontChoice {
    pub id: AssetId,
    pub name: String,
    /// The weights it can draw, lightest and heaviest. `None`: only its own.
    pub weights: Option<(f32, f32)>,
}

/// A text node's fields in Properties.
#[derive(Debug, Clone, PartialEq)]
pub struct TextSlot {
    pub text: Text,
    /// The project's fonts, by name.
    pub fonts: Vec<FontChoice>,
}

/// One of a text's fields, as its widget shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum TextField {
    Words(String),
    Font(AssetId),
    Size(f64),
    Weight(f64),
    Color(Color),
    Align(Align),
    Figures(Figures),
}

/// The alignment dropdown's entries.
pub const ALIGNS: [(Align, &str); 3] =
    [(Align::Start, "Start"), (Align::Center, "Centre"), (Align::End, "End")];

/// The digits dropdown's entries.
pub const FIGURES: [(Figures, &str); 2] =
    [(Figures::Proportional, "Proportional"), (Figures::Tabular, "Equal width")];

impl TextSlot {
    /// `weights` says which weights a font can draw: its file does.
    pub fn build(
        project: &Project,
        kind: &NodeKind,
        weights: impl Fn(AssetId) -> Option<(f32, f32)>,
    ) -> Option<Self> {
        let NodeKind::Text(text) = kind else { return None };
        let mut fonts: Vec<_> = project
            .assets
            .iter()
            .filter(|(_, a)| a.kind == AssetKind::Font)
            .map(|(&id, a)| FontChoice { id, name: a.name.clone(), weights: weights(id) })
            .collect();
        fonts.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));
        Some(TextSlot { text: text.clone(), fonts })
    }

    /// The dropdown entry of the text's font.
    pub fn font(&self) -> Option<u32> {
        self.fonts.iter().position(|f| f.id == self.text.font).map(|i| i as u32)
    }

    /// The weights the text's font can draw.
    pub fn weights(&self) -> Option<(f32, f32)> {
        self.fonts.get(self.font()? as usize)?.weights
    }

    /// The text with `field` set, or `None` if it already shows that
    /// (numbers compare as their fields show them, so leaving one edits
    /// nothing).
    pub fn with(&self, field: TextField) -> Option<Text> {
        let old = &self.text;
        let mut next = old.clone();
        match field {
            // Left as it was, whatever it holds.
            TextField::Words(words) if words == old.text => {}
            // One line: a pasted line break or tab is a space.
            TextField::Words(words) => {
                next.text = words.replace("\r\n", " ").replace(|c: char| c.is_control(), " ");
            }
            TextField::Font(id) => {
                let font = self.fonts.iter().find(|f| f.id == id)?;
                next.font = font.id;
                // What the new font would draw it at anyway.
                if let Some((lightest, heaviest)) = font.weights {
                    next.weight = old.weight.clamp(lightest, heaviest);
                }
            }
            TextField::Size(v) if moved(old.size, v, SIZE_DIGITS) => next.size = v as f32,
            TextField::Weight(v) if moved(old.weight, v, 0) => next.weight = v as f32,
            TextField::Size(_) | TextField::Weight(_) => {}
            TextField::Color(color) => next.color = color,
            TextField::Align(align) => next.align = align,
            TextField::Figures(figures) => next.figures = figures,
        }
        (next != *old).then_some(next)
    }
}

/// A `SetNodeKind` setting `field` of text `node` as it is now, or `None` if
/// it shows that already (or isn't a text). Only the field travels here: the
/// panel may not have heard of an edit made just before.
pub fn text_edit(
    project: &Project,
    comp: CompId,
    node: NodeId,
    field: TextField,
    weights: impl Fn(AssetId) -> Option<(f32, f32)>,
) -> Option<Entry> {
    let current = &project.compositions.get(&comp)?.nodes.get(&node)?.kind;
    let text = TextSlot::build(project, current, weights)?.with(field)?;
    Some(Entry::Do(Command::SetNodeKind { comp, node, kind: Box::new(NodeKind::Text(text)) }))
}

/// What a new text says until it's typed over.
const NEW_WORDS: &str = "Text";

/// How a new text looks: as the last one whose look was edited.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextStyle {
    pub font: AssetId,
    pub size: f32,
    pub weight: f32,
    pub color: Color,
}

impl TextStyle {
    pub fn of(text: &Text) -> Self {
        TextStyle { font: text.font, size: text.size, weight: text.weight, color: text.color }
    }

    /// The style `entry` gives a text of `project`, if it changes that text's.
    pub fn edited(project: &Project, entry: &Entry) -> Option<Self> {
        let Entry::Do(Command::SetNodeKind { comp, node, kind }) = entry else { return None };
        let NodeKind::Text(new) = &**kind else { return None };
        let NodeKind::Text(old) = &project.compositions.get(comp)?.nodes.get(node)?.kind else { return None };
        (Self::of(old) != Self::of(new)).then(|| Self::of(new))
    }
}

/// The presses on the stage, to tell a double-click's second: the first may
/// have added a text, which the grid may have put beside the pointer.
#[derive(Debug, Default)]
pub struct Presses {
    last: Option<(Vec2, Instant)>,
    again: bool,
}

impl Presses {
    /// The button went down at `at` of the stage section, `now`. `within` is
    /// the desktop's double-click time and distance.
    pub fn press(&mut self, at: Vec2, now: Instant, within: (Duration, f32)) {
        let (time, distance) = within;
        self.again = self.last.is_some_and(|(before, when)| {
            let by = (at - before).abs();
            now.duration_since(when) <= time && by.max_element() <= distance
        });
        self.last = Some((at, now));
    }

    /// Whether the last press was a double-click's second (or later).
    pub fn again(&self) -> bool {
        self.again
    }
}

/// A text about to be added.
pub struct NewText {
    /// The default font's bytes, to send before the entry, if this brings it.
    pub files: Option<AssetFiles>,
    pub command: Command,
}

/// A new text `node` in `comp` with its baseline starting at `at`, in the
/// space of `comp`'s root. It looks like `style`, and without one is a
/// fifteenth of the stage's height, in black or white, whichever shows on
/// the background. `style`'s font may be another project's: then it has this
/// project's first, by name. A project with no font gets the default one in
/// the same entry, as `asset` unless `assets` has it already (an undone text
/// brought it).
pub fn new_text(
    project: &Project,
    assets: &AssetFiles,
    (comp, at): (CompId, Vec2),
    (node, asset): (NodeId, AssetId),
    style: Option<TextStyle>,
    weights: impl Fn(AssetId) -> Option<(f32, f32)>,
) -> Option<NewText> {
    let settings = &project.settings;
    let style = style.unwrap_or_else(|| {
        let Color { r, g, b, .. } = settings.background;
        let light = 0.299 * r + 0.587 * g + 0.114 * b > 0.5;
        TextStyle {
            font: asset,
            size: (settings.stage_height as f32 / 15.0).round().max(8.0),
            weight: Text::REGULAR,
            color: if light { Color::BLACK } else { Color::WHITE },
        }
    });
    let fonts = || project.assets.iter().filter(|(_, a)| a.kind == AssetKind::Font);
    let first = fonts().min_by_key(|(id, a)| (a.name.to_lowercase(), **id)).map(|(&id, _)| id);
    let had = fonts().any(|(id, _)| *id == style.font).then_some(style.font).or(first);
    let (font, range, brought) = match had {
        Some(font) => (font, weights(font), None),
        None => {
            let held = assets
                .iter()
                .find(|(id, bytes)| *bytes == fonts::DEFAULT && !project.assets.contains_key(id));
            let id = held.map_or(asset, |(id, _)| id);
            // Its bytes are the only thing that could refuse it.
            let import = import::font_entry(project, assets, fonts::DEFAULT, fonts::DEFAULT_FILE, id).ok()?;
            (id, fonts::weights(fonts::DEFAULT), Some(import))
        }
    };
    let weight = range.map_or(style.weight, |(lightest, heaviest)| style.weight.clamp(lightest, heaviest));
    let text = Text { weight, ..Text::new(NEW_WORDS, font, style.size, style.color) };
    let command = edit::place_text(project, comp, node, at, text)?;
    Some(match brought {
        None => NewText { files: None, command },
        Some(FontImport { files, entry: Entry::Do(font), .. }) => {
            NewText { files: Some(files), command: Command::Batch(vec![font, command]) }
        }
        Some(_) => return None,
    })
}

/// A text's fields, under its name and kind.
pub(crate) struct TextWidgets {
    rows: Vec<KeyRow>,
    words: gtk::Entry,
    fonts: gtk::StringList,
    /// The font each entry of `font` is.
    font_ids: Rc<RefCell<Vec<AssetId>>>,
    font: gtk::DropDown,
    size: gtk::SpinButton,
    weight: gtk::SpinButton,
    color: gtk::ColorDialogButton,
    align: gtk::DropDown,
    figures: gtk::DropDown,
}

/// How many rows [`text_section`] takes.
pub(crate) const ROWS: i32 = 7;

/// Builds a text's fields into `grid` from `row` on. `report` hears of each
/// change made in one, also while the panel is showing the model.
pub(crate) fn text_section(
    grid: &gtk::Grid,
    row: i32,
    report: impl Fn(TextField) + Clone + 'static,
) -> TextWidgets {
    let mut rows = Vec::new();
    let mut attach = |key: &str, widget: &gtk::Widget, tip: &str| {
        let key = key_label(key);
        let at = row + rows.len() as i32;
        widget.set_tooltip_text(Some(tip));
        grid.attach(&key, 0, at, 1, 1);
        grid.attach(widget, 1, at, 1, 1);
        rows.push(KeyRow { key, widget: widget.clone() });
    };
    let words = gtk::Entry::new();
    words.set_hexpand(true);
    words.set_placeholder_text(Some("Empty, for game code to fill in"));
    attach("Text", words.upcast_ref(), "What it says, on one line; game code can show something else");
    let (r, e) = (report.clone(), words.clone());
    commit_on_leave(&words, move || r(TextField::Words(e.text().to_string())));

    let dropdown = |list: &gtk::StringList, field: Box<dyn Fn(u32) -> Option<TextField>>| {
        let drop = gtk::DropDown::new(Some(list.clone()), None::<gtk::Expression>);
        drop.set_hexpand(true);
        let r = report.clone();
        drop.connect_selected_notify(move |d| {
            if let Some(field) = field(d.selected()) {
                r(field);
            }
        });
        drop
    };
    let fonts = gtk::StringList::new(&[]);
    let font_ids: Rc<RefCell<Vec<AssetId>>> = Rc::default();
    let ids = font_ids.clone();
    let font =
        dropdown(&fonts, Box::new(move |i| ids.borrow().get(i as usize).copied().map(TextField::Font)));
    attach("Font", font.upcast_ref(), "One of the Library's fonts; File → Import… adds one");
    let number = |spin: &gtk::SpinButton, field: fn(f64) -> TextField| {
        let r = report.clone();
        spin.connect_value_changed(move |w| r(field(w.value())));
    };
    let size = spin(1.0, 1000.0, 1.0, SIZE_DIGITS);
    number(&size, TextField::Size);
    attach("Size", size.upcast_ref(), "The height of its letters' em, in stage pixels");
    let weight = spin(1.0, 1000.0, 10.0, 0);
    number(&weight, TextField::Weight);
    attach("Weight", weight.upcast_ref(), "");
    let color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
    color.set_halign(gtk::Align::Start);
    let r = report.clone();
    color.connect_rgba_notify(move |w| r(TextField::Color(from_rgba(w.rgba()))));
    attach("Colour", color.upcast_ref(), "The letters' colour; the node's colour transform tints it");
    let align = dropdown(
        &gtk::StringList::new(&ALIGNS.map(|(_, name)| name)),
        Box::new(|i| ALIGNS.get(i as usize).map(|a| TextField::Align(a.0))),
    );
    attach("Align", align.upcast_ref(), "Which part of the line stays put as the words change");
    let figures = dropdown(
        &gtk::StringList::new(&FIGURES.map(|(_, name)| name)),
        Box::new(|i| FIGURES.get(i as usize).map(|f| TextField::Figures(f.0))),
    );
    attach(
        "Digits",
        figures.upcast_ref(),
        "Equal width keeps a changing number from shifting, in fonts that can",
    );
    debug_assert_eq!(rows.len() as i32, ROWS);
    TextWidgets { rows, words, fonts, font_ids, font, size, weight, color, align, figures }
}

impl TextWidgets {
    /// Puts the cursor in the words, all of them selected to type over.
    pub(crate) fn edit_words(&self) {
        self.words.grab_focus();
        self.words.select_region(0, -1);
    }

    pub(crate) fn show(&self, slot: Option<&TextSlot>, editable: bool) {
        for row in &self.rows {
            row.set_visible(slot.is_some());
            row.widget.set_sensitive(editable);
        }
        let Some(slot) = slot else { return };
        let text = &slot.text;
        if self.words.text() != text.text {
            self.words.set_text(&text.text);
        }
        show_choices(&self.fonts, &slot.fonts.iter().map(|f| f.name.clone()).collect::<Vec<_>>());
        *self.font_ids.borrow_mut() = slot.fonts.iter().map(|f| f.id).collect();
        self.font.set_selected(slot.font().unwrap_or(gtk::INVALID_LIST_POSITION));
        show_number(&self.size, text.size as f64);
        let weights = slot.weights();
        let (lightest, heaviest) = weights.unwrap_or((1.0, 1000.0));
        self.weight.set_range(lightest.into(), heaviest.into());
        show_number(&self.weight, text.weight as f64);
        self.weight.set_sensitive(editable && weights.is_some());
        self.weight.set_tooltip_text(Some(&match weights {
            Some(_) => format!("400 is regular and 700 bold; this font has {lightest} to {heaviest}"),
            None => "This font has one weight: its bold, if any, is a font of its own".to_owned(),
        }));
        show_color(&self.color, text.color);
        let at = |i: Option<usize>| i.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32);
        self.align.set_selected(at(ALIGNS.iter().position(|(a, _)| *a == text.align)));
        self.figures.set_selected(at(FIGURES.iter().position(|(f, _)| *f == text.figures)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{Asset, MaterialId, Node};
    use backstage_edit::Document;

    const LABEL: NodeId = NodeId::from_raw(0x7e);
    const SANS: AssetId = AssetId::from_raw(0xf1);
    const BOLD: AssetId = AssetId::from_raw(0xf2);

    /// The sample with two fonts, and a text in the second by name.
    fn project() -> Project {
        let mut p = sample::bounce();
        for (id, name) in [(SANS, "sans"), (BOLD, "Bold")] {
            let path = format!("assets/fonts/{name}.ttf").into();
            p.assets.insert(id, Asset { name: name.into(), path, kind: AssetKind::Font });
        }
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        let text = Text { weight: 650.0, ..Text::new("Score", SANS, 11.25, Color::BLACK) };
        stage.nodes.insert(LABEL, Node::new("label", NodeKind::Text(text)));
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(LABEL);
        p.validate().unwrap();
        p
    }

    fn slot(p: &Project) -> TextSlot {
        TextSlot::build(p, &p.compositions[&STAGE].nodes[&LABEL].kind, |_| None).unwrap()
    }

    #[test]
    fn a_text_shows_its_font_among_the_projects() {
        let p = project();
        let mut slot = slot(&p);
        let names: Vec<_> = slot.fonts.iter().map(|f| f.name.as_str()).collect();
        assert_eq!((names, slot.font()), (vec!["Bold", "sans"], Some(1)));
        assert_eq!(slot.weights(), None);
        slot.fonts[1].weights = Some((200.0, 800.0));
        assert_eq!(slot.weights(), Some((200.0, 800.0)));
        let ground = &p.compositions[&STAGE].nodes[&GROUND].kind;
        assert_eq!(TextSlot::build(&p, ground, |_| None), None, "a shape");
    }

    #[test]
    fn each_field_changes_only_itself_and_undoes() {
        let p = project();
        let slot = slot(&p);
        let old = slot.text.clone();
        let blue = Color::rgb8(0, 0, 255);
        for (field, new) in [
            (TextField::Words("Best: 12".into()), Text { text: "Best: 12".into(), ..old.clone() }),
            (TextField::Words(String::new()), Text { text: String::new(), ..old.clone() }),
            (TextField::Font(BOLD), Text { font: BOLD, ..old.clone() }),
            (TextField::Size(30.0), Text { size: 30.0, ..old.clone() }),
            (TextField::Weight(700.0), Text { weight: 700.0, ..old.clone() }),
            (TextField::Color(blue), Text { color: blue, ..old.clone() }),
            (TextField::Align(Align::Center), Text { align: Align::Center, ..old.clone() }),
            (TextField::Figures(Figures::Tabular), Text { figures: Figures::Tabular, ..old.clone() }),
        ] {
            let edited = slot.with(field.clone()).unwrap();
            assert_eq!(edited, new, "{field:?}");
            let mut doc = Document::new(p.clone());
            doc.apply(&text_edit(&p, STAGE, LABEL, field, |_| None).unwrap()).unwrap();
            assert_eq!(doc.project().compositions[&STAGE].nodes[&LABEL].kind, NodeKind::Text(new));
            doc.apply(&Entry::Undo).unwrap();
            assert_eq!(doc.project(), &p);
        }
    }

    #[test]
    fn showing_a_text_edits_nothing() {
        let p = project();
        let slot = slot(&p);
        for field in [
            TextField::Words("Score".into()),
            TextField::Font(SANS),
            // What the size's field shows for 11.25.
            TextField::Size(11.2),
            TextField::Weight(650.0),
            TextField::Color(Color::BLACK),
            TextField::Align(Align::Start),
            TextField::Figures(Figures::Proportional),
            // Not in the project.
            TextField::Font(AssetId::from_raw(9)),
        ] {
            assert_eq!(slot.with(field.clone()), None, "{field:?}");
            assert_eq!(text_edit(&p, STAGE, LABEL, field, |_| None), None);
        }
        let shape = text_edit(&p, STAGE, GROUND, TextField::Size(3.0), |_| None);
        assert_eq!(shape, None, "a shape");
        // Code can put a line break there, which only typing takes out.
        let mut lines = slot;
        lines.text.text = "one\ntwo".into();
        assert_eq!(lines.with(TextField::Words("one\ntwo".into())), None);
    }

    #[test]
    fn an_edit_keeps_one_made_just_before() {
        // Both made while the panel shows the text as it was.
        let shown = project();
        let mut doc = Document::new(shown.clone());
        for field in [TextField::Words("Best".into()), TextField::Size(30.0), TextField::Align(Align::End)] {
            assert!(slot(&shown).with(field.clone()).is_some());
            let edit = text_edit(doc.project(), STAGE, LABEL, field, |_| None).unwrap();
            doc.apply(&edit).unwrap();
        }
        let text = slot(doc.project()).text;
        assert_eq!((text.text.as_str(), text.size, text.align), ("Best", 30.0, Align::End));
    }

    #[test]
    fn the_first_text_brings_its_font_in_one_entry() {
        let p = sample::bounce();
        let (at, spot) = (Vec2::new(30.0, 40.0), |v| (STAGE, v));
        let first = AssetId::from_raw(0xaa);
        let new = new_text(&p, &AssetFiles::new(), spot(at), (LABEL, first), None, |_| None).unwrap();
        let files = new.files.unwrap();
        assert_eq!(files.get(first), Some(fonts::DEFAULT));
        let mut doc = Document::new(p.clone());
        doc.apply(&Entry::Do(new.command)).unwrap();
        doc.project().validate().unwrap();
        assert_eq!(doc.project().assets[&first].name, "Atkinson Hyperlegible Next");
        let node = &doc.project().compositions[&STAGE].nodes[&LABEL];
        assert_eq!(node.rest.transform.position, at);
        let NodeKind::Text(text) = &node.kind else { panic!("{node:?}") };
        // The stage is 400 px high, and white.
        assert_eq!(*text, Text::new("Text", first, 27.0, Color::BLACK));

        doc.apply(&Entry::Undo).unwrap();
        assert_eq!(doc.project(), &p, "the font goes with it");
        // The editor still holds its bytes, under that ID.
        let other = AssetId::from_raw(0xbb);
        let again = new_text(&p, &files, spot(at), (LABEL, other), None, |_| None).unwrap();
        assert_eq!(again.files, Some(files));
    }

    #[test]
    fn a_second_press_soon_and_near_is_a_double_clicks() {
        let start = Instant::now();
        let slow = (Duration::from_millis(900), 5.0);
        let after = |by: Vec2, ms, within| {
            let mut presses = Presses::default();
            presses.press(Vec2::splat(50.0), start, within);
            assert!(!presses.again());
            presses.press(Vec2::splat(50.0) + by, start + Duration::from_millis(ms), within);
            presses.again()
        };
        assert!(after(Vec2::new(5.0, -5.0), 700, slow));
        assert!(!after(Vec2::ZERO, 700, (Duration::from_millis(400), 5.0)), "the desktop's time counts");
        assert!(!after(Vec2::new(6.0, 0.0), 100, slow), "somewhere else");
    }

    #[test]
    fn a_new_text_looks_like_the_last_one_edited() {
        let mut p = project();
        let blue = Color::rgb8(0, 0, 255);
        let id = NodeId::from_raw(0x7f);
        let add = |p: &Project, style| {
            let ids = (id, AssetId::from_raw(1));
            let heavy = |id| (id == BOLD).then_some((600.0, 900.0));
            let new = new_text(p, &AssetFiles::new(), (STAGE, Vec2::ZERO), ids, style, heavy).unwrap();
            assert!(new.files.is_none(), "it has fonts");
            let mut doc = Document::new(p.clone());
            doc.apply(&Entry::Do(new.command)).unwrap();
            let NodeKind::Text(text) = &doc.project().compositions[&STAGE].nodes[&id].kind else { panic!() };
            text.clone()
        };
        let style = TextStyle { font: SANS, size: 50.0, weight: 300.0, color: blue };
        assert_eq!(add(&p, Some(style)), Text { weight: 300.0, ..Text::new("Text", SANS, 50.0, blue) });
        // Another project's font: this one's first, at a weight it has.
        let gone = add(&p, Some(TextStyle { font: AssetId::from_raw(9), ..style }));
        assert_eq!((gone.font, gone.weight, gone.size), (BOLD, 600.0, 50.0));
        p.settings.background = Color::rgb8(0x10, 0x18, 0x30);
        assert_eq!(add(&p, None).color, Color::WHITE, "on a dark stage");

        let edited = |field| TextStyle::edited(&p, &text_edit(&p, STAGE, LABEL, field, |_| None).unwrap());
        assert_eq!(edited(TextField::Size(30.0)).map(|s| (s.font, s.size)), Some((SANS, 30.0)));
        assert_eq!(edited(TextField::Words("Best".into())), None, "only the words");
    }

    #[test]
    fn pasted_lines_become_one() {
        let slot = slot(&project());
        let words = |s: &str| slot.with(TextField::Words(s.into())).unwrap().text;
        assert_eq!(words("one\r\ntwo\nthree\tfour "), "one two three four ");
    }

    #[test]
    fn another_font_takes_the_weight_it_can_draw() {
        let mut slot = slot(&project());
        slot.fonts[0].weights = Some((100.0, 500.0));
        assert_eq!(slot.with(TextField::Font(BOLD)).unwrap().weight, 500.0);
        slot.text.material = Some(MaterialId::from_raw(1));
        let changed = slot.with(TextField::Font(BOLD)).unwrap();
        assert_eq!(changed.material, slot.text.material, "and keeps the rest");
    }
}
