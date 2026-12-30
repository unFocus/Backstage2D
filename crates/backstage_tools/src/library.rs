//! The Library panel: what the project is made of, the things you place
//! assign, or name in code: compositions, materials, bitmaps, fonts, sounds,
//! scenes, input actions, and clocks. The files
//! they come from are the Imports panel's ([`crate::imports`]): an
//! imported SVG is a composition here and a source file there.
//! Double-click (or Enter on) a composition to edit it; the one being
//! edited is highlighted. Drag one onto the stage to place it there. F2
//! renames one. Click a material, sound, scene, action, or clock to show it in
//! Properties. + adds any of these. Delete removes an unused one, or an unused
//! bitmap or font. Bitmaps and fonts can't be opened yet. Double-clicking a sound plays it. Last come the project's code files,
//! which open in the user's code editor.

use crate::actions;
use crate::clocks;
use crate::code_files::{self, CodeFiles, CodeId};
use crate::context_menu;
use crate::layers::rename_entry;
use crate::scenes;
use crate::songs;
use backstage_core::{
    AssetId, AssetKind, ClockId, CompId, Material, MaterialId, Project, SoundId, SoundSource, StateId,
};
use gtk::{gdk, glib, prelude::*};
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The Library's sections, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Section {
    Compositions,
    Materials,
    Bitmaps,
    Fonts,
    Sounds,
    Songs,
    Scenes,
    Actions,
    Clocks,
    Code,
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Section::Compositions => "Compositions",
            Section::Materials => "Materials",
            Section::Bitmaps => "Bitmaps",
            Section::Fonts => "Fonts",
            Section::Sounds => "Sounds",
            Section::Songs => "Songs",
            Section::Scenes => "Scenes",
            Section::Actions => "Input actions",
            Section::Clocks => "Clocks",
            Section::Code => code_files::FOLDER,
        }
    }
}

/// What a library row stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Composition(CompId),
    /// A bitmap or a font: the asset itself is the item.
    Asset(AssetId),
    /// A sound effect, or a song.
    Sound(SoundId),
    /// An instrument of a song, picked in the song editor. It has no row here:
    /// the song's stands for it.
    Instrument(SoundId, songs::Row),
    Material(MaterialId),
    Scene(StateId),
    /// An input action, which its name identifies.
    Action(String),
    Clock(ClockId),
    /// A file of the game's code.
    Code(CodeId),
}

impl Item {
    /// Whether Properties shows it while it's picked here.
    pub fn is_inspected(&self) -> bool {
        matches!(
            self,
            Item::Material(_)
                | Item::Sound(_)
                | Item::Instrument(..)
                | Item::Scene(_)
                | Item::Action(_)
                | Item::Clock(_)
        )
    }

    fn is_in(&self, project: &Project) -> bool {
        match self {
            Item::Material(id) => project.materials.contains_key(id),
            Item::Sound(id) | Item::Instrument(id, _) => project.sounds.contains_key(id),
            Item::Scene(id) => project.director.states.contains_key(id),
            Item::Action(name) => project.actions.contains_key(name),
            Item::Clock(id) => project.clocks.contains_key(id),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LibraryRow {
    pub section: Section,
    pub item: Item,
    pub name: String,
    /// "Start scene: Title", "Scene: Play", "from paddle.svg",
    /// "2 animations", "Synth", …
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LibraryModel {
    /// By section, then by name.
    pub rows: Vec<LibraryRow>,
    /// The composition being edited.
    pub editing: Option<CompId>,
    /// What Properties shows, highlighted in its place.
    pub inspected: Option<Item>,
}

impl LibraryModel {
    /// The row to highlight: what Properties shows, else the edited
    /// composition.
    pub fn highlight(&self) -> Option<Item> {
        let inspected = self.inspected.clone().map(|item| match item {
            Item::Instrument(song, _) => Item::Sound(song),
            item => item,
        });
        inspected.or(self.editing.map(Item::Composition))
    }

    fn is_song(&self, i: usize) -> bool {
        self.rows.get(i).is_some_and(|row| row.section == Section::Songs)
    }

    /// What clicking row `i` asks of the app: to show an item in Properties,
    /// to stop showing one (any other row), or nothing.
    pub fn clicked(&self, i: usize) -> Option<Option<Item>> {
        let item = &self.rows.get(i)?.item;
        let shows = Some(item).filter(|item| item.is_inspected());
        (self.inspected.as_ref() != shows).then(|| shows.cloned())
    }
}

/// What a material is, by its strongest trait, and how much it's used:
/// "Glass · 2 uses", "Emissive · unused".
fn material_detail(project: &Project, id: MaterialId, m: &Material) -> String {
    let kind = if m.glass.is_some() {
        "Glass"
    } else if m.emission > 0.0 {
        "Emissive"
    } else if m.gloss > 0.0 {
        "Glossy"
    } else {
        "Matte"
    };
    match crate::properties::material_users(project, id) {
        0 => format!("{kind} · unused"),
        1 => format!("{kind} · 1 use"),
        n => format!("{kind} · {n} uses"),
    }
}

/// The file name an asset was imported from, for "from …" details.
fn file_name(project: &Project, asset: AssetId) -> Option<String> {
    let path = &project.assets.get(&asset)?.path;
    Some(path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned()))
}

/// What a sound is made of: "from zap.wav", "Synth", "5 instruments", or how many
/// variations it picks from.
pub(crate) fn sound_detail(project: &Project, sources: &[SoundSource]) -> String {
    match sources {
        [] => "Silent".to_owned(),
        [SoundSource::File(a)] => {
            file_name(project, *a).map_or_else(|| "File".to_owned(), |f| format!("from {f}"))
        }
        [SoundSource::Synth(_)] => "Synth".to_owned(),
        [SoundSource::Song(song)] => match song.instruments.len() {
            1 => "1 instrument".to_owned(),
            n => format!("{n} instruments"),
        },
        many => format!("{} variations", many.len()),
    }
}

/// What a composition is to the director: the scenes that load it, the
/// start scene first. `None` if no scene does.
fn scene_detail(project: &Project, comp: CompId) -> Option<String> {
    let director = &project.director;
    let mut scenes: Vec<_> = director.states.iter().filter(|(_, s)| s.comp == comp).collect();
    scenes.sort_by_key(|(id, s)| (**id != director.start, s.name.to_lowercase()));
    let names: Vec<&str> = scenes.iter().map(|(_, s)| s.name.as_str()).collect();
    let first = scenes.first()?;
    let label = if *first.0 == director.start { "Start scene" } else { "Scene" };
    Some(format!("{label}: {}", names.join(", ")))
}

impl LibraryModel {
    pub fn build(project: &Project, editing: CompId, inspected: Option<Item>) -> Self {
        let mut rows: Vec<_> = project
            .compositions
            .values()
            .map(|c| LibraryRow {
                section: Section::Compositions,
                item: Item::Composition(c.id),
                name: c.name.clone(),
                detail: scene_detail(project, c.id)
                    .or_else(|| Some(format!("from {}", file_name(project, c.source?)?)))
                    .unwrap_or_else(|| match c.animations.len() {
                        1 => "1 animation".to_owned(),
                        n => format!("{n} animations"),
                    }),
            })
            .collect();
        rows.extend(project.assets.iter().filter_map(|(&id, a)| {
            let section = match a.kind {
                AssetKind::Bitmap => Section::Bitmaps,
                AssetKind::Font => Section::Fonts,
                // Files behind sounds and compositions: Imports lists them.
                AssetKind::Audio | AssetKind::Svg => return None,
            };
            Some(LibraryRow {
                section,
                item: Item::Asset(id),
                name: a.name.clone(),
                detail: file_name(project, id).map(|f| format!("from {f}")).unwrap_or_default(),
            })
        }));
        rows.extend(project.sounds.iter().map(|(&id, sound)| LibraryRow {
            section: if songs::song(project, id).is_some() { Section::Songs } else { Section::Sounds },
            item: Item::Sound(id),
            name: sound.name.clone(),
            detail: sound_detail(project, &sound.sources),
        }));
        rows.extend(project.materials.iter().map(|(&id, m)| LibraryRow {
            section: Section::Materials,
            item: Item::Material(id),
            name: m.name.clone(),
            detail: material_detail(project, id, m),
        }));
        rows.extend(project.director.states.iter().map(|(&id, scene)| LibraryRow {
            section: Section::Scenes,
            item: Item::Scene(id),
            name: scene.name.clone(),
            detail: scenes::detail(project, id),
        }));
        rows.extend(project.actions.iter().map(|(name, bindings)| LibraryRow {
            section: Section::Actions,
            item: Item::Action(name.clone()),
            name: name.clone(),
            detail: actions::detail(bindings),
        }));
        rows.extend(project.clocks.iter().map(|(&id, clock)| LibraryRow {
            section: Section::Clocks,
            item: Item::Clock(id),
            name: clock.name.clone(),
            detail: clocks::detail(project, clock),
        }));
        rows.sort_by(|a, b| {
            a.section.cmp(&b.section).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let inspected = inspected.filter(|item| item.is_in(project));
        LibraryModel { rows, editing: Some(editing), inspected }
    }

    /// Whether `other` has the same rows but for the code files.
    fn only_code_differs(&self, other: &Self) -> bool {
        let rows = |model: &Self| -> Vec<LibraryRow> {
            model.rows.iter().filter(|r| r.section != Section::Code).cloned().collect()
        };
        rows(self) == rows(other)
    }

    /// With the project's code files after everything else, in their order.
    pub fn with_code(mut self, code: &CodeFiles) -> Self {
        self.rows.extend(code.files.iter().map(|file| LibraryRow {
            section: Section::Code,
            item: Item::Code(file.id),
            name: file.name.clone(),
            detail: String::new(),
        }));
        self
    }
}

/// What activating a row edits: compositions only.
pub fn edit_target(row: &LibraryRow) -> Option<CompId> {
    match row.item {
        Item::Composition(c) => Some(c),
        _ => None,
    }
}

/// The model's highlight and edited composition, as the list last showed them.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Applied {
    highlight: Option<Item>,
    editing: Option<CompId>,
}

impl Applied {
    fn of(model: &LibraryModel) -> Self {
        Self { highlight: model.highlight(), editing: model.editing }
    }

    /// The row to select for `model`, with `selected` selected until now: a
    /// new highlight, else what was selected. Nothing once that's gone, so
    /// that another Delete can't take what the user didn't pick: also not
    /// where editing goes on when the edited composition is among `removed`,
    /// what this panel had removed.
    fn select(&self, model: &LibraryModel, selected: Option<Item>, removed: &[Item]) -> Option<Item> {
        let now = Self::of(model);
        let listed = |item: &Item| model.rows.iter().any(|r| r.item == *item);
        let gone = |item: &Item| !listed(item);
        let edited = self.editing.map(Item::Composition);
        // An action goes on being shown under its new name.
        let renamed =
            matches!((&self.highlight, &now.highlight), (Some(Item::Action(_)), Some(Item::Action(_))));
        let changed = if now.editing != self.editing {
            !edited.is_some_and(|c| gone(&c) && removed.contains(&c))
        } else {
            now.highlight != self.highlight && (renamed || !self.highlight.as_ref().is_some_and(gone))
        };
        if changed {
            return now.highlight;
        }
        selected.filter(listed)
    }
}

pub struct Library {
    model: LibraryModel,
    /// The highlight and the edited composition the list last showed. The
    /// highlight is put on the list again only when the model's changes, so a
    /// click or the arrow keys aren't undone.
    applied: RefCell<Applied>,
    /// Set while the list is changed from the model, so its selection
    /// signals aren't taken for clicks.
    quiet: Rc<Cell<bool>>,
    /// The composition whose name is being edited.
    renaming: Option<CompId>,
    /// A model with other code files, for when the renaming ends.
    waiting: Option<LibraryModel>,
    /// The item to unselect in the next view.
    unselect: RefCell<Option<Item>>,
    /// Those being removed, until they're gone.
    removing: RefCell<Vec<Item>>,
}

#[derive(Debug)]
pub enum LibraryMsg {
    SetModel(LibraryModel),
    /// A row was double-clicked.
    DoubleClicked(usize),
    /// A row was clicked (selected).
    Selected(usize),
    /// Delete was pressed on a row.
    Delete(usize),
    /// This item is being removed: if its row is selected, select none.
    Removing(Item),
    /// F2 was pressed on a row.
    RenameRow(usize),
    /// Edit this composition's name in its row.
    StartRename(CompId),
    CommitRename(String),
    CancelRename,
    /// A right-click on a row, or below them all, at this point of the window.
    Menu(Option<usize>, (f32, f32)),
}

#[derive(Debug)]
pub enum LibraryOutput {
    Edit(CompId),
    /// Show this in Properties, or (`None`) stop showing such an item.
    Inspect(Option<Item>),
    NewComposition,
    RenameComposition(CompId, String),
    RemoveComposition(CompId),
    NewMaterial,
    RemoveMaterial(MaterialId),
    /// Edit the composition this scene shows, with the scene in Properties.
    EditScene(StateId),
    NewScene,
    NewSound,
    NewSong,
    /// Open this song in the timeline's place.
    OpenSong(SoundId),
    RemoveSound(SoundId),
    /// Play it.
    Listen(SoundId),
    RemoveScene(StateId),
    NewAction,
    RemoveAction(String),
    NewClock,
    RemoveClock(ClockId),
    /// Remove this bitmap or font.
    RemoveAsset(AssetId),
    /// Open this file in the user's code editor.
    OpenCode(CodeId),
    /// Open the right-click menu for this, at this point of the window.
    Menu(Option<Item>, (f32, f32)),
}

/// What a composition's row carries when it's dragged onto the stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq, glib::Boxed)]
#[boxed_type(name = "BackstageDraggedComposition")]
pub struct Dragged(pub CompId);

pub struct LibraryWidgets {
    list: gtk::ListBox,
    /// What the list was last built from.
    built: Option<(Vec<LibraryRow>, Option<CompId>)>,
    /// Each row's section, for the list's headers.
    sections: Rc<RefCell<Vec<Section>>>,
    /// The composition each row can be dragged onto the stage as, if any.
    drags: Rc<RefCell<Vec<Option<CompId>>>>,
}

impl SimpleComponent for Library {
    type Init = ();
    type Input = LibraryMsg;
    type Output = LibraryOutput;
    type Root = gtk::Box;
    type Widgets = LibraryWidgets;

    fn init_root() -> Self::Root {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("backstage-panel");
        root
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let model = Library {
            model: LibraryModel::default(),
            applied: RefCell::default(),
            quiet: Rc::default(),
            renaming: None,
            waiting: None,
            unselect: RefCell::default(),
            removing: RefCell::default(),
        };
        let heading = gtk::Label::new(Some("Library"));
        heading.set_xalign(0.0);
        heading.set_hexpand(true);
        heading.add_css_class("backstage-panel-title");
        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.add_css_class("flat");
        add.set_tooltip_text(Some("New composition, material, sound, song, scene, action, or clock"));
        let s = sender.clone();
        add.connect_clicked(move |b| {
            let below = context_menu::in_window(b, 0.0, b.height().into());
            s.input(LibraryMsg::Menu(None, below));
        });
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.append(&heading);
        bar.append(&add);
        root.append(&bar);

        let list = gtk::ListBox::new();
        list.set_activate_on_single_click(false);
        // On the second release, so a click then a drag is still a drag: GTK
        // activates a row on the second press. (Enter plays the timeline.)
        let double_click = gtk::GestureClick::new();
        let (s, l) = (sender.clone(), list.clone());
        double_click.connect_released(move |_, clicks, _, y| {
            if clicks == 2
                && let Some(row) = l.row_at_y(y as i32)
            {
                s.input(LibraryMsg::DoubleClicked(row.index() as usize));
            }
            // GTK tells only of a row that wasn't selected, and a song's is
            // while one of its instruments shows.
            if clicks == 1
                && let Some(row) = l.row_at_y(y as i32).filter(|row| row.is_selected())
            {
                s.input(LibraryMsg::Selected(row.index() as usize));
            }
        });
        list.add_controller(double_click);
        let (s, quiet) = (sender.clone(), model.quiet.clone());
        list.connect_row_selected(move |_, row| {
            if let Some(row) = row
                && !quiet.get()
            {
                s.input(LibraryMsg::Selected(row.index() as usize));
            }
        });
        let keys = gtk::EventControllerKey::new();
        let (s, l) = (sender.clone(), list.clone());
        keys.connect_key_pressed(move |_, key, _, _| {
            // While renaming, they edit the name.
            if l.root().and_then(|r| r.focus()).is_some_and(|f| f.is::<gtk::Text>()) {
                return gtk::glib::Propagation::Proceed;
            }
            let msg = match key {
                gdk::Key::Delete | gdk::Key::BackSpace => LibraryMsg::Delete,
                gdk::Key::F2 => LibraryMsg::RenameRow,
                _ => return gtk::glib::Propagation::Proceed,
            };
            // Never the window's, whose Delete is for the stage: with nothing
            // selected (the row was just deleted), they do nothing.
            if let Some(row) = l.selected_row() {
                s.input(msg(row.index() as usize));
            }
            gtk::glib::Propagation::Stop
        });
        list.add_controller(keys);
        let (s, l) = (sender.clone(), list.clone());
        context_menu::on_right_click(&list, move |x, y| {
            let row = l.row_at_y(y as i32);
            if let Some(row) = &row {
                // As a click does.
                row.grab_focus();
                l.select_row(Some(row));
            } else {
                context_menu::drop_focus(&l);
            }
            s.input(LibraryMsg::Menu(row.map(|r| r.index() as usize), context_menu::in_window(&l, x, y)));
        });
        // A composition's row can be dragged onto the stage.
        let drags: Rc<RefCell<Vec<Option<CompId>>>> = Rc::default();
        let drag = gtk::DragSource::new();
        let (l, of) = (list.clone(), drags.clone());
        drag.connect_prepare(move |drag, x, y| {
            let row = l.row_at_y(y as i32)?;
            let comp = (*of.borrow().get(row.index() as usize)?)?;
            // The row goes with the pointer, held where it was pressed.
            let top = row.compute_point(&l, &gtk::graphene::Point::zero())?.y();
            drag.set_icon(Some(&gtk::WidgetPaintable::new(Some(&row))), x as i32, y as i32 - top as i32);
            Some(gdk::ContentProvider::for_value(&Dragged(comp).to_value()))
        });
        list.add_controller(drag);
        // A heading over the first row of each section.
        let sections: Rc<RefCell<Vec<Section>>> = Rc::default();
        let of = sections.clone();
        list.set_header_func(move |row, before| {
            let sections = of.borrow();
            let section = |r: &gtk::ListBoxRow| sections.get(r.index() as usize).copied();
            let this = section(row);
            if this.is_some() && this != before.and_then(section) {
                let heading = gtk::Label::new(this.map(Section::title));
                heading.set_xalign(0.0);
                heading.set_margin_start(8);
                heading.set_margin_top(6);
                heading.add_css_class("dim-label");
                heading.add_css_class("caption-heading");
                row.set_header(Some(&heading));
            } else {
                row.set_header(None::<&gtk::Widget>);
            }
        });
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&list));
        root.append(&scroller);
        ComponentParts { model, widgets: LibraryWidgets { list, built: None, sections, drags } }
    }

    fn update(&mut self, msg: LibraryMsg, sender: ComponentSender<Self>) {
        match msg {
            LibraryMsg::SetModel(model) => {
                // Other programs change the code files at any time: that
                // waits, to leave the name being typed alone.
                self.waiting = None;
                if self.renaming.is_some() && model.only_code_differs(&self.model) {
                    self.waiting = Some(model);
                    return;
                }
                if model.rows != self.model.rows {
                    self.renaming = None;
                }
                self.model = model;
            }
            LibraryMsg::DoubleClicked(i) => {
                let _ = match self.model.rows.get(i).map(|r| &r.item) {
                    Some(Item::Code(file)) => sender.output(LibraryOutput::OpenCode(*file)),
                    Some(Item::Sound(song)) if self.model.is_song(i) => {
                        sender.output(LibraryOutput::OpenSong(*song))
                    }
                    Some(Item::Sound(sound)) => sender.output(LibraryOutput::Listen(*sound)),
                    Some(Item::Scene(scene)) => sender.output(LibraryOutput::EditScene(*scene)),
                    _ => Ok(()),
                };
                // A double-click in the name being edited selects a word.
                let comp = self.model.rows.get(i).and_then(edit_target);
                if let Some(comp) = comp.filter(|c| self.renaming != Some(*c)) {
                    let _ = sender.output(LibraryOutput::Edit(comp));
                }
            }
            LibraryMsg::Selected(i) => {
                if let Some(inspect) = self.model.clicked(i) {
                    // The list already shows this row selected: the app's
                    // answer must not move it.
                    self.model.inspected = inspect.clone();
                    self.applied.replace(Applied::of(&self.model));
                    let _ = sender.output(LibraryOutput::Inspect(inspect));
                }
            }
            LibraryMsg::Delete(i) => {
                let _ = match self.model.rows.get(i).map(|r| r.item.clone()) {
                    Some(Item::Material(id)) => sender.output(LibraryOutput::RemoveMaterial(id)),
                    Some(Item::Composition(id)) => sender.output(LibraryOutput::RemoveComposition(id)),
                    Some(Item::Asset(id)) => sender.output(LibraryOutput::RemoveAsset(id)),
                    Some(Item::Scene(id)) => sender.output(LibraryOutput::RemoveScene(id)),
                    Some(Item::Action(name)) => sender.output(LibraryOutput::RemoveAction(name)),
                    Some(Item::Clock(id)) => sender.output(LibraryOutput::RemoveClock(id)),
                    Some(Item::Sound(id)) => sender.output(LibraryOutput::RemoveSound(id)),
                    Some(Item::Code(_) | Item::Instrument(..)) | None => Ok(()),
                };
            }
            LibraryMsg::Removing(item) => {
                self.unselect.replace(Some(item.clone()));
                self.removing.borrow_mut().push(item);
            }
            LibraryMsg::RenameRow(i) => self.renaming = self.model.rows.get(i).and_then(edit_target),
            LibraryMsg::StartRename(comp) => self.renaming = Some(comp),
            LibraryMsg::CommitRename(name) => {
                // Enter, then the focus leaving, both commit: only the first counts.
                if let Some(comp) = self.renaming.take() {
                    let _ = sender.output(LibraryOutput::RenameComposition(comp, name));
                }
            }
            LibraryMsg::CancelRename => self.renaming = None,
            LibraryMsg::Menu(i, at) => {
                let item = i.and_then(|i| self.model.rows.get(i)).map(|r| r.item.clone());
                let _ = sender.output(LibraryOutput::Menu(item, at));
            }
        }
        if self.renaming.is_none()
            && let Some(model) = self.waiting.take()
        {
            self.model = model;
        }
    }

    fn update_view(&self, w: &mut Self::Widgets, sender: ComponentSender<Self>) {
        self.quiet.set(true);
        let key = (self.model.rows.clone(), self.renaming);
        let rebuilt = w.built.as_ref() != Some(&key);
        let unselect = self.unselect.take();
        // By item: a rebuild can move its row.
        let selected_row = w.list.selected_row().map(|r| r.index());
        let selected = selected_row
            .and_then(|i| w.built.as_ref()?.0.get(i as usize))
            .map(|r| r.item.clone())
            .filter(|item| Some(item) != unselect.as_ref());
        let focus = w.list.root().and_then(|r| r.focus()).filter(|f| f.is_ancestor(&w.list));
        let focused_row = focus.and_then(|f| {
            let row = f.clone().downcast().ok();
            row.or_else(|| f.ancestor(gtk::ListBoxRow::static_type()).and_downcast::<gtk::ListBoxRow>())
        });
        let focused_row = focused_row.map(|r| r.index());
        if rebuilt {
            while let Some(child) = w.list.first_child() {
                w.list.remove(&child);
            }
            *w.sections.borrow_mut() = self.model.rows.iter().map(|r| r.section).collect();
            // A name being edited keeps drags for selecting its text.
            let drags = self.model.rows.iter().map(|r| edit_target(r).filter(|c| self.renaming != Some(*c)));
            *w.drags.borrow_mut() = drags.collect();
            for row in &self.model.rows {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                line.set_margin_start(8);
                line.set_margin_end(8);
                line.set_margin_top(4);
                line.set_margin_bottom(4);
                if self.renaming.is_some() && edit_target(row) == self.renaming {
                    let (s, cancel) = (sender.clone(), sender.clone());
                    line.append(&rename_entry(
                        &row.name,
                        move |name| s.input(LibraryMsg::CommitRename(name)),
                        move || cancel.input(LibraryMsg::CancelRename),
                    ));
                    w.list.append(&line);
                    continue;
                }
                let name = gtk::Label::new(Some(&row.name));
                name.set_hexpand(true);
                name.set_xalign(0.0);
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                let detail = gtk::Label::new(Some(&row.detail));
                detail.add_css_class("dim-label");
                // A long file name leaves the item's own name some room.
                detail.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                line.append(&name);
                line.append(&detail);
                match &row.item {
                    Item::Composition(_) => line.set_tooltip_text(Some(
                        "Drag onto the stage to place it, double-click to edit, F2 to rename",
                    )),
                    Item::Scene(_) => line.set_tooltip_text(Some(
                        "Click to edit in Properties, double-click to edit what it shows",
                    )),
                    Item::Material(_) | Item::Action(_) | Item::Clock(_) => line.set_tooltip_text(Some(
                        "Click to edit in Properties; Delete removes it if nothing uses it",
                    )),
                    Item::Code(_) => line.set_tooltip_text(Some("Double-click to open in your code editor")),
                    // Fonts' names are often too long for the panel.
                    Item::Asset(_) => line.set_tooltip_text(Some(&format!(
                        "{}\nDelete removes it if nothing uses it",
                        row.name
                    ))),
                    Item::Sound(_) if row.section == Section::Songs => line.set_tooltip_text(Some(
                        "Click to edit in Properties, double-click to edit its notes",
                    )),
                    Item::Instrument(..) => {}
                    Item::Sound(_) => line
                        .set_tooltip_text(Some("Click to edit in Properties, double-click to listen to it")),
                }
                w.list.append(&line);
            }
            w.list.invalidate_headers();
            w.built = Some(key);
        }
        // The inspected material, else the edited composition: put on the
        // list when that changes, and otherwise left to the user's clicks
        // and arrow keys.
        let applied = self.applied.replace(Applied::of(&self.model));
        let mut removing = self.removing.borrow_mut();
        let select = applied.select(&self.model, selected, &removing);
        removing.retain(|item| self.model.rows.iter().any(|r| r.item == *item));
        let at = self.model.rows.iter().position(|r| Some(&r.item) == select.as_ref()).map(|i| i as i32);
        // The keys stay in the list: on the selected row, else about where
        // they were.
        if rebuilt && let Some(was) = focused_row {
            let last = self.model.rows.len() as i32 - 1;
            if let Some(row) = w.list.row_at_index(at.unwrap_or(was.min(last))) {
                row.grab_focus();
            }
        }
        if rebuilt || at != selected_row {
            match at.and_then(|i| w.list.row_at_index(i)) {
                Some(row) => w.list.select_row(Some(&row)),
                None => w.list.unselect_all(),
            }
        }
        self.quiet.set(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{Asset, AssetId};

    #[test]
    fn a_rebuilt_list_keeps_the_picked_row_and_a_removed_one_leaves_none() {
        let mut project = sample::bounce();
        let glass = MaterialId::from_raw(1);
        project.materials.insert(glass, Material::new("Glass"));
        let model = |p: &Project, editing, inspected| LibraryModel::build(p, editing, inspected);
        let [stage, ball] = [STAGE, BALL].map(|comp| move || Some(Item::Composition(comp)));

        // The first model, and entering another composition, show the edited one.
        let first = model(&project, STAGE, None);
        assert_eq!(Applied::default().select(&first, None, &[]), stage());
        let editing = Applied::of(&first);
        assert_eq!(editing.select(&model(&project, BALL, None), stage(), &[]), ball());

        // A rename, with another row picked, keeps that row.
        assert_eq!(editing.select(&first, ball(), &[]), ball());

        // A material shown in Properties is picked, and gives the pick back.
        let shown = model(&project, STAGE, Some(Item::Material(glass)));
        assert_eq!(editing.select(&shown, ball(), &[]), Some(Item::Material(glass)));
        let showing = Applied::of(&shown);
        assert_eq!(showing.select(&first, Some(Item::Material(glass)), &[]), stage());

        // Removed, it leaves nothing picked: Delete again would take the
        // edited composition.
        project.materials.clear();
        let without = model(&project, STAGE, None);
        assert_eq!(showing.select(&without, Some(Item::Material(glass)), &[]), None);
        assert_eq!(showing.select(&without, None, &[]), None);
        // As does any other row's item.
        assert_eq!(Applied::of(&without).select(&without, Some(Item::Material(glass)), &[]), None);
    }

    #[test]
    fn removing_the_edited_composition_leaves_no_row_picked() {
        let mut project = sample::bounce();
        let added = CompId::from_raw(0xc1);
        let add = backstage_edit::add_composition(&project, added, backstage_core::NodeId::from_raw(0xc10));
        add.apply(&mut project).unwrap();
        let editing = Applied::of(&LibraryModel::build(&project, added, None));
        project.compositions.remove(&added);
        // Back in the one it was entered from, which a held Delete would take.
        let back = LibraryModel::build(&project, BALL, None);
        assert_eq!(editing.select(&back, None, &[Item::Composition(added)]), None);
        // Gone some other way (an undo, another document), that's shown.
        let ball = Some(Item::Composition(BALL));
        assert_eq!(editing.select(&back, None, &[]), ball);
        // A removal that hasn't happened doesn't stop one being entered.
        let stage = Applied { highlight: Some(Item::Composition(STAGE)), editing: Some(STAGE) };
        assert_eq!(stage.select(&back, None, &[Item::Composition(STAGE)]), ball);
    }

    #[test]
    fn production_items_by_section_with_files_left_to_imports() {
        use backstage_core::{Envelope, Pitch, Sound, Synth, Time, Voice, Wave};
        let mut project = sample::bounce();
        let asset = |name: &str, path: &str, kind| Asset { name: name.into(), path: path.into(), kind };
        let (zap, logo, svg, font) =
            (AssetId::from_raw(2), AssetId::from_raw(1), AssetId::from_raw(3), AssetId::from_raw(4));
        project.assets.insert(zap, asset("zap.wav", "assets/zap.wav", AssetKind::Audio));
        project.assets.insert(logo, asset("Logo", "assets/logo.png", AssetKind::Bitmap));
        project.assets.insert(svg, asset("blinker.svg", "sources/blinker.svg", AssetKind::Svg));
        project.assets.insert(font, asset("Display", "assets/fonts/display.ttf", AssetKind::Font));
        project.compositions.get_mut(&BLINKER).unwrap().source = Some(svg);
        project.sounds.insert(SoundId::from_raw(1), Sound::file("Zap", zap));
        project.sounds.insert(
            SoundId::from_raw(2),
            Sound::synth(
                "blip",
                Synth::voice(Voice::new(
                    Wave::Sine,
                    Pitch::Hz(440.0),
                    Envelope { decay: Time::from_ratio(1, 10), ..Default::default() },
                )),
            ),
        );
        project.validate().unwrap();
        let model = LibraryModel::build(&project, BALL, None);
        let rows: Vec<_> =
            model.rows.iter().map(|r| (r.section, r.name.as_str(), r.detail.as_str())).collect();
        use Section::*;
        assert_eq!(
            rows,
            [
                (Compositions, "Ball", "2 animations"),
                (Compositions, "Blinker", "from blinker.svg"),
                (Compositions, "Stage", "Start scene: Stage"),
                (Bitmaps, "Logo", "from logo.png"),
                (Fonts, "Display", "from display.ttf"),
                (Sounds, "blip", "Synth"),
                (Sounds, "Zap", "from zap.wav"),
                (Scenes, "Stage", "Start scene"),
            ],
            "the WAV and the SVG are files: Imports lists them"
        );
        assert_eq!(model.editing, Some(BALL));
    }

    #[test]
    fn code_files_come_last_and_arent_edited_here() {
        let dir = std::env::temp_dir().join(format!("backstage-library-code-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/a")).unwrap();
        for file in ["Cargo.toml", "src/main.rs", "src/a/b.rs"] {
            std::fs::write(dir.join(file), "").unwrap();
        }
        let code = CodeFiles::list(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        let without = LibraryModel::build(&sample::bounce(), STAGE, None);
        let model = without.clone().with_code(&code);
        let (before, files) = model.rows.split_at(without.rows.len());
        assert_eq!(before, without.rows);
        assert!(model.only_code_differs(&without));
        let mut renamed = sample::bounce();
        renamed.compositions.get_mut(&BALL).unwrap().name = "Other".into();
        assert!(!LibraryModel::build(&renamed, STAGE, None).only_code_differs(&model));
        let names: Vec<_> = files.iter().map(|r| (r.section.title(), r.name.as_str())).collect();
        assert_eq!(names, [("src", "main.rs"), ("src", "a/b.rs")]);
        assert_eq!(files[1].item, Item::Code(code.files[1].id));
        assert_eq!(edit_target(&files[0]), None);
    }

    #[test]
    fn scenes_are_marked_start_first() {
        use backstage_core::{StateId, project::Scene};
        let mut project = sample::bounce();
        let scene = |name: &str, comp| Scene::new(name, comp);
        project.director.states.insert(StateId::from_raw(1), scene("Title", BALL));
        project.director.states.insert(StateId::from_raw(2), scene("Attract", BALL));
        project.director.states.insert(StateId::from_raw(3), scene("Bonus", STAGE));
        let model = LibraryModel::build(&project, STAGE, None);
        let detail = |name: &str| model.rows.iter().find(|r| r.name == name).unwrap().detail.clone();
        assert_eq!(detail("Ball"), "Scene: Attract, Title");
        assert_eq!(detail("Stage"), "Start scene: Stage, Bonus");
        assert_eq!(detail("Blinker"), "1 animation");
    }

    #[test]
    fn only_compositions_can_be_edited() {
        let project = sample::bounce();
        let model = LibraryModel::build(&project, STAGE, None);
        let comps: Vec<_> = model.rows.iter().filter_map(edit_target).collect();
        assert_eq!(comps, [BALL, BLINKER, STAGE]);
        let asset = LibraryRow {
            section: Section::Bitmaps,
            item: Item::Asset(AssetId::from_raw(1)),
            name: "a".into(),
            detail: String::new(),
        };
        assert_eq!(edit_target(&asset), None);
    }

    #[test]
    fn materials_are_listed_by_kind_and_use() {
        let mut project = sample::lit();
        let chrome = MaterialId::from_raw(0x9100_00ff);
        project.materials.insert(chrome, Material::new("chrome"));
        let model = LibraryModel::build(&project, STAGE, Some(Item::Material(GLASS)));
        let rows: Vec<_> = model
            .rows
            .iter()
            .filter(|r| r.section == Section::Materials)
            .map(|r| (r.item.clone(), r.name.as_str(), r.detail.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                (Item::Material(chrome), "chrome", "Matte · unused"),
                (Item::Material(GLASS), "glass", "Glass · 2 uses"),
                (Item::Material(GLOSS), "gloss", "Glossy · 1 use"),
                (Item::Material(GLOW), "glow", "Emissive · 5 uses"),
            ]
        );
        assert_eq!(model.inspected, Some(Item::Material(GLASS)));
        assert_eq!(edit_target(&model.rows[3]), None, "materials aren't opened like compositions");
        let gone = LibraryModel::build(&project, STAGE, Some(Item::Material(MaterialId::from_raw(1))));
        assert_eq!(gone.inspected, None, "a removed material isn't inspected");
    }

    #[test]
    fn clicks_show_a_material_or_let_it_go() {
        let project = sample::lit();
        let model = LibraryModel::build(&project, STAGE, None);
        let row = |item: Item| model.rows.iter().position(|r| r.item == item).unwrap();
        assert_eq!(model.highlight(), Some(Item::Composition(STAGE)));
        assert_eq!(model.clicked(row(Item::Material(GLASS))), Some(Some(Item::Material(GLASS))));
        assert_eq!(model.clicked(row(Item::Composition(BALL))), None, "nothing to let go");

        let model = LibraryModel::build(&project, STAGE, Some(Item::Material(GLASS)));
        let row = |item: Item| model.rows.iter().position(|r| r.item == item).unwrap();
        assert_eq!(model.highlight(), Some(Item::Material(GLASS)));
        assert_eq!(model.clicked(row(Item::Material(GLASS))), None, "already shown");
        assert_eq!(model.clicked(row(Item::Material(GLOW))), Some(Some(Item::Material(GLOW))));
        assert_eq!(model.clicked(row(Item::Composition(BALL))), Some(None), "another row lets it go");
        assert_eq!(model.clicked(99), None);
    }

    #[test]
    fn scenes_actions_and_clocks_are_listed_and_shown_in_properties() {
        use backstage_core::{Binding, ClockDef, input::Key};
        let mut project = sample::bounce();
        let play = ClockId::from_raw(1);
        project.actions.insert("launch".into(), vec![Binding::Key(Key::Space)]);
        project.actions.insert("Aim".into(), vec![]);
        project.clocks.insert(play, ClockDef::new("play"));
        let launch = Item::Action("launch".into());
        let model = LibraryModel::build(&project, STAGE, Some(launch.clone()));
        let rows = model.rows.iter().filter(|r| r.section >= Section::Actions);
        let rows: Vec<_> = rows.map(|r| (r.section, r.name.as_str(), r.detail.as_str())).collect();
        assert_eq!(
            rows,
            [
                (Section::Actions, "Aim", "No keys"),
                (Section::Actions, "launch", "Space"),
                (Section::Clocks, "play", "Real time"),
            ]
        );
        assert_eq!(model.highlight(), Some(launch));
        let row = |item: Item| model.rows.iter().position(|r| r.item == item).unwrap();
        let start = Item::Scene(project.director.start);
        assert_eq!(model.rows[row(start.clone())].detail, "Start scene");
        assert_eq!(model.clicked(row(start.clone())), Some(Some(start)));
        assert_eq!(model.clicked(row(Item::Clock(play))), Some(Some(Item::Clock(play))));
        let gone = LibraryModel::build(&project, STAGE, Some(Item::Action("stop".into())));
        assert_eq!(gone.inspected, None);

        let shown = Applied::of(&model);
        let keys = project.actions.remove("launch").unwrap();
        let removed = LibraryModel::build(&project, STAGE, None);
        assert_eq!(shown.select(&removed, model.highlight(), &[]), None);
        project.actions.insert("serve".into(), keys);
        let serve = Some(Item::Action("serve".into()));
        let renamed = LibraryModel::build(&project, STAGE, serve.clone());
        assert_eq!(shown.select(&renamed, model.highlight(), &[]), serve, "still picked");
    }
}
