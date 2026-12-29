//! The files of a project's game code (EP-33), for the Library: what's in
//! `src/`. The files on disk are the truth (ADR 0009's addendum), and other
//! programs change them, so the list is made again when they do.

use crate::game_build::has_code;
use backstage_core::fnv::Fnv1a;
use gtk::{gio, glib, prelude::*};
use relm4::gtk;
use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

/// The folder of a project that its code is in.
pub const FOLDER: &str = "src";

/// How long to wait for more changes before listing the files again.
const SETTLE: Duration = Duration::from_millis(200);

/// How often to start over when folders come and go while they're listed. The
/// changes after that are told of too.
const WATCH_TRIES: u32 = 5;

/// A code file, by a hash of its path in `src/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CodeId(u64);

impl CodeId {
    pub(crate) fn of(name: &str) -> Self {
        let mut hash = Fnv1a::default();
        hash.write(name.as_bytes());
        Self(hash.finish())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeFile {
    pub id: CodeId,
    /// Its path in `src/`, with `/` on every system.
    pub name: String,
    /// Its path in the project.
    pub path: PathBuf,
}

/// What's in a project's `src/`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CodeFiles {
    /// By name, each folder's own files before those of the folders in it.
    pub files: Vec<CodeFile>,
    /// `src/` and the folders in it, by their paths in the project.
    folders: Vec<PathBuf>,
}

impl CodeFiles {
    /// The code of the project in `dir`: nothing if it has no game code.
    /// Hidden files (editors keep their own beside the code) are left out,
    /// and links to folders, which may lead back up. A folder that can't be
    /// read counts as empty.
    pub fn list(dir: &Path) -> Self {
        let mut list = Self::default();
        let src = Path::new(FOLDER);
        if has_code(dir) && fs::symlink_metadata(dir.join(src)).is_ok_and(|m| m.is_dir()) {
            list.add_folder(dir, src, "");
        }
        list
    }

    fn add_folder(&mut self, dir: &Path, folder: &Path, prefix: &str) {
        self.folders.push(folder.to_owned());
        let mut entries: Vec<_> = fs::read_dir(dir.join(folder)).into_iter().flatten().flatten().collect();
        entries.sort_by_key(|e| (e.file_name().to_string_lossy().to_lowercase(), e.file_name()));
        let mut inner = Vec::new();
        for entry in entries {
            let file_name = entry.file_name();
            let shown = file_name.to_string_lossy();
            if shown.starts_with('.') {
                continue;
            }
            let (name, path) = (format!("{prefix}{shown}"), folder.join(&file_name));
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                inner.push((path, name));
            } else if dir.join(&path).is_file() {
                self.files.push(CodeFile { id: CodeId::of(&name), name, path });
            }
        }
        for (path, name) in inner {
            self.add_folder(dir, &path, &format!("{name}/"));
        }
    }

    pub fn get(&self, id: CodeId) -> Option<&CodeFile> {
        self.files.iter().find(|file| file.id == id)
    }
}

/// The open project's code files, and the watch kept on them.
pub struct CodeWatch {
    project: Option<PathBuf>,
    files: CodeFiles,
    monitors: Vec<gio::FileMonitor>,
    /// A change is waiting to be told.
    pending: Rc<Cell<bool>>,
    changed: Rc<dyn Fn()>,
}

impl CodeWatch {
    /// `changed` is called when files may have changed since they were listed.
    pub fn new(changed: impl Fn() + 'static) -> Self {
        Self {
            project: None,
            files: CodeFiles::default(),
            monitors: Vec::new(),
            pending: Rc::default(),
            changed: Rc::new(changed),
        }
    }

    pub fn files(&self) -> &CodeFiles {
        &self.files
    }

    /// Lists the files of the project in `dir` (`None`: there's none, or it
    /// was never saved), unless it's the one listed already.
    pub fn show(&mut self, dir: Option<&Path>) {
        if self.project.as_deref() != dir {
            self.project = dir.map(Path::to_owned);
            self.relist();
        }
    }

    /// Lists the files again. Returns whether they're others than before.
    pub fn refresh(&mut self) -> bool {
        self.relist()
    }

    fn relist(&mut self) -> bool {
        let list = |project: &Option<PathBuf>| project.as_deref().map(CodeFiles::list).unwrap_or_default();
        let mut files = list(&self.project);
        // Again even for the same folders: one may be another by the same name,
        // which the old watch doesn't see on every system. What changed before
        // the watch began is found by listing again, and a new folder watched.
        for _ in 0..WATCH_TRIES {
            self.watch(&files.folders);
            let now = list(&self.project);
            let watched = now.folders == files.folders;
            files = now;
            if watched {
                break;
            }
        }
        let changed = files != self.files;
        self.files = files;
        changed
    }

    /// Watches the project's own folder, where `src/` may appear, and
    /// `folders`. Without a watch (the system may be out of them), the list
    /// is as old as the project's opening.
    fn watch(&mut self, folders: &[PathBuf]) {
        for monitor in self.monitors.drain(..) {
            monitor.cancel();
        }
        let Some(project) = &self.project else { return };
        for folder in std::iter::once(project.clone()).chain(folders.iter().map(|f| project.join(f))) {
            let file = gio::File::for_path(&folder);
            let watched =
                file.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, None::<&gio::Cancellable>);
            let monitor = match watched {
                Ok(monitor) => monitor,
                Err(e) => {
                    eprintln!("watching {}: {e}", folder.display());
                    continue;
                }
            };
            let (pending, changed) = (self.pending.clone(), self.changed.clone());
            monitor.connect_changed(move |_, _, _, _| {
                if !pending.replace(true) {
                    let (pending, changed) = (pending.clone(), changed.clone());
                    glib::timeout_add_local_once(SETTLE, move || {
                        pending.set(false);
                        changed();
                    });
                }
            });
            self.monitors.push(monitor);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(name: &str, files: &[&str]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("backstage-code-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for file in files {
            let path = dir.join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        CodeFiles::list(dir).files.into_iter().map(|f| f.name).collect()
    }

    #[test]
    fn files_in_src_are_listed_folder_by_folder() {
        let dir = project(
            "listed",
            &[
                "Cargo.toml",
                "project.ron",
                "src/main.rs",
                "src/Game.rs",
                "src/levels/two.rs",
                "src/levels/data/one.json",
                "src/.main.rs.swp",
                "src/.git/HEAD",
            ],
        );
        assert_eq!(names(&dir), ["Game.rs", "main.rs", "levels/two.rs", "levels/data/one.json"]);
        let files = CodeFiles::list(&dir);
        let two = &files.files[2];
        assert_eq!(two.path, Path::new("src/levels/two.rs"));
        assert_eq!(files.get(two.id), Some(two));
        assert_eq!(files.get(CodeId::of("gone.rs")), None);
        assert_eq!(files.folders.len(), 3);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_project_without_game_code_lists_nothing() {
        let dir = project("none", &["project.ron", "src/main.rs"]);
        assert_eq!(CodeFiles::list(&dir), CodeFiles::default());
        fs::write(dir.join("Cargo.toml"), "").unwrap();
        assert_eq!(names(&dir), ["main.rs"]);
        fs::remove_dir_all(dir.join("src")).unwrap();
        assert_eq!(CodeFiles::list(&dir), CodeFiles::default());
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn links_to_folders_arent_followed() {
        use std::os::unix::fs::symlink;
        let dir = project("links", &["Cargo.toml", "shared.rs", "src/main.rs"]);
        symlink("..", dir.join("src/up")).unwrap();
        symlink("../shared.rs", dir.join("src/shared.rs")).unwrap();
        symlink("/nowhere", dir.join("src/lost.rs")).unwrap();
        assert_eq!(names(&dir), ["main.rs", "shared.rs"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
