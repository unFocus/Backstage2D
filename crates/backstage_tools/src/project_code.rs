//! A project's game code on disk, for Save As. The editor doesn't keep code
//! in the document: the files are the truth (ADR 0009's addendum), so
//! saving to a new folder copies them from the old one.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// What a project's code is made of, in its folder. Build output
/// (`target/`) isn't.
const CODE: [&str; 6] = ["src", "Cargo.toml", "Cargo.lock", "build.rs", ".cargo", "rust-toolchain.toml"];

#[derive(Debug, thiserror::Error)]
pub enum CopyCodeError {
    #[error(
        "{0} already has game code, which saving there would mix with this project's. Choose another folder."
    )]
    InTheWay(PathBuf),
    #[error("copying the game code: {path}: {source}")]
    Io { path: PathBuf, source: io::Error },
}

/// Code copied to a new folder, removed again unless the save it's for
/// succeeds ([`keep`](Self::keep)): what's left would be in the next try's way.
#[must_use]
pub struct CodeCopy {
    copied: Vec<PathBuf>,
}

impl CodeCopy {
    /// Copies the code of the project in `from` (`None` if it was never
    /// saved) to `to`, unless they're the same folder. Refuses a `to` that
    /// has code already, whether or not `from` does.
    pub fn start(from: Option<&Path>, to: &Path) -> Result<Self, CopyCodeError> {
        let mut copy = Self { copied: Vec::new() };
        if from.is_some_and(|from| same_folder(from, to)) {
            return Ok(copy);
        }
        if CODE.iter().any(|name| fs::symlink_metadata(to.join(name)).is_ok()) {
            return Err(CopyCodeError::InTheWay(to.to_owned()));
        }
        let Some(from) = from else { return Ok(copy) };
        // Listed before anything is written: `to` may be inside `from`.
        let mut entries = Vec::new();
        for name in CODE {
            let path = from.join(name);
            if fs::symlink_metadata(&path).is_ok() {
                list(&path, Path::new(name), &mut entries)
                    .map_err(|source| CopyCodeError::Io { path, source })?;
            }
        }
        if entries.is_empty() {
            return Ok(copy);
        }
        fs::create_dir_all(to).map_err(|source| CopyCodeError::Io { path: to.to_owned(), source })?;
        copy.copied = CODE.iter().map(|name| to.join(name)).collect();
        for (name, is_dir) in entries {
            let (source, target) = (from.join(&name), to.join(&name));
            let done =
                if is_dir { fs::create_dir_all(&target) } else { fs::copy(&source, &target).map(drop) };
            done.map_err(|e| CopyCodeError::Io { path: source, source: e })?;
        }
        Ok(copy)
    }

    pub fn keep(mut self) {
        self.copied.clear();
    }
}

impl Drop for CodeCopy {
    fn drop(&mut self) {
        for path in &self.copied {
            let _ = if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) };
        }
    }
}

/// Whether `a` and `b` are the same existing folder.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Adds the file or folder at `path`, and all in it, to `entries` as `name`
/// and whether it's a folder. A link to a file counts as the file; a link to
/// a folder is refused, since it may lead back up.
fn list(path: &Path, name: &Path, entries: &mut Vec<(PathBuf, bool)>) -> io::Result<()> {
    let is_dir = fs::metadata(path)?.is_dir();
    if is_dir && fs::symlink_metadata(path)?.is_symlink() {
        return Err(io::Error::other(format!("{} is a link to a folder", name.display())));
    }
    entries.push((name.to_owned(), is_dir));
    if is_dir {
        for entry in fs::read_dir(path)? {
            let entry = entry?;
            list(&entry.path(), &name.join(entry.file_name()), entries)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("backstage-code-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let from = root.join("game.bs2d");
        for (path, text) in [
            ("Cargo.toml", "[package]"),
            ("src/main.rs", "fn main() {}"),
            ("src/levels/one.rs", "// one"),
            (".cargo/config.toml", "[build]"),
            ("target/debug/game", "huge"),
            ("notes.txt", "not code"),
        ] {
            fs::create_dir_all(from.join(path).parent().unwrap()).unwrap();
            fs::write(from.join(path), text).unwrap();
        }
        (root, from)
    }

    #[test]
    fn the_code_goes_along_without_build_output() {
        let (root, from) = scratch("copies");
        let to = root.join("copy.bs2d");
        CodeCopy::start(Some(&from), &to).unwrap().keep();
        for path in ["Cargo.toml", "src/main.rs", "src/levels/one.rs", ".cargo/config.toml"] {
            assert_eq!(fs::read(to.join(path)).unwrap(), fs::read(from.join(path)).unwrap(), "{path}");
        }
        assert!(!to.join("target").exists());
        assert!(!to.join("notes.txt").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn code_already_there_is_never_touched() {
        let (root, from) = scratch("refuses");
        let to = root.join("other.bs2d");
        fs::create_dir_all(to.join("src")).unwrap();
        fs::write(to.join("src/main.rs"), "theirs").unwrap();
        for from in [Some(from.as_path()), None] {
            assert!(matches!(CodeCopy::start(from, &to), Err(CopyCodeError::InTheWay(_))));
        }
        assert_eq!(fs::read_to_string(to.join("src/main.rs")).unwrap(), "theirs");
        assert!(!to.join("Cargo.toml").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn the_same_folder_by_another_path_is_left_alone() {
        let (root, from) = scratch("same");
        drop(CodeCopy::start(Some(&from), &root.join("game.bs2d/../game.bs2d")).unwrap());
        assert_eq!(fs::read_to_string(from.join("src/main.rs")).unwrap(), "fn main() {}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_save_that_fails_leaves_no_code_behind() {
        let (root, from) = scratch("undone");
        let to = root.join("copy.bs2d");
        drop(CodeCopy::start(Some(&from), &to).unwrap());
        assert!(!to.join("src").exists() && !to.join("Cargo.toml").exists());
        CodeCopy::start(Some(&from), &to).unwrap().keep();
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_folder_is_refused() {
        let (root, from) = scratch("links");
        std::os::unix::fs::symlink("..", from.join("src/up")).unwrap();
        let to = root.join("copy.bs2d");
        let Err(e) = CodeCopy::start(Some(&from), &to) else { panic!("copied") };
        assert!(e.to_string().contains("link to a folder"), "{e}");
        assert!(!to.exists());
        fs::remove_dir_all(root).unwrap();
    }
}
