//! File → Import… (Ctrl+R): an SVG becomes a composition in the Library,
//! and one instance of it goes on top of the edited composition, as
//! Flash's Import to Stage did. The file itself is kept as a source asset
//! (`AssetKind::Svg`), which publishing leaves out. A font is an asset by
//! itself, for texts to use. Pure: the app reads the file, sends its bytes
//! (`WorkingCopy::put_assets`), then submits the entry.

use crate::fonts;
use backstage_core::{
    Asset, AssetFiles, AssetId, AssetKind, CompId, Instance, Node, NodeId, NodeKind, Project, TimeMode,
};
use backstage_edit::{Command, Entry};
use backstage_svg::Warning;
use std::path::{Path, PathBuf};

/// Where imported files are kept in a project folder.
pub const SOURCES_DIR: &str = "sources";

/// Where a project folder's fonts are. They ship, so they aren't sources.
pub const FONTS_DIR: &str = "assets/fonts";

/// New IDs for one import. The app draws them at random; tests count.
pub struct Ids<'a> {
    pub asset: AssetId,
    pub comp: CompId,
    pub placed: NodeId,
    pub nodes: &'a mut dyn FnMut() -> NodeId,
}

#[derive(Debug)]
pub struct Import {
    /// The file's bytes, to send before the entry.
    pub files: AssetFiles,
    /// One batch: the source asset, the composition, and the instance.
    pub entry: Entry,
    /// The composition made from the file.
    pub comp: CompId,
    /// The instance placed on the edited composition.
    pub placed: NodeId,
    /// What the import dropped or drew differently.
    pub warnings: Vec<Warning>,
}

/// Imports `bytes`, the file `file_name`, into `project`, placing it on top
/// of composition `edited`.
pub fn import_entry(
    project: &Project,
    edited: CompId,
    bytes: &[u8],
    file_name: &str,
    ids: Ids,
) -> Result<Import, String> {
    let target = project.compositions.get(&edited).ok_or("nothing is being edited")?;
    let file = Path::new(file_name);
    let stem = file.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("Imported");
    let extension = file.extension().and_then(|s| s.to_str()).unwrap_or("svg").to_lowercase();

    let name = unique(stem, |n| project.compositions.values().any(|c| c.name == n));
    let path = free_path(project, SOURCES_DIR, stem, &extension);

    let svg = backstage_svg::import(bytes, &name).map_err(|e| e.to_string())?;
    let warnings = svg.warnings.clone();
    let mut comp = svg.into_composition(ids.comp, (ids.nodes)(), &mut *ids.nodes);
    comp.source = Some(ids.asset);

    let asset_name =
        path.file_name().map_or_else(|| file_name.to_owned(), |n| n.to_string_lossy().into_owned());
    let asset = Asset { name: asset_name, path, kind: AssetKind::Svg };
    let instance = Instance::new(ids.comp, TimeMode::Free { animation: None });
    let placed = Node::new(name, NodeKind::Instance(instance));
    let entry = Entry::Do(Command::Batch(vec![
        Command::AddAsset { id: ids.asset, asset },
        Command::AddComposition(Box::new(comp)),
        Command::AddNode {
            comp: edited,
            parent: target.root,
            index: target.nodes[&target.root].children.len(),
            id: ids.placed,
            node: Box::new(placed),
        },
    ]));
    let mut files = AssetFiles::new();
    files.insert(ids.asset, bytes);
    Ok(Import { files, entry, comp: ids.comp, placed: ids.placed, warnings })
}

#[derive(Debug)]
pub struct FontImport {
    /// The file's bytes, to send before the entry.
    pub files: AssetFiles,
    /// Declares the font.
    pub entry: Entry,
    /// What the Library calls it.
    pub name: String,
    /// Why games might not be free to carry it.
    pub warning: Option<String>,
}

/// Imports `bytes`, the font file `file_name`, into `project` as asset `id`.
/// Nothing is placed: texts pick it by name.
pub fn font_entry(
    project: &Project,
    assets: &AssetFiles,
    bytes: &[u8],
    file_name: &str,
    id: AssetId,
) -> Result<FontImport, String> {
    let info = fonts::read(bytes)?;
    let same = |(a, asset): (&AssetId, &Asset)| {
        (asset.kind == AssetKind::Font && assets.get(*a) == Some(bytes)).then(|| asset.name.clone())
    };
    if let Some(name) = project.assets.iter().find_map(same) {
        return Err(format!("it's already in the Library, as “{name}”"));
    }
    let file = Path::new(file_name);
    let stem = file.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty()).unwrap_or("font");
    let extension = file.extension().and_then(|s| s.to_str()).unwrap_or("ttf").to_lowercase();
    let path = free_path(project, FONTS_DIR, stem, &extension);

    let name = if info.name.is_empty() { stem } else { &info.name };
    let name = unique(name, |n| project.assets.values().any(|a| a.kind == AssetKind::Font && a.name == n));
    let warning = info.restriction.map(|why| {
        format!(
            "“{name}” says it {why}. Published games carry their fonts, so check its licence before you publish."
        )
    });
    let asset = Asset { name: name.clone(), path, kind: AssetKind::Font };
    let mut files = AssetFiles::new();
    files.insert(id, bytes);
    Ok(FontImport { files, entry: Entry::Do(Command::AddAsset { id, asset }), name, warning })
}

/// Where in `dir` to keep a file named `stem`: under that name, but for the
/// characters some systems' file names can't have, and a number if another
/// asset has it. Names that differ only in case are one file on macOS and
/// Windows.
fn free_path(project: &Project, dir: &str, stem: &str, extension: &str) -> PathBuf {
    let stem = stem.replace(|c: char| c.is_control() || r#"\/:*?"<>|"#.contains(c), "-");
    let path = |n: &str| PathBuf::from(dir).join(format!("{n}.{extension}"));
    let folded = |p: &Path| p.to_string_lossy().to_lowercase();
    let taken = |n: &str| project.assets.values().any(|a| folded(&a.path) == folded(&path(n)));
    path(&unique(&stem, taken))
}

/// `name`, or `name 2`, `name 3`… : the first that isn't `taken`.
fn unique(name: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(name) {
        return name.to_owned();
    }
    (2..).map(|n| format!("{name} {n}")).find(|n| !taken(n)).expect("some number is free")
}

/// What to tell the user about an import's warnings, if anything.
pub fn warnings_text(warnings: &[Warning]) -> Option<String> {
    (!warnings.is_empty()).then(|| warnings.iter().map(|w| format!("• {w}")).collect::<Vec<_>>().join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::NodeKind;
    use backstage_core::sample::{self, ids::*};
    use backstage_edit::Document;

    const ART: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20">
        <g id="body"><rect id="slab" width="40" height="20" fill="#888"/></g>
        <text>dropped</text>
    </svg>"##;

    fn run(project: &Project, edited: CompId, file_name: &str, seed: u64) -> Import {
        let mut next = seed << 8;
        let mut nodes = || {
            next += 1;
            NodeId::from_raw(next)
        };
        let ids = Ids {
            asset: AssetId::from_raw(seed),
            comp: CompId::from_raw(seed),
            placed: NodeId::from_raw(seed << 4),
            nodes: &mut nodes,
        };
        import_entry(project, edited, ART, file_name, ids).unwrap()
    }

    #[test]
    fn an_import_adds_the_source_a_composition_and_an_instance_on_top() {
        let original = sample::bounce();
        let import = run(&original, STAGE, "Paddle.svg", 0x51);
        let mut doc = Document::new(original.clone());
        doc.apply(&import.entry).unwrap();
        let p = doc.project();

        let asset = &p.assets[&AssetId::from_raw(0x51)];
        assert_eq!((asset.name.as_str(), asset.kind), ("Paddle.svg", AssetKind::Svg));
        assert_eq!(asset.path, Path::new("sources/Paddle.svg"));
        assert_eq!(import.files.get(AssetId::from_raw(0x51)), Some(ART));

        let comp = &p.compositions[&import.comp];
        assert_eq!(comp.name, "Paddle");
        assert_eq!(comp.source, Some(AssetId::from_raw(0x51)));
        assert_eq!(comp.nodes.len(), 3, "root, body, slab");

        let stage = &p.compositions[&STAGE];
        assert_eq!(stage.nodes[&STAGE_ROOT].children.last(), Some(&import.placed));
        let NodeKind::Instance(i) = &stage.nodes[&import.placed].kind else { panic!() };
        assert_eq!(i.comp, import.comp);
        assert_eq!(stage.nodes[&import.placed].name, "Paddle");

        assert_eq!(warnings_text(&import.warnings).unwrap(), "• 1 text element dropped (text needs a font)");

        // One undo takes it all back.
        doc.apply(&Entry::Undo).unwrap();
        assert_eq!(doc.project(), &original);
    }

    #[test]
    fn names_and_paths_are_made_unique() {
        let mut doc = Document::new(sample::bounce());
        let first = run(doc.project(), STAGE, "ball.svg", 0x61);
        doc.apply(&first.entry).unwrap();
        // "Ball" is the sample's; names compare exactly, so "ball" is free.
        assert_eq!(doc.project().compositions[&first.comp].name, "ball");
        let second = run(doc.project(), BALL, "ball.svg", 0x62);
        doc.apply(&second.entry).unwrap();
        let p = doc.project();
        assert_eq!(p.compositions[&second.comp].name, "ball 2");
        assert_eq!(p.assets[&AssetId::from_raw(0x62)].path, Path::new("sources/ball 2.svg"));
        // Placed inside Ball this time, on top.
        assert_eq!(p.compositions[&BALL].nodes[&BALL_ROOT].children.last(), Some(&second.placed));
    }

    #[test]
    fn a_file_that_isnt_svg_is_refused() {
        let mut n = || NodeId::from_raw(1);
        let ids = Ids {
            asset: AssetId::from_raw(1),
            comp: CompId::from_raw(1),
            placed: NodeId::from_raw(2),
            nodes: &mut n,
        };
        let err = import_entry(&sample::bounce(), STAGE, b"hello", "x.svg", ids).unwrap_err();
        assert!(err.contains("not a readable SVG"), "{err}");
    }

    #[test]
    fn a_font_is_declared_under_its_own_name_and_undone() {
        use crate::fonts::tests::ATKINSON;
        let original = sample::bounce();
        let id = AssetId::from_raw(0xf1);
        let import = font_entry(&original, &AssetFiles::new(), ATKINSON, "Next.TTF", id).unwrap();
        assert_eq!((import.name.as_str(), &import.warning), ("Atkinson Hyperlegible Next", &None));
        assert_eq!(import.files.get(id), Some(ATKINSON));
        let mut doc = Document::new(original.clone());
        doc.apply(&import.entry).unwrap();
        let asset = &doc.project().assets[&id];
        assert_eq!((asset.kind, &asset.path), (AssetKind::Font, &PathBuf::from("assets/fonts/Next.ttf")));
        assert_eq!(asset.name, import.name);
        assert_eq!(doc.project().compositions, original.compositions, "nothing is placed");
        doc.apply(&Entry::Undo).unwrap();
        assert_eq!(*doc.project(), original);
    }

    #[test]
    fn files_get_names_every_system_can_keep_apart() {
        let mut project = sample::bounce();
        let free = |p: &Project, stem: &str| free_path(p, FONTS_DIR, stem, "ttf");
        assert_eq!(free(&project, r"Foo: Bar\Baz?"), PathBuf::from("assets/fonts/Foo- Bar-Baz-.ttf"));
        assert!(backstage_core::project::asset_path_is_inside(&free(&project, r"C:\a")));
        let asset = Asset { name: "Lato".into(), path: free(&project, "Lato"), kind: AssetKind::Font };
        project.assets.insert(AssetId::from_raw(1), asset);
        assert_eq!(free(&project, "lato"), PathBuf::from("assets/fonts/lato 2.ttf"));
    }

    #[test]
    fn the_same_font_is_refused_and_another_with_its_names_gets_new_ones() {
        use crate::fonts::tests::{ATKINSON, with_flags};
        let mut project = sample::bounce();
        let (first, second) = (AssetId::from_raw(0xf1), AssetId::from_raw(0xf2));
        let import = font_entry(&project, &AssetFiles::new(), ATKINSON, "a.ttf", first).unwrap();
        let Entry::Do(command) = &import.entry else { panic!() };
        command.apply(&mut project).unwrap();
        let again = font_entry(&project, &import.files, ATKINSON, "b.ttf", second).unwrap_err();
        assert!(again.contains("already") && again.contains(&import.name), "{again}");

        // Another version of the font, which may not be carried freely.
        let other = font_entry(&project, &import.files, &with_flags(2), "a.ttf", second).unwrap();
        assert_eq!(other.name, "Atkinson Hyperlegible Next 2");
        assert!(other.warning.unwrap().contains(&other.name));
        let Entry::Do(command) = &other.entry else { panic!() };
        command.apply(&mut project).unwrap();
        assert_eq!(project.assets[&second].path, PathBuf::from("assets/fonts/a 2.ttf"));

        // Its files gone, the font removed can come back.
        project.assets.remove(&first);
        assert!(font_entry(&project, &import.files, ATKINSON, "a.ttf", AssetId::from_raw(3)).is_ok());
    }
}
