//! The Imports panel: the files the project was given, as files. Each row
//! is one asset's path, its kind and size, whether published games carry
//! it ("ships") or only the editor keeps it ("source"), and what uses it.
//! The things made from these files (compositions, bitmaps, fonts,
//! sounds) are the Library's ([`crate::library`]).

use backstage_core::{AssetFiles, AssetId, AssetKind, NodeKind, Project, SoundSource};
use backstage_edit::{Command, Entry};
use gtk::prelude::*;
use relm4::prelude::*;

#[derive(Debug, Clone, PartialEq)]
pub struct ImportRow {
    pub asset: AssetId,
    /// Relative to the project folder, with `/`.
    pub path: String,
    pub kind: AssetKind,
    /// Its bytes' length, if the editor holds them.
    pub size: Option<usize>,
    /// Published movies carry it; otherwise it's a source only the editor keeps.
    pub ships: bool,
    /// What uses it: "Brick (composition)", "Score in Stage", "Zap (sound)".
    pub used_by: Vec<String>,
}

impl ImportRow {
    /// The line under the path: "SVG · 2.1 KB · source · Brick (composition)".
    pub fn detail(&self) -> String {
        let kind = match self.kind {
            AssetKind::Bitmap => "Bitmap",
            AssetKind::Font => "Font",
            AssetKind::Audio => "Audio",
            AssetKind::Svg => "SVG",
        };
        let mut parts = vec![kind.to_owned()];
        if let Some(size) = self.size {
            parts.push(human_size(size));
        }
        parts.push(if self.ships { "ships" } else { "source" }.to_owned());
        parts.push(if self.used_by.is_empty() { "unused".to_owned() } else { self.used_by.join(", ") });
        parts.join(" · ")
    }
}

pub(crate) fn human_size(bytes: usize) -> String {
    match bytes {
        b if b < 1024 => format!("{b} B"),
        b if b < 1024 * 1024 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{:.1} MB", b as f64 / (1024.0 * 1024.0)),
    }
}

/// Everything that uses `asset`, by name, in a stable order. Two of the same
/// name are both there.
fn uses(project: &Project, asset: AssetId) -> Vec<String> {
    let mut users = Vec::new();
    for c in project.compositions.values() {
        if c.source == Some(asset) {
            users.push(format!("{} (composition)", c.name));
        }
        for n in c.nodes.values() {
            let uses = match &n.kind {
                NodeKind::Bitmap(a) => *a == asset,
                NodeKind::Text(t) => t.font == asset,
                _ => false,
            };
            if uses {
                users.push(format!("{} in {}", n.name, c.name));
            }
        }
    }
    for sound in project.sounds.values() {
        if sound.sources.iter().any(|s| matches!(s, SoundSource::File(a) if *a == asset)) {
            users.push(format!("{} (sound)", sound.name));
        }
    }
    users.sort();
    users
}

/// Removes asset `id`, or explains why it can't: it's missing, or something
/// uses it.
pub fn remove_asset(project: &Project, id: AssetId) -> Result<Entry, String> {
    let asset = project.assets.get(&id).ok_or("That file is gone")?;
    match uses(project, id).as_slice() {
        [] => Ok(Entry::Do(Command::RemoveAsset(id))),
        [one] => Err(format!("“{}” is used by {one}", asset.name)),
        [one, more @ ..] => Err(format!("“{}” is used by {one} and {} more", asset.name, more.len())),
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ImportsModel {
    /// By path.
    pub rows: Vec<ImportRow>,
}

impl ImportsModel {
    pub fn build(project: &Project, files: &AssetFiles) -> Self {
        let mut rows: Vec<_> = project
            .assets
            .iter()
            .map(|(&id, a)| ImportRow {
                asset: id,
                path: backstage_core::portable_path::to_portable(&a.path)
                    .unwrap_or_else(|| a.path.display().to_string()),
                kind: a.kind,
                size: files.get(id).map(<[u8]>::len),
                ships: a.kind.ships(),
                used_by: {
                    let mut names = uses(project, id);
                    names.dedup();
                    names
                },
            })
            .collect();
        rows.sort_by(|a, b| a.path.cmp(&b.path));
        ImportsModel { rows }
    }
}

pub struct Imports {
    model: ImportsModel,
}

#[derive(Debug)]
pub enum ImportsMsg {
    SetModel(ImportsModel),
}

pub struct ImportsWidgets {
    list: gtk::ListBox,
    empty: gtk::Label,
    built: Option<Vec<ImportRow>>,
}

impl SimpleComponent for Imports {
    type Init = ();
    type Input = ImportsMsg;
    type Output = ();
    type Root = gtk::Box;
    type Widgets = ImportsWidgets;

    fn init_root() -> Self::Root {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("backstage-panel");
        root
    }

    fn init(_: (), root: Self::Root, _sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let heading = gtk::Label::new(Some("Imports"));
        heading.set_xalign(0.0);
        heading.add_css_class("backstage-panel-title");
        root.append(&heading);
        let empty = gtk::Label::new(Some("No imported files (File → Import…)"));
        empty.add_css_class("dim-label");
        empty.set_xalign(0.0);
        empty.set_margin_start(8);
        empty.set_margin_end(8);
        empty.set_margin_top(4);
        empty.set_wrap(true);
        root.append(&empty);
        let list = gtk::ListBox::new();
        list.set_selection_mode(gtk::SelectionMode::None);
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&list));
        root.append(&scroller);
        ComponentParts {
            model: Imports { model: ImportsModel::default() },
            widgets: ImportsWidgets { list, empty, built: None },
        }
    }

    fn update(&mut self, msg: ImportsMsg, _sender: ComponentSender<Self>) {
        match msg {
            ImportsMsg::SetModel(model) => self.model = model,
        }
    }

    fn update_view(&self, w: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        w.empty.set_visible(self.model.rows.is_empty());
        if w.built.as_ref() == Some(&self.model.rows) {
            return;
        }
        while let Some(child) = w.list.first_child() {
            w.list.remove(&child);
        }
        for row in &self.model.rows {
            let line = gtk::Box::new(gtk::Orientation::Vertical, 0);
            line.set_margin_start(8);
            line.set_margin_end(8);
            line.set_margin_top(3);
            line.set_margin_bottom(3);
            let path = gtk::Label::new(Some(&row.path));
            path.set_xalign(0.0);
            path.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            let detail = gtk::Label::new(Some(&row.detail()));
            detail.set_xalign(0.0);
            detail.set_ellipsize(gtk::pango::EllipsizeMode::End);
            detail.add_css_class("dim-label");
            detail.add_css_class("caption");
            line.append(&path);
            line.append(&detail);
            line.set_tooltip_text(Some(&format!("{}\n{}", row.path, row.detail())));
            w.list.append(&line);
        }
        w.built = Some(self.model.rows.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{Asset, Sound, SoundId};

    #[test]
    fn files_by_path_with_what_ships_and_what_uses_them() {
        let mut project = sample::bounce();
        let asset = |name: &str, path: &str, kind| Asset { name: name.into(), path: path.into(), kind };
        let (zap, svg, spare) = (AssetId::from_raw(1), AssetId::from_raw(2), AssetId::from_raw(3));
        project.assets.insert(zap, asset("zap.wav", "assets/zap.wav", AssetKind::Audio));
        project.assets.insert(svg, asset("blinker.svg", "sources/blinker.svg", AssetKind::Svg));
        project.assets.insert(spare, asset("Logo", "assets/logo.png", AssetKind::Bitmap));
        project.compositions.get_mut(&BLINKER).unwrap().source = Some(svg);
        project.sounds.insert(SoundId::from_raw(1), Sound::file("Zap", zap));
        project.validate().unwrap();
        let mut files = AssetFiles::new();
        files.insert(svg, vec![0u8; 2150]);

        let model = ImportsModel::build(&project, &files);
        let rows: Vec<_> = model.rows.iter().map(|r| (r.path.as_str(), r.detail())).collect();
        assert_eq!(
            rows,
            [
                ("assets/logo.png", "Bitmap · ships · unused".to_owned()),
                ("assets/zap.wav", "Audio · ships · Zap (sound)".to_owned()),
                ("sources/blinker.svg", "SVG · 2.1 KB · source · Blinker (composition)".to_owned()),
            ]
        );
    }

    #[test]
    fn a_file_is_removed_only_once_nothing_uses_it() {
        use backstage_core::{Color, Node, NodeId, Text};
        let mut project = sample::bounce();
        let font = AssetId::from_raw(0xf0);
        let path = "assets/fonts/display.ttf".into();
        let asset = Asset { name: "Display".into(), path, kind: AssetKind::Font };
        assert!(remove_asset(&project, font).is_err());
        project.assets.insert(font, asset);
        let unused = project.clone();
        for (n, name) in ["Score", "Score"].into_iter().enumerate() {
            let id = NodeId::from_raw(0xe0 + n as u64);
            let text = Text::new("12", font, 20.0, Color::BLACK);
            let stage = project.compositions.get_mut(&STAGE).unwrap();
            stage.nodes.insert(id, Node::new(name, NodeKind::Text(text)));
            stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(id);
            let why = remove_asset(&project, font).unwrap_err();
            assert_eq!(why.contains("and 1 more"), n == 1, "{why}");
            assert!(why.contains("“Display”") && why.contains("Score in Stage"), "{why}");
        }
        let Entry::Do(command) = remove_asset(&unused, font).unwrap() else { panic!() };
        let mut removed = unused;
        command.apply(&mut removed).unwrap();
        assert!(removed.assets.is_empty());
    }

    #[test]
    fn sizes_read_like_a_file_manager() {
        assert_eq!(human_size(12), "12 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(3 * 1024 * 1024), "3.0 MB");
    }
}
