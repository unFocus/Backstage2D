//! The files of a project with game code that the editor doesn't keep in the
//! document, for Save As: the files on disk are the truth (ADR 0009's
//! addendum), so saving to a new folder copies them from the old one. Code
//! can need any file in its folder (a crate beside it, data it includes), so
//! everything goes along but build output, Git's data, and what the editor
//! writes itself.

use crate::game_build::has_code;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Names that make a folder one with game code, which Save As won't mix
/// with another project's.
const CODE: [&str; 6] = ["src", "Cargo.toml", "Cargo.lock", "build.rs", ".cargo", "rust-toolchain.toml"];

/// What every save writes, besides the asset files.
const SAVED: [&str; 2] = ["project.ron", "compositions"];

#[derive(Debug, thiserror::Error)]
pub enum CopyCodeError {
    #[error(
        "{0} already has game code, which saving there would mix with this project's. Choose another folder."
    )]
    InTheWay(PathBuf),
    #[error("{0} is already there, and this project has a file of that name too. Choose another folder.")]
    FileInTheWay(PathBuf),
    #[error("copying the project's files: {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

/// Files copied to a new folder, removed again unless the save they're for
/// succeeds ([`keep`](Self::keep)): what's left would be in the next try's way.
#[must_use]
pub struct CodeCopy {
    /// What this copy made, each folder before what's in it, and whether
    /// it's a folder.
    made: Vec<(PathBuf, bool)>,
}

/// A file or folder to copy, by its path in the project.
struct Entry {
    name: PathBuf,
    is_dir: bool,
}

impl CodeCopy {
    /// Copies the files of the project in `from` (`None` if it was never
    /// saved) to `to`, if it has game code and they aren't the same folder.
    /// `assets` are the paths of its asset files, which the save writes.
    /// Refuses a `to` that has code already, whether or not `from` does, and
    /// never writes over a file.
    pub fn start(from: Option<&Path>, to: &Path, assets: &[&Path]) -> Result<Self, CopyCodeError> {
        let mut copy = Self { made: Vec::new() };
        if from.is_some_and(|from| same_folder(from, to)) {
            return Ok(copy);
        }
        if CODE.iter().any(|name| fs::symlink_metadata(to.join(name)).is_ok()) {
            return Err(CopyCodeError::InTheWay(to.to_owned()));
        }
        let Some(from) = from.filter(|from| has_code(from)) else { return Ok(copy) };
        // Listed before anything is written: `to` may be inside `from`.
        let mut entries = Vec::new();
        list(from, Path::new(""), to, assets, &mut entries)?;
        for entry in entries.iter().filter(|e| !e.is_dir) {
            let target = to.join(&entry.name);
            if fs::symlink_metadata(&target).is_ok() {
                return Err(CopyCodeError::FileInTheWay(target));
            }
        }
        copy.make_dir(to)?;
        for Entry { name, is_dir } in entries {
            let target = to.join(&name);
            if is_dir {
                copy.make_dir(&target)?;
            } else {
                copy.made.push((target.clone(), false));
                let source = from.join(&name);
                fs::copy(&source, &target).map_err(|e| CopyCodeError::Io { path: source, source: e })?;
            }
        }
        Ok(copy)
    }

    fn make_dir(&mut self, dir: &Path) -> Result<(), CopyCodeError> {
        if !dir.is_dir() {
            fs::create_dir_all(dir).map_err(|source| CopyCodeError::Io { path: dir.to_owned(), source })?;
            self.made.push((dir.to_owned(), true));
        }
        Ok(())
    }

    pub fn keep(mut self) {
        self.made.clear();
    }
}

impl Drop for CodeCopy {
    fn drop(&mut self) {
        for (path, is_dir) in self.made.iter().rev() {
            // A folder that got other files meanwhile isn't empty, and stays.
            let _ = if *is_dir { fs::remove_dir(path) } else { fs::remove_file(path) };
        }
    }
}

/// Whether `a` and `b` are the same existing folder.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Whether Save As leaves out `name` (in the project) at `path`.
fn left_out(name: &Path, path: &Path, assets: &[&Path]) -> bool {
    let file_name = name.file_name().unwrap_or_default();
    let top_level = name.components().count() == 1;
    file_name == ".git"
        || (top_level && SAVED.iter().any(|saved| file_name == *saved))
        // Cargo marks the build folders it makes: a crate inside the project
        // may have one, while a module named `target` isn't one.
        || (file_name == "target" && path.is_dir() && (top_level || path.join("CACHEDIR.TAG").exists()))
        || assets.iter().any(|asset| asset.components().eq(name.components()))
}

/// Adds what's in the folder `name` of the project in `from`, and all in it,
/// to `entries`, without what's [`left_out`] and the folder `to` being saved
/// to. A link to a file counts as the file. A link to a folder is refused,
/// since it may lead back up or to anywhere. What has nothing to copy (a
/// link to nothing, which some editors use as a lock, or a socket) is
/// skipped.
fn list(
    from: &Path,
    name: &Path,
    to: &Path,
    assets: &[&Path],
    entries: &mut Vec<Entry>,
) -> Result<(), CopyCodeError> {
    let dir = from.join(name);
    let failed = |path: &Path| {
        let path = path.to_owned();
        move |source| CopyCodeError::Io { path, source }
    };
    for entry in fs::read_dir(&dir).map_err(failed(&dir))? {
        let file_name = entry.map_err(failed(&dir))?.file_name();
        let (name, path) = (name.join(&file_name), dir.join(&file_name));
        if left_out(&name, &path, assets) || same_folder(&path, to) {
            continue;
        }
        let is_link = fs::symlink_metadata(&path).map_err(failed(&path))?.is_symlink();
        let meta = match fs::metadata(&path) {
            Err(e) if is_link && e.kind() == io::ErrorKind::NotFound => continue,
            meta => meta.map_err(failed(&path))?,
        };
        if meta.is_dir() && is_link {
            let source = io::Error::other("links to folders can't be copied");
            return Err(CopyCodeError::Io { path, source });
        }
        if meta.is_dir() {
            entries.push(Entry { name: name.clone(), is_dir: true });
            list(from, &name, to, assets, entries)?;
        } else if meta.is_file() {
            entries.push(Entry { name, is_dir: false });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    const COPIED: [&str; 8] = [
        "Cargo.toml",
        "src/main.rs",
        "src/target/mod.rs",
        ".cargo/config.toml",
        "helper/Cargo.toml",
        "levels.json",
        "assets/readme.txt",
        "helper/compositions/one.txt",
    ];
    const LEFT_OUT: [&str; 7] = [
        "target/debug/game",
        "helper/target/CACHEDIR.TAG",
        ".git/HEAD",
        "helper/.git",
        "project.ron",
        "compositions/old.ron",
        "assets/font.ttf",
    ];
    const ASSET: &str = "assets/font.ttf";

    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("backstage-code-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let from = root.join("game.bs2d");
        for path in COPIED.into_iter().chain(LEFT_OUT) {
            write(from.join(path), path);
        }
        (root, from)
    }

    fn copy(from: &Path, to: &Path) -> Result<CodeCopy, CopyCodeError> {
        CodeCopy::start(Some(from), to, &[Path::new(ASSET)])
    }

    #[test]
    fn everything_goes_along_but_build_output_git_and_what_a_save_writes() {
        let (root, from) = scratch("copies");
        let to = root.join("copy.bs2d");
        copy(&from, &to).unwrap().keep();
        for path in COPIED {
            assert_eq!(fs::read_to_string(to.join(path)).unwrap(), path);
        }
        for path in LEFT_OUT {
            assert!(!to.join(path).exists(), "{path}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_project_without_code_has_nothing_copied() {
        let (root, from) = scratch("no-code");
        fs::remove_file(from.join("Cargo.toml")).unwrap();
        let to = root.join("copy.bs2d");
        copy(&from, &to).unwrap().keep();
        assert!(!to.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn code_already_there_is_never_touched() {
        let (root, from) = scratch("refuses");
        let to = root.join("other.bs2d");
        write(to.join("src/main.rs"), "theirs");
        for from in [Some(from.as_path()), None] {
            assert!(matches!(CodeCopy::start(from, &to, &[]), Err(CopyCodeError::InTheWay(_))));
        }
        assert_eq!(fs::read_to_string(to.join("src/main.rs")).unwrap(), "theirs");
        assert!(!to.join("Cargo.toml").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn no_file_is_written_over() {
        let (root, from) = scratch("collides");
        let to = root.join("art.bs2d");
        write(to.join("levels.json"), "theirs");
        assert!(
            matches!(copy(&from, &to), Err(CopyCodeError::FileInTheWay(path)) if path.ends_with("levels.json"))
        );
        assert_eq!(fs::read_to_string(to.join("levels.json")).unwrap(), "theirs");
        assert!(!to.join("src").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_same_folder_by_another_path_is_left_alone() {
        let (root, from) = scratch("same");
        drop(copy(&from, &root.join("game.bs2d/../game.bs2d")).unwrap());
        assert_eq!(fs::read_to_string(from.join("src/main.rs")).unwrap(), "src/main.rs");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_copy_inside_the_project_doesnt_hold_itself() {
        let (root, from) = scratch("inside");
        let to = from.join("backup.bs2d");
        fs::create_dir_all(&to).unwrap();
        copy(&from, &to).unwrap().keep();
        assert!(to.join("src/main.rs").exists());
        assert!(!to.join("backup.bs2d").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_save_that_fails_leaves_only_what_was_there() {
        let (root, from) = scratch("undone");
        let to = root.join("copy.bs2d");
        drop(copy(&from, &to).unwrap());
        assert!(!to.exists());

        write(to.join("assets/theirs.txt"), "theirs");
        drop(copy(&from, &to).unwrap());
        assert_eq!(fs::read_dir(&to).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(to.join("assets/theirs.txt")).unwrap(), "theirs");
        assert!(!to.join("assets/readme.txt").exists());
        copy(&from, &to).unwrap().keep();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_is_refused_and_one_to_nothing_skipped() {
        use std::os::unix::fs::symlink;
        let (root, from) = scratch("links");
        let to = root.join("copy.bs2d");
        symlink("someone@host.123", from.join("src/.#main.rs")).unwrap();
        symlink("levels.json", from.join("same.json")).unwrap();
        copy(&from, &to).unwrap().keep();
        assert!(fs::symlink_metadata(to.join("src/.#main.rs")).is_err());
        assert_eq!(fs::read_to_string(to.join("same.json")).unwrap(), "levels.json");
        assert!(!fs::symlink_metadata(to.join("same.json")).unwrap().is_symlink());

        symlink("..", from.join("src/up")).unwrap();
        let to = root.join("other.bs2d");
        let Err(e) = copy(&from, &to) else { panic!("copied") };
        assert!(e.to_string().contains("links to folders"), "{e}");
        assert!(!to.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
