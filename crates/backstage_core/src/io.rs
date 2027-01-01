//! Project directories (`name.bs2d/`):
//!
//! ```text
//! project.ron               format version, settings, editor prefs (not
//!                           part of `Project`), director,
//!                           composition list, assets
//! compositions/<id>.ron     one composition each
//! assets/                   bitmaps, fonts, audio (referenced by path)
//! unfinished-save.ron       only after a save that was cut off
//! ```
//!
//! Output is canonical (sorted maps, fixed formatting), so saving the same
//! project always produces the same bytes and diffs stay minimal.

use crate::assets::AssetFiles;
use crate::graph::Graph;
use crate::id::{AssetId, ClockId, CompId, MaterialId, SoundId};
use crate::input::Binding;
use crate::lighting::Material;
use crate::project::{
    Asset, ClockDef, Composition, EditorPrefs, FORMAT_VERSION, Project, ProjectSettings, PublishSettings,
    Scene,
};
use crate::sound::Sound;
use crate::validate::ValidationError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const PROJECT_FILE: &str = "project.ron";
const COMPOSITIONS_DIR: &str = "compositions";
/// What a save of several files is changing, while it does ([`Unfinished`]).
pub const UNFINISHED_FILE: &str = "unfinished-save.ron";

#[derive(Debug, thiserror::Error)]
pub enum LoadError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("{path}: {message}")]
    Parse { path: PathBuf, message: String },
    #[error("{path}: unsupported format version {found} (this build reads {FORMAT_VERSION})")]
    UnsupportedVersion { path: PathBuf, found: u32 },
    #[error("{path}: file holds composition {found}, expected {expected}")]
    IdMismatch { path: PathBuf, expected: CompId, found: CompId },
    #[error("invalid project:\n{}", .0.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n"))]
    Invalid(Vec<ValidationError>),
    #[error("asset {asset}: {path} must be a relative path inside the project folder")]
    AssetPath { asset: AssetId, path: PathBuf },
}

#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("{path}: {source}")]
    Io { path: PathBuf, source: io::Error },
    #[error("serializing {what}: {message}")]
    Serialize { what: String, message: String },
    #[error("asset {asset}: {path} must be a relative path inside the project folder")]
    AssetPath { asset: AssetId, path: PathBuf },
    #[error("asset {asset} ({path}) has no file to save")]
    MissingAsset { asset: AssetId, path: PathBuf },
}

/// `project.ron` contents.
#[derive(Serialize, Deserialize)]
struct ProjectFile {
    format_version: u32,
    settings: ProjectSettings,
    #[serde(default)]
    editor: EditorPrefs,
    #[serde(default, skip_serializing_if = "PublishSettings::is_default")]
    publish: PublishSettings,
    /// Format 2 on. Format 1 had `root` instead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    director: Option<Graph<Scene>>,
    /// Format 1 only: read, never written.
    #[serde(default, skip_serializing)]
    root: Option<CompId>,
    compositions: Vec<CompId>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    assets: BTreeMap<AssetId, Asset>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    clocks: BTreeMap<ClockId, ClockDef>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    actions: BTreeMap<String, Vec<Binding>>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    sounds: BTreeMap<SoundId, Sound>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    materials: BTreeMap<MaterialId, Material>,
}

fn pretty() -> ron::ser::PrettyConfig {
    ron::ser::PrettyConfig::new()
        .indentor("    ")
        .new_line("\n")
        .struct_names(false)
        // Drops `Some(..)` wrappers and the doubled parentheses around
        // newtype variants holding structs. Written as a `#![enable(..)]`
        // header, so files stay self-describing.
        .extensions(
            ron::extensions::Extensions::IMPLICIT_SOME | ron::extensions::Extensions::UNWRAP_VARIANT_NEWTYPES,
        )
}

fn to_ron<T: Serialize>(value: &T, what: &str) -> Result<String, SaveError> {
    let mut text = ron::ser::to_string_pretty(value, pretty())
        .map_err(|e| SaveError::Serialize { what: what.to_owned(), message: e.to_string() })?;
    text.push('\n');
    Ok(text)
}

fn composition_file(dir: &Path, id: CompId) -> PathBuf {
    dir.join(COMPOSITIONS_DIR).join(format!("{id}.ron"))
}

/// Writes via a temporary sibling file and a rename, so readers never see a
/// half-written file, even after a power cut.
fn write_atomic(path: &Path, contents: &str) -> Result<(), SaveError> {
    let io_err = |source| SaveError::Io { path: path.to_owned(), source };
    let tmp = path.with_extension("ron.tmp");
    {
        // Closed before the rename.
        let mut file = fs::File::create(&tmp).map_err(io_err)?;
        file.write_all(contents.as_bytes()).and_then(|()| file.sync_all()).map_err(io_err)?;
    }
    fs::rename(&tmp, path).map_err(io_err)
}

/// A file a save changes: `path` in the project folder, with `/` separators
/// on every system, and its text before (`None` if there was none) and after.
#[derive(Serialize, Deserialize)]
struct Change {
    path: String,
    was: Option<String>,
    now: String,
}

impl Change {
    /// Whether saves write the file. A list can come with someone else's
    /// project, so it mustn't name any other: finishing it would write there.
    fn is_saved(&self) -> bool {
        self.path == PROJECT_FILE
            || self
                .path
                .strip_prefix(COMPOSITIONS_DIR)
                .and_then(|name| name.strip_prefix('/')?.strip_suffix(".ron"))
                .is_some_and(|id| id.parse::<CompId>().is_ok_and(|parsed| parsed.to_string() == id))
    }
}

/// The files a save is changing, kept in [`UNFINISHED_FILE`] until all are
/// written. Files are replaced one at a time, and half of them can make a
/// project that doesn't load; with this, the rest is known.
#[derive(Default, Serialize, Deserialize)]
struct Unfinished(Vec<Change>);

impl Unfinished {
    /// The changes to finish in `dir`: none unless some files were written
    /// and some weren't. With all or none of them written, the folder is a
    /// whole project as it is; with any other text in one, it has been
    /// changed since, and isn't this save's to touch.
    ///
    /// A list whose files are all written is removed, so that it can't
    /// speak up later, when one of them is put back to its old text.
    fn read(dir: &Path) -> Self {
        let Some(found) = fs::read_to_string(dir.join(UNFINISHED_FILE))
            .ok()
            .and_then(|text| ron::from_str::<Self>(&text).ok())
        else {
            return Self::default();
        };
        if !found.0.iter().all(Change::is_saved) {
            return Self::default();
        }
        let (mut before, mut after) = (false, false);
        for change in &found.0 {
            let text = fs::read_to_string(dir.join(&change.path)).ok();
            if text.as_ref() == Some(&change.now) {
                after = true;
            } else if text == change.was {
                before = true;
            } else {
                return Self::default();
            }
        }
        if after && !before {
            // The folder may be read-only, and loads all the same.
            let _ = Self::remove(dir);
        }
        if before && after { found } else { Self::default() }
    }

    fn remove(dir: &Path) -> Result<(), SaveError> {
        let path = dir.join(UNFINISHED_FILE);
        match fs::remove_file(&path) {
            Err(source) if source.kind() != io::ErrorKind::NotFound => Err(SaveError::Io { path, source }),
            _ => Ok(()),
        }
    }

    /// The text of the file at `path` in `dir` once the save is finished.
    fn text(&self, dir: &Path, path: &Path) -> Option<&str> {
        self.0.iter().find(|c| dir.join(&c.path) == path).map(|c| c.now.as_str())
    }

    fn write(&self, dir: &Path, cut: Cut) -> Result<(), SaveError> {
        for change in &self.0 {
            cut()?;
            write_atomic(&dir.join(&change.path), &change.now)?;
        }
        Ok(())
    }
}

/// Called before each change a save makes to the disk. Tests stop it there.
type Cut<'a> = &'a mut dyn FnMut() -> Result<(), SaveError>;

/// The project's files as `(path relative to the project directory,
/// contents)`, in a fixed order with `project.ron` last, with default
/// editor prefs. The bytes are canonical: equal projects give equal files.
pub fn to_files(project: &Project) -> Result<Vec<(PathBuf, String)>, SaveError> {
    to_files_with_prefs(project, &EditorPrefs::default())
}

/// [`to_files`], with `prefs` written into `project.ron`. Editor prefs are
/// editor state saved beside the document, not part of it (ADR 0005).
pub fn to_files_with_prefs(
    project: &Project,
    prefs: &EditorPrefs,
) -> Result<Vec<(PathBuf, String)>, SaveError> {
    let mut files = Vec::with_capacity(project.compositions.len() + 1);
    for comp in project.compositions.values() {
        files.push((composition_file(Path::new(""), comp.id), to_ron(comp, &comp.id.to_string())?));
    }
    let file = ProjectFile {
        format_version: FORMAT_VERSION,
        settings: project.settings,
        editor: prefs.clone(),
        publish: project.publish.clone(),
        director: Some(project.director.clone()),
        root: None,
        compositions: project.compositions.keys().copied().collect(),
        assets: project.assets.clone(),
        clocks: project.clocks.clone(),
        actions: project.actions.clone(),
        sounds: project.sounds.clone(),
        materials: project.materials.clone(),
    };
    files.push((PathBuf::from(PROJECT_FILE), to_ron(&file, PROJECT_FILE)?));
    Ok(files)
}

/// Saves `project` into `dir` (created if needed), with default editor
/// prefs. Composition files that are no longer in the project are removed.
/// Cut off anywhere, it leaves a folder that loads as it was or as `project`.
/// Does not validate; callers should only save valid projects.
pub fn save(project: &Project, dir: &Path) -> Result<(), SaveError> {
    save_with_prefs(project, &EditorPrefs::default(), dir)
}

/// [`save`], with `prefs` written into `project.ron` (what the editor saves).
pub fn save_with_prefs(project: &Project, prefs: &EditorPrefs, dir: &Path) -> Result<(), SaveError> {
    save_in_steps(project, prefs, dir, &mut || Ok(()))
}

fn save_in_steps(project: &Project, prefs: &EditorPrefs, dir: &Path, cut: Cut) -> Result<(), SaveError> {
    let files = to_files_with_prefs(project, prefs)?;
    let comps_dir = dir.join(COMPOSITIONS_DIR);
    fs::create_dir_all(&comps_dir).map_err(|source| SaveError::Io { path: comps_dir.clone(), source })?;

    // Should this save be cut off too, what it started from must be whole.
    Unfinished::read(dir).write(dir, cut)?;
    let changes = files
        .into_iter()
        .map(|(path, now)| {
            let names: Vec<_> = path.iter().map(|name| name.to_string_lossy()).collect();
            Change { was: fs::read_to_string(dir.join(&path)).ok(), path: names.join("/"), now }
        })
        .filter(|change| change.was.as_ref() != Some(&change.now))
        .collect();
    let changes = Unfinished(changes);
    cut()?;
    if changes.0.len() > 1 {
        write_atomic(&dir.join(UNFINISHED_FILE), &to_ron(&changes, UNFINISHED_FILE)?)?;
    } else {
        // An earlier save's list would mix its files with this one's.
        Unfinished::remove(dir)?;
    }
    // That must be on the disk before the first file changes. Not every
    // system can say so for a folder.
    let _ = fs::File::open(dir).and_then(|dir| dir.sync_all());
    changes.write(dir, cut)?;
    cut()?;
    Unfinished::remove(dir)?;
    // Only now, when no `project.ron` lists them. The project is saved, and
    // one left behind is never read: the next save tries again.
    for entry in fs::read_dir(&comps_dir).into_iter().flatten().flatten() {
        let path = entry.path();
        let stale = path.extension().is_some_and(|e| e == "ron")
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse::<CompId>().ok())
                .is_some_and(|id| !project.compositions.contains_key(&id));
        if stale {
            let _ = fs::remove_file(&path);
        }
    }
    Ok(())
}

/// One value as a single line of RON, in the same dialect as project files
/// (implicit `Some`, unwrapped newtype variants) but without the header.
/// Used for the command log, one entry per line.
pub fn to_ron_line<T: Serialize>(value: &T) -> Result<String, SaveError> {
    ron_options().to_string(value).map_err(|e| SaveError::Serialize {
        what: std::any::type_name::<T>().to_owned(),
        message: e.to_string(),
    })
}

/// Parses a line written by [`to_ron_line`].
pub fn from_ron_line<T: for<'de> Deserialize<'de>>(line: &str) -> Result<T, ron::error::SpannedError> {
    ron_options().from_str(line)
}

pub(crate) fn ron_options() -> ron::Options {
    ron::Options::default().with_default_extension(
        ron::extensions::Extensions::IMPLICIT_SOME | ron::extensions::Extensions::UNWRAP_VARIANT_NEWTYPES,
    )
}

fn read(path: &Path) -> Result<String, LoadError> {
    fs::read_to_string(path).map_err(|source| LoadError::Io { path: path.to_owned(), source })
}

fn parse<T: for<'de> Deserialize<'de>>(path: &Path, text: &str) -> Result<T, LoadError> {
    ron::from_str(text).map_err(|e| LoadError::Parse { path: path.to_owned(), message: e.to_string() })
}

/// Loads and validates the project in `dir`. After a save that was cut off
/// partway, that's the project it was saving.
pub fn load(dir: &Path) -> Result<Project, LoadError> {
    let unfinished = Unfinished::read(dir);
    load_with(dir, |path| unfinished.text(dir, path).map_or_else(|| read(path), |text| Ok(text.to_owned())))
}

/// The editor prefs saved in the project in `dir` (the defaults if it has
/// none). They aren't part of the [`Project`] [`load`] returns.
pub fn load_editor_prefs(dir: &Path) -> Result<EditorPrefs, LoadError> {
    #[derive(Deserialize)]
    struct PrefsOnly {
        #[serde(default)]
        editor: EditorPrefs,
    }
    let path = dir.join(PROJECT_FILE);
    let unfinished = Unfinished::read(dir);
    let text = unfinished.text(dir, &path).map_or_else(|| read(&path), |text| Ok(text.to_owned()))?;
    let file: PrefsOnly = parse(&path, &text)?;
    Ok(file.editor)
}

/// Loads and validates a project from files made by [`to_files`].
pub fn from_files(files: &[(PathBuf, String)]) -> Result<Project, LoadError> {
    load_with(Path::new(""), |path| {
        files
            .iter()
            .find(|(p, _)| p == path)
            .map(|(_, text)| text.clone())
            .ok_or_else(|| LoadError::Io { path: path.to_owned(), source: io::ErrorKind::NotFound.into() })
    })
}

fn load_with(dir: &Path, read: impl Fn(&Path) -> Result<String, LoadError>) -> Result<Project, LoadError> {
    let project_path = dir.join(PROJECT_FILE);
    let text = read(&project_path)?;
    // Check the version before the full parse, so a newer format gets a
    // clear error instead of a confusing parse failure.
    #[derive(Deserialize)]
    struct VersionOnly {
        format_version: u32,
    }
    let version: VersionOnly = parse(&project_path, &text)?;
    if !(1..=FORMAT_VERSION).contains(&version.format_version) {
        return Err(LoadError::UnsupportedVersion { path: project_path, found: version.format_version });
    }
    let file: ProjectFile = parse(&project_path, &text)?;
    let missing = |what: &str| LoadError::Parse {
        path: project_path.clone(),
        message: format!("format {} needs `{what}`", version.format_version),
    };
    let director = match version.format_version {
        1 => Err(file.root.ok_or_else(|| missing("root"))?),
        _ => Ok(file.director.ok_or_else(|| missing("director"))?),
    };

    let mut compositions = BTreeMap::new();
    for id in file.compositions {
        let path = composition_file(dir, id);
        let comp: Composition = parse(&path, &read(&path)?)?;
        if comp.id != id {
            return Err(LoadError::IdMismatch { path, expected: id, found: comp.id });
        }
        compositions.insert(id, comp);
    }
    // Format 1: the old root becomes a director of one scene.
    let director = director.unwrap_or_else(|root| Project::director_for(root, &compositions));
    let project = Project {
        settings: file.settings,
        publish: file.publish,
        director,
        compositions,
        assets: file.assets,
        clocks: file.clocks,
        actions: file.actions,
        sounds: file.sounds,
        materials: file.materials,
    };
    project.validate().map_err(LoadError::Invalid)?;
    Ok(project)
}

/// `asset`'s file under `dir`, or `None` if its path could leave `dir`
/// (absolute, a prefix, or `..`). `.` parts are allowed.
fn asset_file(dir: &Path, asset: &Asset) -> Option<PathBuf> {
    crate::project::asset_path_is_inside(&asset.path).then(|| dir.join(&asset.path))
}

/// Reads the file of each of `project`'s assets from the project folder
/// `dir`. Every declared asset must have its file there.
pub fn load_asset_files(project: &Project, dir: &Path) -> Result<AssetFiles, LoadError> {
    let mut files = AssetFiles::new();
    for (&id, asset) in &project.assets {
        let path = asset_file(dir, asset)
            .ok_or_else(|| LoadError::AssetPath { asset: id, path: asset.path.clone() })?;
        let bytes = fs::read(&path).map_err(|source| LoadError::Io { path, source })?;
        files.insert(id, bytes);
    }
    Ok(files)
}

/// Writes the file of each of `project`'s assets into the project folder
/// `dir`, skipping those already there with the same bytes, so Save As
/// copies them and Save rewrites nothing. Files of assets the project no
/// longer declares are left alone.
pub fn save_asset_files(project: &Project, files: &AssetFiles, dir: &Path) -> Result<(), SaveError> {
    for (&id, asset) in &project.assets {
        let path = asset_file(dir, asset)
            .ok_or_else(|| SaveError::AssetPath { asset: id, path: asset.path.clone() })?;
        let bytes =
            files.get(id).ok_or_else(|| SaveError::MissingAsset { asset: id, path: asset.path.clone() })?;
        if fs::read(&path).is_ok_and(|old| old == bytes) {
            continue;
        }
        let io_err = |path: &Path| {
            let path = path.to_owned();
            move |source| SaveError::Io { path, source }
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_err(parent))?;
        }
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        fs::write(&tmp, bytes).map_err(io_err(&tmp))?;
        fs::rename(&tmp, &path).map_err(io_err(&path))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::NodeId;
    use crate::node::{Instance, Node, NodeKind, TimeMode};
    use crate::sample::{self, ids};
    use crate::test_util::tempdir;
    use std::collections::BTreeSet;

    fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        for sub in [dir.to_owned(), dir.join(COMPOSITIONS_DIR)] {
            for entry in fs::read_dir(sub).unwrap().flatten() {
                if entry.path().is_file() {
                    out.push((entry.path(), fs::read(entry.path()).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    #[test]
    fn save_then_load_is_identity() {
        let dir = tempdir("roundtrip");
        let project = sample::bounce();
        save(&project, &dir).unwrap();
        assert_eq!(load(&dir).unwrap(), project);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn output_is_canonical() {
        let dir = tempdir("canonical");
        save(&sample::bounce(), &dir).unwrap();
        let first = files(&dir);
        save(&load(&dir).unwrap(), &dir).unwrap();
        assert_eq!(files(&dir), first, "load + save must reproduce the same bytes");
        assert!(
            first.iter().all(|(p, _)| p.extension().is_some_and(|e| e == "ron")),
            "temp files left: {first:?}"
        );
        fs::remove_dir_all(dir).unwrap();
    }

    /// Three projects whose files can't be mixed: which of two compositions is
    /// inside the other changes, and so do the compositions there are.
    fn unmixable() -> [Project; 3] {
        let [a, b, c] = [1, 2, 3].map(CompId::from_raw);
        let project = |start: CompId, inside: &[(CompId, CompId)]| {
            let ids: BTreeSet<_> = inside.iter().flat_map(|&(outer, inner)| [outer, inner]).collect();
            let comps = ids.into_iter().map(|id| (id, Composition::new(id, "comp", NodeId::from_raw(1))));
            let mut compositions: BTreeMap<_, _> = comps.collect();
            for (i, (outer, inner)) in inside.iter().enumerate() {
                let node = NodeId::from_raw(10 + i as u64);
                let outer = compositions.get_mut(outer).unwrap();
                outer.nodes.insert(
                    node,
                    Node::new(
                        "inner",
                        NodeKind::Instance(Instance::new(*inner, TimeMode::Free { animation: None })),
                    ),
                );
                outer.nodes.get_mut(&outer.root).unwrap().children.push(node);
            }
            Project {
                director: Project::director_for(start, &compositions),
                compositions,
                ..Project::blank()
            }
        };
        [project(a, &[(a, b)]), project(b, &[(b, a), (a, c)]), project(c, &[(c, b), (b, a)])]
    }

    /// Saves `project`, cut off before change `at` to the disk. `false` if
    /// it was done by then.
    fn cut_off(project: &Project, dir: &Path, at: usize) -> bool {
        let mut left = at;
        let cut = &mut || {
            left = left
                .checked_sub(1)
                .ok_or(SaveError::Io { path: dir.into(), source: io::Error::other("cut") })?;
            Ok(())
        };
        save_in_steps(project, &EditorPrefs::default(), dir, cut).is_err()
    }

    #[test]
    fn a_save_cut_off_anywhere_leaves_a_project_that_loads() {
        let [first, second, third] = unmixable();
        let dir = tempdir("cut-off");
        let mut seen = [0; 3];
        for at in 0.. {
            let _ = fs::remove_dir_all(&dir);
            save(&first, &dir).unwrap();
            let cut = cut_off(&second, &dir, at);
            let found = load(&dir).unwrap_or_else(|e| panic!("cut off at {at}: {e}"));
            assert!(found == first || (found == second && at > 0), "cut off at {at}: {found:?}");
            seen[(found == second) as usize] += 1;
            // Another save cut off after it starts from what that one left.
            for again in 0.. {
                let _ = fs::remove_dir_all(&dir);
                save(&first, &dir).unwrap();
                cut_off(&second, &dir, at);
                let cut = cut_off(&third, &dir, again);
                let after = load(&dir).unwrap_or_else(|e| panic!("cut off at {at}, then {again}: {e}"));
                assert!(after == found || after == third, "cut off at {at}, then {again}: {after:?}");
                if !cut {
                    break;
                }
                seen[2] += 1;
            }
            save(&third, &dir).unwrap();
            let expected: Vec<_> = to_files(&third)
                .unwrap()
                .into_iter()
                .map(|(p, text)| (dir.join(p), text.into_bytes()))
                .collect();
            assert_eq!(files(&dir).len(), expected.len(), "nothing else is left");
            assert!(expected.iter().all(|file| files(&dir).contains(file)));
            if !cut {
                break;
            }
        }
        assert!(seen.iter().all(|&n| n > 1), "{seen:?}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cut_off_saves_prefs_come_with_its_project() {
        let [first, second, _] = unmixable();
        let dir = tempdir("cut-off-prefs");
        save(&first, &dir).unwrap();
        let prefs = EditorPrefs { spatial_snap: !EditorPrefs::default().spatial_snap, ..Default::default() };
        let mut left = 2; // The list of changes and one file.
        let cut = &mut || {
            left -= 1;
            if left < 0 {
                Err(SaveError::Io { path: dir.clone(), source: io::Error::other("cut") })
            } else {
                Ok(())
            }
        };
        save_in_steps(&second, &prefs, &dir, cut).unwrap_err();
        assert_eq!(load(&dir).unwrap(), second);
        assert_eq!(load_editor_prefs(&dir).unwrap(), prefs);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_changed_since_a_cut_off_save_are_read_as_they_are() {
        let [first, second, _] = unmixable();
        let dir = tempdir("cut-off-changed");
        save(&first, &dir).unwrap();
        assert!(cut_off(&second, &dir, 2));
        assert_eq!(load(&dir).unwrap(), second);
        // As from version control, or an earlier version of the editor.
        let mut third = first.clone();
        third.publish.title = "By hand".into();
        for (path, text) in to_files(&third).unwrap() {
            fs::write(dir.join(path), text).unwrap();
        }
        assert_eq!(load(&dir).unwrap(), third);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cut_off_saves_list_names_only_the_projects_files() {
        let [first, second, _] = unmixable();
        let dir = tempdir("cut-off-outside");
        let project = dir.join("project");
        let outside = dir.join("outside.ron");
        let absolute = outside.to_str().unwrap();
        for path in [
            "../outside.ron",
            absolute,
            "compositions/../../outside.ron",
            "compositions\\..\\..\\outside.ron",
            "Cargo.toml",
            "compositions/notes.ron",
        ] {
            save(&first, &project).unwrap();
            // Half done: `project.ron` is written, and the other isn't.
            let now = fs::read_to_string(project.join(PROJECT_FILE)).unwrap();
            let list = Unfinished(vec![
                Change { path: PROJECT_FILE.into(), was: None, now },
                Change { path: path.into(), was: None, now: "planted".into() },
            ]);
            fs::write(project.join(UNFINISHED_FILE), to_ron(&list, UNFINISHED_FILE).unwrap()).unwrap();
            assert_eq!(load(&project).unwrap(), first);
            save(&second, &project).unwrap();
            assert!(!outside.exists() && !project.join(path).exists(), "{path}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_cut_off_saves_list_has_the_same_paths_on_every_system() {
        let [first, second, _] = unmixable();
        let dir = tempdir("cut-off-paths");
        save(&first, &dir).unwrap();
        assert!(cut_off(&second, &dir, 2));
        let list: Unfinished =
            ron::from_str(&fs::read_to_string(dir.join(UNFINISHED_FILE)).unwrap()).unwrap();
        assert!(list.0.iter().all(Change::is_saved));
        assert!(list.0.iter().any(|change| change.path.starts_with("compositions/comp_")));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_finished_saves_list_says_nothing_later() {
        let [first, second, _] = unmixable();
        let dir = tempdir("cut-off-finished");
        save(&first, &dir).unwrap();
        let mut titled = second.clone();
        titled.publish.title = "New".into();
        save(&second, &dir).unwrap();
        let old = fs::read_to_string(dir.join(PROJECT_FILE)).unwrap();
        // Another file changes too, so there's a list, left behind.
        let comp = titled.compositions.values_mut().next().unwrap();
        comp.name = "renamed".into();
        assert!(cut_off(&titled, &dir, 3));
        assert!(dir.join(UNFINISHED_FILE).exists());
        assert_eq!(load(&dir).unwrap(), titled);
        // As from version control.
        fs::write(dir.join(PROJECT_FILE), old).unwrap();
        assert_eq!(load(&dir).unwrap().publish.title, second.publish.title);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_save_of_one_file_drops_an_earlier_saves_list() {
        let [_, first, _] = unmixable();
        let mut both = first.clone();
        both.publish.title = "Undone".into();
        both.compositions.values_mut().next().unwrap().name = "renamed".into();
        let mut one = both.clone();
        one.publish.title = first.publish.title.clone();
        let dir = tempdir("cut-off-one-file");
        for at in 0..4 {
            let _ = fs::remove_dir_all(&dir);
            save(&first, &dir).unwrap();
            assert!(cut_off(&both, &dir, 1), "the list is written, and no file");
            cut_off(&one, &dir, at);
            let found = load(&dir).unwrap();
            assert!(found == first || found == one, "cut off at {at}: {:?}", found.publish.title);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn to_files_is_what_save_writes() {
        let dir = tempdir("to-files");
        let project = sample::bounce();
        save(&project, &dir).unwrap();
        let mut expected: Vec<_> = to_files(&project)
            .unwrap()
            .into_iter()
            .map(|(p, text)| (dir.join(p), text.into_bytes()))
            .collect();
        expected.sort();
        assert_eq!(files(&dir), expected);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn from_files_reads_what_to_files_writes() {
        let project = sample::bounce();
        let mut files = to_files(&project).unwrap();
        assert_eq!(from_files(&files).unwrap(), project);

        files.retain(|(p, _)| !p.starts_with(COMPOSITIONS_DIR));
        let err = from_files(&files).unwrap_err();
        assert!(matches!(&err, LoadError::Io { path, .. } if path.starts_with(COMPOSITIONS_DIR)), "{err}");
    }

    #[test]
    fn editor_flags_are_saved_only_when_set() {
        let dir = tempdir("flags");
        let mut project = sample::bounce();
        save(&project, &dir).unwrap();
        let stage = fs::read_to_string(composition_file(&dir, ids::STAGE)).unwrap();
        assert!(!stage.contains("editor"), "default flags aren't written");

        let ground = project.compositions.get_mut(&ids::STAGE).unwrap().nodes.get_mut(&ids::GROUND).unwrap();
        ground.editor = crate::NodeFlags { hidden: true, locked: false, outline: true };
        save(&project, &dir).unwrap();
        let stage = fs::read_to_string(composition_file(&dir, ids::STAGE)).unwrap();
        assert!(
            stage.contains("editor: (\n                hidden: true,\n                outline: true,"),
            "{stage}"
        );
        assert_eq!(load(&dir).unwrap(), project);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn publish_settings_are_saved_only_when_set() {
        let mut project = sample::bounce();
        let text = |p: &Project| to_files(p).unwrap().pop().unwrap().1;
        assert!(!text(&project).contains("publish"), "defaults aren't written");
        project.publish.title = "Bounce!".into();
        assert!(
            text(&project).contains("publish: (\n        title: \"Bounce!\",\n    ),"),
            "{}",
            text(&project)
        );
        project.publish.output = Some("out/bounce.bs2m".into());
        assert_eq!(from_files(&to_files(&project).unwrap()).unwrap(), project);
    }

    #[test]
    fn hidden_keys_are_saved_only_when_set() {
        let project = sample::bounce();
        let text = |p: &EditorPrefs| to_files_with_prefs(&project, p).unwrap().pop().unwrap().1;
        assert!(!text(&EditorPrefs::default()).contains("hide_keys"), "shown keys aren't written");
        let hidden = EditorPrefs { hide_keys: true, ..Default::default() };
        assert!(text(&hidden).contains("hide_keys: true,"), "{}", text(&hidden));
    }

    #[test]
    fn view_modes_and_the_preview_light_are_saved_only_when_set() {
        let project = sample::bounce();
        let text = |p: &EditorPrefs| to_files_with_prefs(&project, p).unwrap().pop().unwrap().1;
        let default = text(&EditorPrefs::default());
        assert!(!default.contains("view") && !default.contains("preview_light"), "{default}");
        let set = EditorPrefs { view: crate::ViewMode::Normals, preview_light: true, ..Default::default() };
        assert!(text(&set).contains("view: Normals,"), "{}", text(&set));
        assert!(text(&set).contains("preview_light: true,"), "{}", text(&set));
    }

    #[test]
    fn view_modes_step_through_all_and_wrap() {
        use crate::ViewMode;
        let mut mode = ViewMode::Lit;
        let mut seen = vec![];
        for _ in 0..ViewMode::ALL.len() {
            seen.push(mode);
            mode = mode.next();
        }
        assert_eq!(seen, ViewMode::ALL);
        assert_eq!(mode, ViewMode::Lit, "it wraps");
    }

    #[test]
    fn editor_prefs_are_saved_beside_the_project() {
        let project = sample::bounce();
        let prefs = EditorPrefs {
            time_grid: crate::time::TimeGrid::new(24),
            time_snap: false,
            spatial_grid: 25.0,
            spatial_snap: true,
            hide_keys: true,
            view: crate::ViewMode::Height,
            preview_light: true,
            ..Default::default()
        };
        let dir = tempdir("prefs");
        save_with_prefs(&project, &prefs, &dir).unwrap();
        assert_eq!(load(&dir).unwrap(), project, "the document is the same");
        assert_eq!(load_editor_prefs(&dir).unwrap(), prefs);
        save(&project, &dir).unwrap();
        assert_eq!(load_editor_prefs(&dir).unwrap(), EditorPrefs::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tick_rates_are_saved_only_when_set() {
        let text = |p: &Project| to_files(p).unwrap().pop().unwrap().1;
        let mut project = sample::bounce();
        assert!(!text(&project).contains("tick_rate"), "60 isn't written");
        project.settings.tick_rate = 120;
        assert!(text(&project).contains("tick_rate: 120,"), "{}", text(&project));
        assert_eq!(from_files(&to_files(&project).unwrap()).unwrap(), project);
        let movie =
            crate::read_movie(&crate::publish(&project, &AssetFiles::new()).unwrap()).unwrap().project;
        assert_eq!(movie.settings.tick_rate, 120, "it plays, so it travels");
    }

    #[test]
    fn actions_are_saved_only_when_set() {
        use crate::input::{Binding, Key, PointerButton};
        let text = |p: &Project| to_files(p).unwrap().pop().unwrap().1;
        let mut project = sample::bounce();
        assert!(!text(&project).contains("actions"), "none aren't written");
        project.actions.insert("left".into(), vec![Binding::Key(Key::ArrowLeft), Binding::Key(Key::KeyA)]);
        project.actions.insert("launch".into(), vec![Binding::Pointer(PointerButton::Primary)]);
        let written = text(&project);
        assert!(
            written.contains("\"left\": [\n            Key(\"ArrowLeft\"),\n            Key(\"KeyA\"),"),
            "{written}"
        );
        assert!(written.contains("Pointer(Primary)"), "{written}");
        assert_eq!(from_files(&to_files(&project).unwrap()).unwrap(), project);
        assert_eq!(
            crate::read_movie(&crate::publish(&project, &AssetFiles::new()).unwrap())
                .unwrap()
                .project
                .actions,
            project.actions
        );
    }

    #[test]
    fn clocks_are_saved_only_when_set() {
        let text = |p: &Project| to_files(p).unwrap().into_iter().map(|(_, t)| t).collect::<String>();
        assert!(!text(&sample::bounce()).contains("clock"), "none aren't written");
        let project = crate::test_util::clocked_sample();
        let all = text(&project);
        assert!(
            all.contains("name: \"plants\",\n            rate: \"0.5\",\n            parent: \"clock_"),
            "{all}"
        );
        assert!(all.contains("name: \"ui\",\n        ),"), "a rate of 1 and no parent aren't written: {all}");
        assert!(all.contains("clock: \"clock_"), "the free ball's clock: {all}");
        assert_eq!(from_files(&to_files(&project).unwrap()).unwrap(), project);
    }

    #[test]
    fn stale_compositions_are_removed() {
        let dir = tempdir("stale");
        let mut project = sample::bounce();
        save(&project, &dir).unwrap();
        // Drop the blinker (and the stage's instance of it).
        project.compositions.remove(&ids::BLINKER);
        let stage = project.compositions.get_mut(&ids::STAGE).unwrap();
        stage.nodes.remove(&ids::EYES);
        stage.nodes.get_mut(&ids::STAGE_ROOT).unwrap().children.retain(|&n| n != ids::EYES);
        save(&project, &dir).unwrap();
        assert!(!composition_file(&dir, ids::BLINKER).exists());
        assert_eq!(load(&dir).unwrap(), project);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_save_cut_off_after_a_removal_leaves_a_project_that_opens() {
        let dir = tempdir("cut-off");
        let mut project = sample::bounce();
        let unused = CompId::from_raw(0xc1);
        let root = crate::id::NodeId::from_raw(0xc10);
        project.compositions.insert(unused, Composition::new(unused, "Unused", root));
        save(&project, &dir).unwrap();
        let before = project.clone();
        project.compositions.remove(&unused);
        // `project.ron` can't be written: a folder is in its way.
        let in_the_way = dir.join(PROJECT_FILE).with_extension("ron.tmp");
        fs::create_dir(&in_the_way).unwrap();
        assert!(save(&project, &dir).is_err());
        assert_eq!(load(&dir).unwrap(), before);

        fs::remove_dir(&in_the_way).unwrap();
        save(&project, &dir).unwrap();
        assert!(!composition_file(&dir, unused).exists());
        assert_eq!(load(&dir).unwrap(), project);
        fs::remove_dir_all(dir).unwrap();
    }

    fn compat(name: &str) -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/compat").join(name)
    }

    #[test]
    fn format_1_projects_load_as_one_scene() {
        // samples/compat/bounce-v1.bs2d: the sample as saved before the
        // director. Its root becomes the director's only scene.
        let old = load(&compat("bounce-v1.bs2d")).unwrap();
        assert_eq!(old, sample::bounce());
        assert_eq!(load(&compat("bounce-v1.bs2d")).unwrap(), old, "the same project every time");
        let scene = &old.director.states[&old.director.start];
        assert_eq!((scene.name.as_str(), scene.comp), ("Stage", ids::STAGE));
        // Saving writes the current format.
        let dir = tempdir("upgrade");
        save(&old, &dir).unwrap();
        let text = fs::read_to_string(dir.join(PROJECT_FILE)).unwrap();
        assert!(text.contains(&format!("format_version: {FORMAT_VERSION},")), "{text}");
        assert!(text.contains("director: (") && !text.contains("root:"), "{text}");
        assert_eq!(load(&dir).unwrap(), old);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn each_format_needs_its_entry_point() {
        let dir = tempdir("entry");
        save(&sample::bounce(), &dir).unwrap();
        let project_ron = dir.join(PROJECT_FILE);
        let text = fs::read_to_string(&project_ron).unwrap();
        // Format 2 without a director: a clear parse error, not a default.
        let start = text.find("    director:").unwrap();
        let end = start + text[start..].find("\n    compositions:").unwrap() + 1;
        let headless = format!("{}{}", &text[..start], &text[end..]);
        fs::write(&project_ron, &headless).unwrap();
        let err = load(&dir).unwrap_err();
        assert!(err.to_string().contains("needs `director`"), "{err}");
        // Format 1 without a root likewise.
        fs::write(
            &project_ron,
            headless.replace(&format!("format_version: {FORMAT_VERSION}"), "format_version: 1"),
        )
        .unwrap();
        let err = load(&dir).unwrap_err();
        assert!(err.to_string().contains("needs `root`"), "{err}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clear_errors() {
        let dir = tempdir("errors");
        assert!(matches!(load(&dir), Err(LoadError::Io { .. })), "missing project.ron");

        save(&sample::bounce(), &dir).unwrap();
        let project_ron = dir.join(PROJECT_FILE);
        let text = fs::read_to_string(&project_ron).unwrap();
        let version = format!("format_version: {FORMAT_VERSION}");
        assert!(text.contains(&version));
        fs::write(&project_ron, text.replace(&version, "format_version: 99")).unwrap();
        assert!(matches!(load(&dir), Err(LoadError::UnsupportedVersion { found: 99, .. })));
        fs::write(&project_ron, text.replace(&version, "format_version: 0")).unwrap();
        assert!(matches!(load(&dir), Err(LoadError::UnsupportedVersion { found: 0, .. })));

        fs::write(&project_ron, &text).unwrap();
        let comp = composition_file(&dir, ids::BALL);
        fs::write(&comp, "(this is not valid").unwrap();
        let err = load(&dir).unwrap_err();
        assert!(matches!(err, LoadError::Parse { .. }), "{err}");
        assert!(err.to_string().contains(&ids::BALL.to_string()), "error names the file: {err}");

        fs::write(&comp, fs::read_to_string(composition_file(&dir, ids::BLINKER)).unwrap()).unwrap();
        assert!(matches!(load(&dir), Err(LoadError::IdMismatch { .. })));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn invalid_projects_are_rejected_on_load() {
        let dir = tempdir("invalid");
        let mut project = sample::bounce();
        project.compositions.get_mut(&ids::BALL).unwrap().default_animation =
            Some(crate::AnimId::from_raw(1));
        save(&project, &dir).unwrap();
        let err = load(&dir).unwrap_err();
        assert!(matches!(err, LoadError::Invalid(_)), "{err}");
        assert!(err.to_string().contains("default_animation"), "{err}");
        fs::remove_dir_all(dir).unwrap();
    }

    fn with_font(path: &str) -> (Project, AssetId) {
        let mut project = sample::bounce();
        let id = AssetId::from_raw(77);
        let asset = Asset { name: "Font".into(), path: path.into(), kind: crate::AssetKind::Font };
        project.assets.insert(id, asset);
        (project, id)
    }

    /// Saved paths use `/` whatever the OS: on Windows `join` puts a `\`
    /// between the parts (the Windows CI runner runs this).
    #[test]
    fn asset_paths_are_saved_with_slashes() {
        let mut project = sample::bounce();
        let path = PathBuf::from("assets").join("fonts").join("a.ttf");
        let asset = Asset { name: "Font".into(), path: path.clone(), kind: crate::AssetKind::Font };
        project.assets.insert(AssetId::from_raw(77), asset);
        project.publish.output = Some(PathBuf::from("out").join("m.bs2m"));
        let files = to_files(&project).unwrap();
        let text: String = files.iter().map(|(_, text)| text.as_str()).collect();
        assert!(text.contains(r#""assets/fonts/a.ttf""#), "{text}");
        assert!(text.contains(r#""out/m.bs2m""#), "{text}");
        let loaded = from_files(&files).unwrap();
        assert_eq!(loaded.assets[&AssetId::from_raw(77)].path, path);
        assert_eq!(loaded.publish.output, project.publish.output);
    }

    #[test]
    fn asset_files_save_and_load_round_trip() {
        let (project, font) = with_font("assets/fonts/a.ttf");
        let mut files = AssetFiles::new();
        files.insert(font, &b"glyphs"[..]);
        let dir = tempdir("asset_files");
        save(&project, &dir).unwrap();
        save_asset_files(&project, &files, &dir).unwrap();
        assert_eq!(fs::read(dir.join("assets/fonts/a.ttf")).unwrap(), b"glyphs");
        assert_eq!(load_asset_files(&load(&dir).unwrap(), &dir).unwrap(), files);

        // An unchanged file isn't rewritten; a changed one is.
        let written = fs::metadata(dir.join("assets/fonts/a.ttf")).unwrap().modified().unwrap();
        save_asset_files(&project, &files, &dir).unwrap();
        assert_eq!(fs::metadata(dir.join("assets/fonts/a.ttf")).unwrap().modified().unwrap(), written);
        files.insert(font, &b"new glyphs"[..]);
        save_asset_files(&project, &files, &dir).unwrap();
        assert_eq!(fs::read(dir.join("assets/fonts/a.ttf")).unwrap(), b"new glyphs");
        assert_eq!(fs::read_dir(dir.join("assets/fonts")).unwrap().count(), 1, "no temporary file left");

        // A missing file is an error that names it.
        fs::remove_file(dir.join("assets/fonts/a.ttf")).unwrap();
        let err = load_asset_files(&project, &dir).unwrap_err();
        assert!(matches!(err, LoadError::Io { .. }) && err.to_string().contains("a.ttf"), "{err}");
        // Saving needs the bytes of every declared asset.
        let err = save_asset_files(&project, &AssetFiles::new(), &dir).unwrap_err();
        assert!(matches!(err, SaveError::MissingAsset { asset, .. } if asset == font), "{err}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn asset_paths_stay_inside_the_project() {
        let dir = tempdir("asset_paths");
        let mut files = AssetFiles::new();
        files.insert(AssetId::from_raw(77), &b"x"[..]);
        // On Windows a `\` is a separator, so that path is inside there.
        let backslash = if cfg!(windows) { "../escape.ttf" } else { r"assets\a.ttf" };
        for path in
            ["../escape.ttf", "assets/../../escape.ttf", "/etc/passwd", "", backslash, "C:/a.ttf", "c:a.ttf"]
        {
            let (project, _) = with_font(path);
            assert!(matches!(load_asset_files(&project, &dir), Err(LoadError::AssetPath { .. })), "{path}");
            assert!(
                matches!(save_asset_files(&project, &files, &dir), Err(SaveError::AssetPath { .. })),
                "{path}"
            );
        }
        assert!(!dir.parent().unwrap().join("escape.ttf").exists());
        let (project, _) = with_font("./assets/ok.ttf");
        save_asset_files(&project, &files, &dir).unwrap();
        assert_eq!(fs::read(dir.join("assets/ok.ttf")).unwrap(), b"x");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn node_tags_are_saved_only_when_set() {
        let mut project = sample::bounce();
        let stage_file = |p: &Project| {
            to_files(p)
                .unwrap()
                .into_iter()
                .find(|(path, _)| path.ends_with(format!("{}.ron", sample::ids::STAGE)))
                .unwrap()
                .1
        };
        assert!(!stage_file(&project).contains("tags"), "empty tags aren't written");
        project
            .compositions
            .get_mut(&sample::ids::STAGE)
            .unwrap()
            .nodes
            .get_mut(&sample::ids::FREE_BALL)
            .unwrap()
            .tags = vec!["enemy".into(), "solid".into()];
        let text = stage_file(&project);
        assert!(
            text.contains("tags: [\n                \"enemy\",\n                \"solid\",\n            ],"),
            "{text}"
        );
        assert_eq!(from_files(&to_files(&project).unwrap()).unwrap(), project);
    }

    #[test]
    fn level_grid_is_saved_only_when_set() {
        let project = sample::bounce();
        let text = |p: &EditorPrefs| to_files_with_prefs(&project, p).unwrap().pop().unwrap().1;
        assert!(!text(&EditorPrefs::default()).contains("level_grid"), "default level_grid isn't written");
        let prefs = EditorPrefs {
            level_grid: crate::LevelGrid {
                cell_w: 16.0,
                cell_h: 24.0,
                origin_x: 8.0,
                origin_y: -4.0,
                prefix: "brick".into(),
                group: "tiles".into(),
            },
            ..Default::default()
        };
        let written = text(&prefs);
        assert!(written.contains("level_grid:"), "{written}");
        let dir = tempdir("level_grid");
        save_with_prefs(&project, &prefs, &dir).unwrap();
        assert_eq!(load_editor_prefs(&dir).unwrap(), prefs);
        fs::remove_dir_all(dir).unwrap();
    }
}
