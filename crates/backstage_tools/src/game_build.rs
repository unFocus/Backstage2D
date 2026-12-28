//! Building a project's game code for Play (ADR 0009's addendum, PB-14).
//!
//! A project with game code is a Rust project: its folder has a
//! `Cargo.toml`, and `cargo build` there makes the player with that code
//! built in. The build output goes to a cache folder outside the project
//! ([`target_dir`]), since it can run to gigabytes.
//!
//! Building runs the project's code already (build scripts, macros), so the
//! app asks first ([`crate::trust`]). Nothing here checks that.

use crate::stderr_tail::StderrTail;
use backstage_core::fnv::Fnv1a;
use std::ffi::OsStr;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// The file that makes a project folder a Rust project.
pub const MANIFEST: &str = "Cargo.toml";

/// How many of cargo's last lines a report shows.
const TAIL_LINES: usize = 30;

/// Build numbers are unique in this process.
static NEXT_BUILD: AtomicU64 = AtomicU64::new(1);

/// Whether the project in `dir` has game code.
pub fn has_code(dir: &Path) -> bool {
    dir.join(MANIFEST).is_file()
}

/// Where the game of the project in `project` is built: a folder of its own
/// in `cache_dir`, named by a hash of the project's full path. Short, since
/// Windows limits how long the paths under it can get.
pub fn target_dir(cache_dir: &Path, project: &Path) -> PathBuf {
    let mut hash = Fnv1a::default();
    hash.write(project.as_os_str().as_encoded_bytes());
    cache_dir.join("games").join(format!("{:016x}", hash.finish()))
}

/// The user's `cargo`: `$CARGO` (set when cargo started the editor), else
/// the first on `PATH`, else rustup's in `$CARGO_HOME/bin` or `~/.cargo/bin`
/// (an editor started from the desktop often lacks the shell's `PATH`).
pub fn find_cargo() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = var("CARGO_HOME").map(PathBuf::from).or_else(|| Some(std::env::home_dir()?.join(".cargo")));
    find_cargo_in(var("CARGO").as_deref(), var("PATH").as_deref(), home.as_deref())
}

fn find_cargo_in(cargo: Option<&OsStr>, path: Option<&OsStr>, cargo_home: Option<&Path>) -> Option<PathBuf> {
    let name = format!("cargo{}", std::env::consts::EXE_SUFFIX);
    let on_path = path.into_iter().flat_map(std::env::split_paths).filter(|dir| dir.is_absolute());
    cargo
        .map(PathBuf::from)
        .into_iter()
        .chain(on_path.map(|dir| dir.join(&name)))
        .chain(cargo_home.map(|dir| dir.join("bin").join(&name)))
        .find(|file| file.is_file())
}

/// The one program a build made, from cargo's JSON messages.
fn built_program(messages: &str) -> Result<PathBuf, String> {
    let mut programs: Vec<PathBuf> = messages
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact")
        .filter(|m| m["target"]["kind"].as_array().is_some_and(|kinds| kinds.iter().any(|k| k == "bin")))
        .filter_map(|m| m["executable"].as_str().map(PathBuf::from))
        .collect();
    match programs.len() {
        1 => Ok(programs.remove(0)),
        0 => Err("The project's code has no program to run: it needs a src/main.rs.".into()),
        n => {
            let names: Vec<_> =
                programs.iter().filter_map(|p| p.file_stem()).map(|n| n.to_string_lossy()).collect();
            Err(format!("The project's code makes {n} programs ({}); Play needs just one.", names.join(", ")))
        }
    }
}

/// Why a build failed: the end of what cargo said, or how it ended if it
/// said nothing (killed when memory ran out, say).
fn failure(status: ExitStatus, tail: &[String]) -> String {
    let said = tail.join("\n");
    if said.trim().is_empty() { format!("cargo said nothing and stopped ({status}).") } else { said }
}

/// One `cargo build`. Its thread reaps it, unless [`GameBuilds::stop`]
/// takes it first.
struct Run {
    child: Mutex<Option<Child>>,
}

/// The build Play waits for: at most one.
#[derive(Default)]
pub struct GameBuilds {
    current: Option<(u64, Arc<Run>)>,
}

impl GameBuilds {
    /// The number of the build that was started last, until it's
    /// [`stop`](Self::stop)ped or [`finish`](Self::finish)ed.
    pub fn current(&self) -> Option<u64> {
        self.current.as_ref().map(|(build, _)| *build)
    }

    /// Stops any running build and builds the project in `project` with
    /// `cargo`, into `target`. `emit` is called from a background thread
    /// with the build's number and the program it made, or why it failed.
    /// It isn't called for a build that was stopped.
    pub fn start(
        &mut self,
        cargo: &Path,
        project: &Path,
        target: &Path,
        emit: impl FnOnce(u64, Result<PathBuf, String>) + Send + 'static,
    ) -> io::Result<u64> {
        self.stop();
        let mut command = Command::new(cargo);
        command
            // No colour codes, which the alert would show, whatever the user's
            // own settings.
            .args(["build", "--color=never", "--message-format=json-render-diagnostics", "--target-dir"])
            .arg(target)
            // For its `.cargo/config.toml` and `rust-toolchain.toml` too.
            .current_dir(project)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        // A group of its own, so stopping it stops its compilers too.
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        let mut child =
            command.spawn().map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", cargo.display())))?;
        let mut stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let build = NEXT_BUILD.fetch_add(1, Ordering::Relaxed);
        let run = Arc::new(Run { child: Mutex::new(Some(child)) });
        self.current = Some((build, run.clone()));
        // Both pipes are read at once, so cargo never waits on a full one.
        let messages =
            std::thread::Builder::new().name(format!("build-{build}-messages")).spawn(move || {
                let mut bytes = Vec::new();
                let _ = stdout.read_to_end(&mut bytes);
                String::from_utf8_lossy(&bytes).into_owned()
            })?;
        StderrTail::follow(stderr, format!("build-{build}"), "cargo: ", TAIL_LINES, move |tail| {
            let messages = messages.join().unwrap_or_default();
            // Its output closed, so it's exiting, or was stopped.
            let status = loop {
                let mut child = run.child.lock().unwrap();
                match child.as_mut().map(Child::try_wait) {
                    None => return,
                    Some(Ok(None)) => {}
                    Some(Ok(Some(status))) => break Ok(status),
                    Some(Err(e)) => break Err(e),
                }
                drop(child);
                std::thread::sleep(Duration::from_millis(10));
            };
            let result = match status {
                Ok(status) if status.success() => built_program(&messages),
                Ok(status) => Err(failure(status, &tail)),
                Err(e) => Err(format!("Could not wait for cargo: {e}")),
            };
            emit(build, result);
        })?;
        Ok(build)
    }

    /// Whether `build` is the one Play waits for, which it then no longer
    /// is. A result that arrives after its build was stopped or replaced
    /// isn't.
    pub fn finish(&mut self, build: u64) -> bool {
        let current = self.current() == Some(build);
        if current {
            self.current = None;
        }
        current
    }

    /// Stops the running build, if any, and its compilers.
    pub fn stop(&mut self) {
        let Some((_, run)) = self.current.take() else { return };
        let Some(mut child) = run.child.lock().unwrap().take() else { return };
        // Not after it's reaped: its number may be another process's by then.
        #[cfg(unix)]
        if matches!(child.try_wait(), Ok(None)) {
            let group = rustix::process::Pid::from_child(&child);
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        // On Windows, cargo's job object ends its compilers with it.
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for GameBuilds {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artifact(kind: &str, name: &str, executable: &str) -> String {
        format!(
            r#"{{"reason":"compiler-artifact","target":{{"kind":["{kind}"],"name":"{name}"}},"executable":{executable}}}"#
        )
    }

    #[test]
    fn the_one_program_is_found_among_cargos_messages() {
        let messages = [
            artifact("lib", "engine", "null"),
            artifact("custom-build", "build-script-build", "null"),
            "not json".into(),
            artifact("bin", "game", r#""/cache/debug/game""#),
            r#"{"reason":"build-finished","success":true}"#.into(),
        ];
        assert_eq!(built_program(&messages.join("\n")), Ok("/cache/debug/game".into()));
    }

    #[test]
    fn no_program_or_several_is_an_error() {
        assert!(built_program(&artifact("lib", "game", "null")).unwrap_err().contains("src/main.rs"));
        let two = [artifact("bin", "a", r#""/c/a""#), artifact("bin", "b", r#""/c/b""#)].join("\n");
        assert!(built_program(&two).unwrap_err().contains("2 programs (a, b)"));
    }

    /// Exit statuses can only be made up on Unix.
    #[cfg(unix)]
    #[test]
    fn a_failure_always_says_something() {
        use std::os::unix::process::ExitStatusExt;
        let killed = ExitStatus::from_raw(9);
        assert!(failure(killed, &[]).contains("signal: 9"));
        assert!(failure(killed, &["".into()]).contains("signal: 9"));
        assert_eq!(failure(ExitStatus::from_raw(101 << 8), &["error: a".into(), "b".into()]), "error: a\nb");
    }

    #[test]
    fn cargo_is_looked_for_in_order() {
        let root = std::env::temp_dir().join(format!("backstage-find-cargo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let name = format!("cargo{}", std::env::consts::EXE_SUFFIX);
        let [given, on_path, rustup] = ["given", "path", "home/bin"].map(|dir| {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            let file = root.join(dir).join(&name);
            std::fs::write(&file, "").unwrap();
            file
        });
        let path = std::env::join_paths([root.join("nothing-here"), root.join("path")]).unwrap();
        let home = root.join("home");
        let find = |cargo: Option<&Path>, path: Option<&OsStr>| {
            find_cargo_in(cargo.map(Path::as_os_str), path, Some(&home))
        };
        assert_eq!(find(Some(&given), Some(&path)), Some(given.clone()));
        assert_eq!(find(Some(&root.join("gone")), Some(&path)), Some(on_path.clone()));
        assert_eq!(find(None, Some(&path)), Some(on_path));
        assert_eq!(find(None, Some(OsStr::new("relative"))), Some(rustup.clone()));
        assert_eq!(find(None, None), Some(rustup));
        assert_eq!(find_cargo_in(None, None, None), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn each_project_is_built_in_a_folder_of_its_own() {
        let dir = |project: &str| target_dir(Path::new("/cache"), Path::new(project));
        assert_eq!(dir("/a.bs2d"), dir("/a.bs2d"));
        assert_ne!(dir("/a.bs2d"), dir("/b.bs2d"));
        // FNV-1a's published hash of "a".
        assert_eq!(dir("a"), Path::new("/cache/games/af63dc4c8601ec8c"));
    }
}
