//! Who owns the files in the runtime directory, and sweeping up after
//! processes that died without cleaning up.
//!
//! Runtime files carry their owner's process id in their name
//! (`stage-<pid>-<generation>.frames`, `play-<pid>.bs2m`). Each process that
//! uses the directory also holds an exclusive lock on `owner-<pid>.lock` for
//! as long as it lives ([`claim`], which [`crate::runtime_dir`] calls). The
//! OS drops the lock when the process dies, however it dies, so a lock that
//! can be taken means its files are left over. This is the same std file
//! locking the editor's recovery directories use, and unlike asking whether
//! a pid is alive it works on every OS and isn't fooled by a reused pid.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// The lock a process holds while it uses `dir`.
fn lock_path(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("owner-{pid}.lock"))
}

/// Takes this process's lock in `dir`, once per directory, and keeps it
/// until the process ends.
pub(crate) fn claim(dir: &Path) -> io::Result<()> {
    static HELD: Mutex<Vec<(PathBuf, File)>> = Mutex::new(Vec::new());
    let mut held = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if held.iter().any(|(d, _)| d == dir) {
        return Ok(());
    }
    let path = lock_path(dir, std::process::id());
    let file = OpenOptions::new().write(true).create(true).truncate(false).open(&path)?;
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(io::Error::new(
                io::ErrorKind::WouldBlock,
                format!("{} is locked by another process", path.display()),
            ));
        }
        Err(TryLockError::Error(e)) => return Err(e),
    }
    held.push((dir.to_owned(), file));
    Ok(())
}

/// Removes the runtime files of processes that are gone. Errors (a missing
/// directory, a file already removed) are ignored: this only tidies up.
pub fn sweep_stale() {
    if let Ok(dir) = crate::runtime_dir() {
        sweep_in(&dir, std::process::id());
    }
}

/// [`sweep_stale`] for `dir`, never touching `own_pid`'s files.
pub fn sweep_in(dir: &Path, own_pid: u32) {
    let mut by_owner: BTreeMap<u32, Vec<PathBuf>> = BTreeMap::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if let Some(pid) = owner_pid(&entry.file_name().to_string_lossy()).filter(|&pid| pid != own_pid) {
            by_owner.entry(pid).or_default().push(entry.path());
        }
    }
    for (pid, files) in by_owner {
        if !owner_alive(&lock_path(dir, pid)) {
            for file in files {
                let _ = std::fs::remove_file(file);
            }
        }
    }
}

/// Whether some process holds the lock at `path`. The probe is a shared
/// lock: an owner's exclusive one blocks it, but another sweep's probe
/// doesn't, so two editors sweeping at once never take each other for the
/// owner. It's let go before this returns, so the files can be deleted
/// (Windows refuses to delete an open file).
fn owner_alive(path: &Path) -> bool {
    match File::open(path) {
        Ok(file) => matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)),
        Err(_) => false,
    }
}

/// The pid that owns a runtime file (`stage-<pid>-…`, `play-<pid>.bs2m`, or
/// `owner-<pid>.lock`).
fn owner_pid(file_name: &str) -> Option<u32> {
    file_name
        .strip_prefix("stage-")
        .or_else(|| file_name.strip_prefix("play-"))
        .or_else(|| file_name.strip_prefix("owner-"))
        .and_then(|rest| rest.split(['-', '.']).next())
        .and_then(|pid| pid.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tempdir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("bs-runtime-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn owner_pid_parses_runtime_file_names() {
        assert_eq!(owner_pid("stage-1234-7.frames"), Some(1234));
        assert_eq!(owner_pid("play-12.bs2m"), Some(12));
        assert_eq!(owner_pid("owner-99.lock"), Some(99));
        assert_eq!(owner_pid("tools-99-1.sock"), None);
        assert_eq!(owner_pid("stage-abc-1.frames"), None);
        assert_eq!(owner_pid("other-1234-1"), None);
        assert_eq!(owner_pid("stage-"), None);
    }

    #[test]
    fn files_of_owners_that_are_gone_are_swept() {
        let dir = tempdir("sweep");
        let own = 1;
        for name in [
            // Ours: kept, locked or not.
            "stage-1-1.frames",
            "play-1.bs2m",
            // Died before taking its lock, or the lock file went: swept.
            "stage-40-1.frames",
            // Died: its lock is free.
            "stage-41-1.frames",
            "stage-41-2.frames",
            "play-41.bs2m",
            "owner-41.lock",
            // Alive: holds its lock.
            "stage-42-1.frames",
            "owner-42.lock",
            // Not runtime files.
            "notes.txt",
            "stage-abc.frames",
        ] {
            std::fs::write(dir.join(name), b"").unwrap();
        }
        let alive = File::options().write(true).open(dir.join("owner-42.lock")).unwrap();
        alive.try_lock().unwrap();

        sweep_in(&dir, own);

        assert_eq!(
            names(&dir),
            [
                "notes.txt",
                "owner-42.lock",
                "play-1.bs2m",
                "stage-1-1.frames",
                "stage-42-1.frames",
                "stage-abc.frames"
            ]
        );
        drop(alive);
        sweep_in(&dir, own);
        assert_eq!(names(&dir), ["notes.txt", "play-1.bs2m", "stage-1-1.frames", "stage-abc.frames"]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_sweep_in_progress_doesnt_look_like_an_owner() {
        let dir = tempdir("probe");
        std::fs::write(dir.join("stage-41-1.frames"), b"").unwrap();
        std::fs::write(dir.join("owner-41.lock"), b"").unwrap();
        // Another sweep probing the same dead owner's lock right now.
        let probe = File::open(dir.join("owner-41.lock")).unwrap();
        probe.try_lock_shared().unwrap();
        sweep_in(&dir, 1);
        drop(probe);
        assert!(!dir.join("stage-41-1.frames").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_claimed_directory_is_never_swept_by_another() {
        let dir = tempdir("claim");
        claim(&dir).unwrap();
        claim(&dir).unwrap(); // Once per directory.
        let own = std::process::id();
        std::fs::write(dir.join(format!("play-{own}.bs2m")), b"").unwrap();
        // Another process's sweep sees our lock held.
        sweep_in(&dir, own + 1);
        assert_eq!(names(&dir), [format!("owner-{own}.lock"), format!("play-{own}.bs2m")]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
