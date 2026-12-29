//! Publishing a project with game code (PB-14): a folder with its program,
//! built for the platform the editor runs on, and its movie beside it, where
//! the player looks for it (`backstage_player::run_folder`). Pure filesystem
//! logic, unit-tested without GTK; [`crate::game_build`] makes the program.

use backstage_core::{GAME_MOVIE, MOVIE_EXTENSION, PublishSettings};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, thiserror::Error)]
pub enum GamePublishError {
    #[error("{} is a file, not a folder", .0.display())]
    NotAFolder(PathBuf),
    #[error(
        "{} has something else in it, not a published game. Move it away, or choose another output in \
         Properties.",
        .0.display()
    )]
    InTheWay(PathBuf),
    #[error("{}: {source}", .path.display())]
    Io { path: PathBuf, source: io::Error },
}

/// What file managers leave in a folder and don't show.
const HIDDEN: [&str; 3] = [".DS_Store", "Thumbs.db", "desktop.ini"];

/// Where a game goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub folder: PathBuf,
    /// The program's file name in it.
    pub program: String,
}

impl Destination {
    /// For the project saved in `project`: named and placed as its movie
    /// would be ([`backstage_core::movie_path`]), but a folder that says
    /// which platform it's for. `None` if the project's path has no name.
    pub fn of(project: &Path, publish: &PublishSettings) -> Option<Self> {
        Self::on(project, publish, std::env::consts::OS, std::env::consts::EXE_SUFFIX)
    }

    fn on(project: &Path, publish: &PublishSettings, os: &str, exe_suffix: &str) -> Option<Self> {
        let movie = backstage_core::movie_path(Some(project), publish)?;
        let name = movie.file_name()?.to_string_lossy().into_owned();
        let name = name.strip_suffix(&format!(".{MOVIE_EXTENSION}")).unwrap_or(&name);
        Some(Self {
            folder: movie.with_file_name(format!("{name}-{os}")),
            program: format!("{name}{exe_suffix}"),
        })
    }

    /// Whether a game can be published here: the folder is missing, has a
    /// game that this one replaces, or is empty: of anything but what an
    /// interrupted publish or a file manager left, which nobody would see.
    pub fn check(&self) -> Result<(), GamePublishError> {
        let io = |source| GamePublishError::Io { path: self.folder.clone(), source };
        match fs::metadata(&self.folder) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(io(e)),
            Ok(meta) if !meta.is_dir() => return Err(GamePublishError::NotAFolder(self.folder.clone())),
            Ok(_) => {}
        }
        if self.folder.join(GAME_MOVIE).is_file() {
            return Ok(());
        }
        let ours = [&*self.program, GAME_MOVIE].map(|name| [temporary(name), aside(name)]).concat();
        for entry in fs::read_dir(&self.folder).map_err(io)? {
            let name = entry.map_err(io)?.file_name();
            if !HIDDEN.iter().any(|hidden| name == *hidden) && !ours.iter().any(|ours| name == **ours) {
                return Err(GamePublishError::InTheWay(self.folder.clone()));
            }
        }
        Ok(())
    }

    /// Writes the game: a copy of `program`, and `movie`. Other files in the
    /// folder stay. Both are written in full before either replaces an older
    /// one, and if that fails the folder is as it was.
    pub fn write(&self, program: &Path, movie: &[u8]) -> Result<(), GamePublishError> {
        self.check()?;
        self.replace(program, movie)
    }

    fn replace(&self, program: &Path, movie: &[u8]) -> Result<(), GamePublishError> {
        let is_new = !self.folder.exists();
        fs::create_dir_all(&self.folder)
            .map_err(|source| GamePublishError::Io { path: self.folder.clone(), source })?;
        let to_program = self.folder.join(&self.program);
        let old_program = self.folder.join(aside(&self.program));
        let new_program = self.folder.join(temporary(&self.program));
        let new_movie = self.folder.join(temporary(GAME_MOVIE));
        let written = (|| {
            let at = |path: &Path| {
                let path = path.to_owned();
                move |source| GamePublishError::Io { path, source }
            };
            // This keeps it executable.
            fs::copy(program, &new_program).map_err(at(&new_program))?;
            fs::write(&new_movie, movie).map_err(at(&new_movie))?;
            let had_program = to_program.exists();
            if had_program {
                fs::copy(&to_program, &old_program).map_err(at(&old_program))?;
            }
            // The program first: Windows refuses to replace one that's
            // running, and then the old game is still whole.
            fs::rename(&new_program, &to_program).map_err(at(&to_program))?;
            let to = self.folder.join(GAME_MOVIE);
            fs::rename(&new_movie, &to).map_err(|source| {
                let _ = if had_program {
                    fs::rename(&old_program, &to_program)
                } else {
                    fs::remove_file(&to_program)
                };
                GamePublishError::Io { path: to.clone(), source }
            })
        })();
        for path in [&new_program, &new_movie, &old_program] {
            let _ = fs::remove_file(path);
        }
        if written.is_err() && is_new {
            let _ = fs::remove_dir(&self.folder);
        }
        written
    }
}

/// The new `name` until it's whole. Always the same, so that the next publish
/// clears up after one that was interrupted.
fn temporary(name: &str) -> String {
    format!(".{name}.new")
}

/// A copy of the old `name`, to put back if the rest can't be replaced.
fn aside(name: &str) -> String {
    format!(".{name}.old")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("backstage-game-publish-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> =
            fs::read_dir(dir).unwrap().map(|f| f.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }

    #[test]
    fn a_game_goes_where_its_movie_would_and_names_its_platform() {
        let on = |output: Option<&str>, os, exe| {
            let publish = PublishSettings { title: String::new(), output: output.map(Into::into) };
            let to = Destination::on(Path::new("/work/my game.bs2d"), &publish, os, exe).unwrap();
            (to.folder, to.program)
        };
        assert_eq!(on(None, "linux", ""), ("/work/my game-linux".into(), "my game".into()));
        assert_eq!(on(None, "windows", ".exe"), ("/work/my game-windows".into(), "my game.exe".into()));
        assert_eq!(on(Some("out/foo.bs2m"), "macos", ""), ("/work/out/foo-macos".into(), "foo".into()));
        assert_eq!(on(Some("v1.2"), "linux", ""), ("/work/v1.2-linux".into(), "v1.2".into()));
    }

    #[test]
    fn publishing_again_replaces_the_game_and_nothing_else() {
        let root = scratch("again");
        let built = root.join("built");
        let to = Destination { folder: root.join("out/game-linux"), program: "game".into() };
        fs::write(&built, "one").unwrap();
        to.write(&built, b"movie one").unwrap();
        assert_eq!(files(&to.folder), ["game", GAME_MOVIE]);
        fs::write(to.folder.join("README"), "mine").unwrap();
        fs::write(&built, "two").unwrap();
        to.write(&built, b"movie two").unwrap();
        assert_eq!(files(&to.folder), ["README", "game", GAME_MOVIE]);
        assert_eq!(fs::read(to.folder.join("game")).unwrap(), b"two");
        assert_eq!(fs::read(to.folder.join(GAME_MOVIE)).unwrap(), b"movie two");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_with_something_else_is_left_alone() {
        let root = scratch("in-the-way");
        let built = root.join("built");
        fs::write(&built, "game").unwrap();
        let to = Destination { folder: root.join("photos"), program: "game".into() };
        fs::create_dir(&to.folder).unwrap();
        to.check().unwrap();
        fs::write(to.folder.join("photo"), "").unwrap();
        assert!(matches!(to.write(&built, b""), Err(GamePublishError::InTheWay(_))));
        assert_eq!(files(&to.folder), ["photo"]);
        let to = Destination { folder: built.clone(), program: "game".into() };
        assert!(matches!(to.check(), Err(GamePublishError::NotAFolder(_))));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failure_leaves_nothing_behind() {
        let root = scratch("fails");
        let to = Destination { folder: root.join("game-linux"), program: "game".into() };
        assert!(matches!(to.write(&root.join("gone"), b""), Err(GamePublishError::Io { .. })));
        assert_eq!(files(&root), Vec::<String>::new());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_movie_that_cant_be_replaced_keeps_the_old_program() {
        let root = scratch("half");
        let built = root.join("built");
        fs::write(&built, "two").unwrap();
        let to = Destination { folder: root.join("game-linux"), program: "game".into() };
        // A folder in the movie's place can't be replaced by a file.
        fs::create_dir_all(to.folder.join(GAME_MOVIE).join("in it")).unwrap();
        assert!(matches!(to.replace(&built, b""), Err(GamePublishError::Io { .. })));
        assert_eq!(files(&to.folder), [GAME_MOVIE], "there was no program");
        fs::write(to.folder.join("game"), "one").unwrap();
        assert!(matches!(to.replace(&built, b""), Err(GamePublishError::Io { .. })));
        assert_eq!(files(&to.folder), ["game", GAME_MOVIE]);
        assert_eq!(fs::read(to.folder.join("game")).unwrap(), b"one");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_folder_that_looks_empty_is() {
        let root = scratch("leftovers");
        let built = root.join("built");
        fs::write(&built, "game").unwrap();
        let to = Destination { folder: root.join("game-linux"), program: "game".into() };
        fs::create_dir(&to.folder).unwrap();
        for name in [".DS_Store", ".game.new", ".game.old", ".game.bs2m.new"] {
            fs::write(to.folder.join(name), "left").unwrap();
        }
        to.write(&built, b"movie").unwrap();
        assert_eq!(files(&to.folder), [".DS_Store", "game", GAME_MOVIE]);
        assert_eq!(fs::read(to.folder.join("game")).unwrap(), b"game");
        fs::remove_dir_all(root).unwrap();
    }
}
