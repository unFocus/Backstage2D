//! The Library panel: what the project is made of, the things you place
//! or assign by name: compositions, materials, bitmaps, fonts, and sounds. The files
//! they come from are the Imports panel's ([`crate::imports`]): an
//! imported SVG is a composition here and a source file there.
//! Double-click (or Enter on) a composition to edit it; the one being
//! edited is highlighted. Click a material to show it in Properties; +
//! adds one, and Delete removes an unused one. Other items are listed but
//! can't be opened yet.

use crate::context_menu;
use backstage_core::{AssetId, AssetKind, CompId, Material, MaterialId, Project, SoundId, SoundSource};
use gtk::prelude::*;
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
}

impl Section {
    pub fn title(self) -> &'static str {
        match self {
            Section::Compositions => "Compositions",
            Section::Materials => "Materials",
            Section::Bitmaps => "Bitmaps",
            Section::Fonts => "Fonts",
            Section::Sounds => "Sounds",
        }
    }
}

/// What a library row stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Composition(CompId),
    /// A bitmap or a font: the asset itself is the item.
    Asset(AssetId),
    Sound(SoundId),
    Material(MaterialId),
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
    /// The material shown in Properties, highlighted in its place.
    pub inspected: Option<MaterialId>,
}

impl LibraryModel {
    /// The row to highlight: the inspected material, else the edited
    /// composition.
    pub fn highlight(&self) -> Option<Item> {
        match (self.inspected, self.editing) {
            (Some(m), _) => Some(Item::Material(m)),
            (None, Some(c)) => Some(Item::Composition(c)),
            (None, None) => None,
        }
    }

    /// What clicking row `i` asks of the app: to show a material, to stop
    /// showing one (any other row), or nothing.
    pub fn clicked(&self, i: usize) -> Option<Option<MaterialId>> {
        match self.rows.get(i)?.item {
            Item::Material(id) => (self.inspected != Some(id)).then_some(Some(id)),
            _ => self.inspected.is_some().then_some(None),
        }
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

/// What a sound is made of: "from zap.wav", "Synth", "Song", or how many
/// variations it picks from.
fn sound_detail(project: &Project, sources: &[SoundSource]) -> String {
    match sources {
        [] => "Silent".to_owned(),
        [SoundSource::File(a)] => {
            file_name(project, *a).map_or_else(|| "File".to_owned(), |f| format!("from {f}"))
        }
        [SoundSource::Synth(_)] => "Synth".to_owned(),
        [SoundSource::Song(_)] => "Song".to_owned(),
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
    pub fn build(project: &Project, editing: CompId, inspected: Option<MaterialId>) -> Self {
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
            section: Section::Sounds,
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
        rows.sort_by(|a, b| {
            a.section.cmp(&b.section).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let inspected = inspected.filter(|id| project.materials.contains_key(id));
        LibraryModel { rows, editing: Some(editing), inspected }
    }
}

/// What activating a row edits: compositions only.
pub fn edit_target(row: &LibraryRow) -> Option<CompId> {
    match row.item {
        Item::Composition(c) => Some(c),
        Item::Asset(_) | Item::Sound(_) | Item::Material(_) => None,
    }
}

pub struct Library {
    model: LibraryModel,
    /// The highlight last put on the list. It's put again only when the
    /// model's changes, so a click or the arrow keys aren't undone.
    applied: Cell<Option<Item>>,
    /// Set while the list is changed from the model, so its selection
    /// signals aren't taken for clicks.
    quiet: Rc<Cell<bool>>,
}

#[derive(Debug)]
pub enum LibraryMsg {
    SetModel(LibraryModel),
    /// A row was double-clicked or activated with Enter.
    Activated(usize),
    /// A row was clicked (selected).
    Selected(usize),
    /// Delete was pressed on a row.
    Delete(usize),
    NewMaterial,
    /// A right-click on a row, or below them all, at this point of the window.
    Menu(Option<usize>, (f32, f32)),
}

#[derive(Debug)]
pub enum LibraryOutput {
    Edit(CompId),
    /// Show this material in Properties, or (`None`) stop showing one.
    Inspect(Option<MaterialId>),
    NewMaterial,
    RemoveMaterial(MaterialId),
    /// Open the right-click menu for this, at this point of the window.
    Menu(Option<Item>, (f32, f32)),
}

pub struct LibraryWidgets {
    list: gtk::ListBox,
    built: Option<Vec<LibraryRow>>,
    /// Each row's section, for the list's headers.
    sections: Rc<RefCell<Vec<Section>>>,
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
        let model =
            Library { model: LibraryModel::default(), applied: Cell::default(), quiet: Rc::default() };
        let heading = gtk::Label::new(Some("Library"));
        heading.set_xalign(0.0);
        heading.set_hexpand(true);
        heading.add_css_class("backstage-panel-title");
        let add = gtk::Button::from_icon_name("list-add-symbolic");
        add.add_css_class("flat");
        add.set_tooltip_text(Some("New material"));
        let s = sender.clone();
        add.connect_clicked(move |_| s.input(LibraryMsg::NewMaterial));
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bar.append(&heading);
        bar.append(&add);
        root.append(&bar);

        let list = gtk::ListBox::new();
        list.set_activate_on_single_click(false);
        let (s, quiet) = (sender.clone(), model.quiet.clone());
        list.connect_row_activated(move |_, row| {
            if !quiet.get() {
                s.input(LibraryMsg::Activated(row.index() as usize));
            }
        });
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
            if matches!(key, gtk::gdk::Key::Delete | gtk::gdk::Key::BackSpace)
                && let Some(row) = l.selected_row()
            {
                s.input(LibraryMsg::Delete(row.index() as usize));
                return gtk::glib::Propagation::Stop;
            }
            gtk::glib::Propagation::Proceed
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
        ComponentParts { model, widgets: LibraryWidgets { list, built: None, sections } }
    }

    fn update(&mut self, msg: LibraryMsg, sender: ComponentSender<Self>) {
        match msg {
            LibraryMsg::SetModel(model) => self.model = model,
            LibraryMsg::Activated(i) => {
                if let Some(comp) = self.model.rows.get(i).and_then(edit_target) {
                    let _ = sender.output(LibraryOutput::Edit(comp));
                }
            }
            LibraryMsg::Selected(i) => {
                if let Some(inspect) = self.model.clicked(i) {
                    // The list already shows this row selected: the app's
                    // answer must not move it.
                    self.model.inspected = inspect;
                    self.applied.set(self.model.highlight());
                    let _ = sender.output(LibraryOutput::Inspect(inspect));
                }
            }
            LibraryMsg::Delete(i) => {
                if let Some(Item::Material(id)) = self.model.rows.get(i).map(|r| r.item) {
                    let _ = sender.output(LibraryOutput::RemoveMaterial(id));
                }
            }
            LibraryMsg::NewMaterial => {
                let _ = sender.output(LibraryOutput::NewMaterial);
            }
            LibraryMsg::Menu(i, at) => {
                let item = i.and_then(|i| self.model.rows.get(i)).map(|r| r.item);
                let _ = sender.output(LibraryOutput::Menu(item, at));
            }
        }
    }

    fn update_view(&self, w: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        self.quiet.set(true);
        let rebuilt = w.built.as_ref() != Some(&self.model.rows);
        if rebuilt {
            while let Some(child) = w.list.first_child() {
                w.list.remove(&child);
            }
            *w.sections.borrow_mut() = self.model.rows.iter().map(|r| r.section).collect();
            for row in &self.model.rows {
                let line = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                line.set_margin_start(8);
                line.set_margin_end(8);
                line.set_margin_top(4);
                line.set_margin_bottom(4);
                let name = gtk::Label::new(Some(&row.name));
                name.set_hexpand(true);
                name.set_xalign(0.0);
                name.set_ellipsize(gtk::pango::EllipsizeMode::End);
                let detail = gtk::Label::new(Some(&row.detail));
                detail.add_css_class("dim-label");
                line.append(&name);
                line.append(&detail);
                match row.item {
                    Item::Composition(_) => line.set_tooltip_text(Some("Double-click to edit")),
                    Item::Material(_) => line.set_tooltip_text(Some(
                        "Click to edit in Properties; Delete removes it if nothing uses it",
                    )),
                    Item::Asset(_) | Item::Sound(_) => {}
                }
                w.list.append(&line);
            }
            w.list.invalidate_headers();
            w.built = Some(self.model.rows.clone());
        }
        // The inspected material, else the edited composition: put on the
        // list when that changes (or the rows were rebuilt), and otherwise
        // left to the user's clicks and arrow keys.
        let highlight = self.model.highlight();
        if rebuilt || highlight != self.applied.get() {
            self.applied.set(highlight);
            let at = self.model.rows.iter().position(|r| Some(r.item) == highlight);
            match at.and_then(|i| w.list.row_at_index(i as i32)) {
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
            ],
            "the WAV and the SVG are files: Imports lists them"
        );
        assert_eq!(model.editing, Some(BALL));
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
        let model = LibraryModel::build(&project, STAGE, Some(GLASS));
        let rows: Vec<_> = model
            .rows
            .iter()
            .filter(|r| r.section == Section::Materials)
            .map(|r| (r.item, r.name.as_str(), r.detail.as_str()))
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
        assert_eq!(model.inspected, Some(GLASS));
        assert_eq!(edit_target(&model.rows[3]), None, "materials aren't opened like compositions");
        let gone = LibraryModel::build(&project, STAGE, Some(MaterialId::from_raw(1)));
        assert_eq!(gone.inspected, None, "a removed material isn't inspected");
    }

    #[test]
    fn clicks_show_a_material_or_let_it_go() {
        let project = sample::lit();
        let model = LibraryModel::build(&project, STAGE, None);
        let row = |item: Item| model.rows.iter().position(|r| r.item == item).unwrap();
        assert_eq!(model.highlight(), Some(Item::Composition(STAGE)));
        assert_eq!(model.clicked(row(Item::Material(GLASS))), Some(Some(GLASS)));
        assert_eq!(model.clicked(row(Item::Composition(BALL))), None, "nothing to let go");

        let model = LibraryModel::build(&project, STAGE, Some(GLASS));
        let row = |item: Item| model.rows.iter().position(|r| r.item == item).unwrap();
        assert_eq!(model.highlight(), Some(Item::Material(GLASS)));
        assert_eq!(model.clicked(row(Item::Material(GLASS))), None, "already shown");
        assert_eq!(model.clicked(row(Item::Material(GLOW))), Some(Some(GLOW)));
        assert_eq!(model.clicked(row(Item::Composition(BALL))), Some(None), "another row lets it go");
        assert_eq!(model.clicked(99), None);
    }
}
