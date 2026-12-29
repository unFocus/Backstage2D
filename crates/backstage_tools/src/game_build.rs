//! Building a project's game code for Play and Publish (ADR 0009's addendum, PB-14).
//!
//! A project with game code is a Rust project: its folder has a
//! `Cargo.toml`, and `cargo build` there makes the player with that code
//! built in. The build output goes to a cache folder outside the project
//! ([`target_dir`]), since it can run to gigabytes.
//!
//! Building runs the project's code already (build scripts, macros), so the
//! app asks first ([`crate::trust`]). Nothing here checks that.

use crate::process_tree;
use crate::stderr_tail::{Keep, StderrTail};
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

/// How much of what cargo says is kept for a report, in bytes: all of it,
/// but for a build gone wild.
const OUTPUT_LIMIT: usize = 4 << 20;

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

/// The user's `cargo`: the first on `PATH`, else rustup's in
/// `$CARGO_HOME/bin` or `~/.cargo/bin` (an editor started from the desktop
/// often lacks the shell's `PATH`), else `$CARGO`. That's set when cargo
/// started the editor, to one toolchain's own cargo, which unlike rustup's
/// doesn't look at the project's `rust-toolchain.toml`: so it comes last.
pub fn find_cargo() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
    find_cargo_in(var("CARGO").as_deref(), var("PATH").as_deref(), cargo_home().as_deref())
}

/// Cargo's own folder, `$CARGO_HOME` or `~/.cargo`.
fn cargo_home() -> Option<PathBuf> {
    let set = std::env::var_os("CARGO_HOME").filter(|v| !v.is_empty());
    set.map(PathBuf::from).or_else(|| Some(std::env::home_dir()?.join(".cargo")))
}

/// A file in a folder above `project` that a build there would obey, so
/// someone other than the project's author can decide what it runs: cargo's
/// configuration (which can name a compiler) or rustup's toolchain file. The
/// user's own, in cargo's home, doesn't count.
pub fn settings_above(project: &Path) -> io::Result<Option<PathBuf>> {
    settings_above_in(project, cargo_home().as_deref())
}

fn settings_above_in(project: &Path, cargo_home: Option<&Path>) -> io::Result<Option<PathBuf>> {
    let project = project.canonicalize()?;
    let cargo_home = cargo_home.and_then(|home| home.canonicalize().ok());
    for dir in project.ancestors().skip(1) {
        let cargo = dir.join(".cargo");
        let is_home = cargo_home.is_some() && cargo.canonicalize().ok() == cargo_home;
        let configs = ["config.toml", "config"].map(|name| cargo.join(name));
        let toolchains = ["rust-toolchain.toml", "rust-toolchain"].map(|name| dir.join(name));
        let configs = configs.into_iter().filter(|_| !is_home);
        if let Some(file) = configs.chain(toolchains).find(|file| file.symlink_metadata().is_ok()) {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

fn find_cargo_in(cargo: Option<&OsStr>, path: Option<&OsStr>, cargo_home: Option<&Path>) -> Option<PathBuf> {
    let name = format!("cargo{}", std::env::consts::EXE_SUFFIX);
    let on_path = path.into_iter().flat_map(std::env::split_paths).filter(|dir| dir.is_absolute());
    on_path
        .map(|dir| dir.join(&name))
        .chain(cargo_home.map(|dir| dir.join("bin").join(&name)))
        .chain(cargo.map(PathBuf::from))
        .find(|file| file.is_file())
}

/// A project's own game, built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltGame {
    pub program: PathBuf,
    /// Folders with shared libraries it may need: the build's, and Rust's.
    pub libraries: Vec<PathBuf>,
}

/// The variable the system finds shared libraries by.
const LIBRARY_PATH: &str = if cfg!(windows) {
    "PATH"
} else if cfg!(target_os = "macos") {
    "DYLD_FALLBACK_LIBRARY_PATH"
} else {
    "LD_LIBRARY_PATH"
};

impl BuiltGame {
    /// A command that runs it, finding shared libraries as it does under
    /// `cargo run`.
    pub fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        let mut paths = self.libraries.clone();
        match std::env::var_os(LIBRARY_PATH).filter(|v| !v.is_empty()) {
            Some(own) => paths.extend(std::env::split_paths(&own)),
            // What macOS looks in when it's unset.
            None if cfg!(target_os = "macos") => {
                paths.extend(std::env::home_dir().map(|home| home.join("lib")));
                paths.extend(["/usr/local/lib".into(), "/usr/lib".into()]);
            }
            None => {}
        }
        if let Ok(paths) = std::env::join_paths(paths) {
            command.env(LIBRARY_PATH, paths);
        }
        command
    }
}

/// The one game a build into `target` made, from cargo's JSON messages.
fn built_game(messages: &str, target: &Path) -> Result<BuiltGame, String> {
    let mut programs = Vec::new();
    let mut libraries = Vec::new();
    for message in messages.lines().filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()) {
        if message["reason"] == "compiler-artifact" {
            let is_program =
                message["target"]["kind"].as_array().is_some_and(|kinds| kinds.iter().any(|k| k == "bin"));
            programs.extend(message["executable"].as_str().filter(|_| is_program).map(PathBuf::from));
        } else if message["reason"] == "build-script-executed" {
            // Folders to link from, as `KIND=PATH` or `PATH`. Like cargo,
            // only those in the build folder: the system knows its own.
            let linked = message["linked_paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str());
            let dirs = linked.map(|path| match path.split_once('=') {
                Some(("native" | "dependency" | "crate" | "framework" | "all", path)) => Path::new(path),
                _ => Path::new(path),
            });
            for dir in dirs.filter(|dir| dir.starts_with(target)) {
                if !libraries.iter().any(|known| known == dir) {
                    libraries.push(dir.to_owned());
                }
            }
        }
    }
    match programs.len() {
        1 => {
            let program = programs.remove(0);
            // Where cargo puts the shared libraries it builds itself.
            if let Some(dir) = program.parent() {
                libraries.extend([dir.join("deps"), dir.to_owned()]);
            }
            Ok(BuiltGame { program, libraries })
        }
        0 => Err("The project's code has no program to run: it needs a src/main.rs.".into()),
        n => {
            let names: Vec<_> =
                programs.iter().filter_map(|p| p.file_stem()).map(|n| n.to_string_lossy()).collect();
            Err(format!("The project's code makes {n} programs ({}); it needs just one.", names.join(", ")))
        }
    }
}

/// `RUSTUP_TOOLCHAIN` is set, with `CARGO`, when cargo started the editor:
/// that toolchain would win over the project's own choice.
pub(crate) fn use_the_projects_toolchain(command: &mut Command) {
    if std::env::var_os("CARGO").is_some() {
        command.env_remove("RUSTUP_TOOLCHAIN");
    }
}

/// Asks where Rust's own shared libraries are, which a game with a `dylib`
/// crate needs: `cargo`'s `rustc`, for the project in `project`.
fn target_libdir_command(cargo: &Path, project: &Path) -> Command {
    let beside = cargo.with_file_name(format!("rustc{}", std::env::consts::EXE_SUFFIX));
    let mut command = Command::new(if beside.is_file() { beside } else { "rustc".into() });
    command.args(["--print", "target-libdir"]).current_dir(project);
    use_the_projects_toolchain(&mut command);
    process_tree::in_its_own(&mut command);
    command
}

/// Why a build failed: what cargo said, and how it ended if it didn't get to
/// say why (killed when memory ran out, say).
fn failure(status: ExitStatus, output: &[String]) -> String {
    let said = output.join("\n");
    if said.trim().is_empty() {
        format!("cargo said nothing and stopped ({status}).")
    } else if status.code().is_none() {
        format!("{said}\n\ncargo was stopped ({status}).")
    } else {
        said
    }
}

/// The crate that cargo says it starts compiling in `line`, if it's such a
/// line: `   Compiling backstage_core v0.1.0 (/path)`.
fn compiling(line: &str) -> Option<&str> {
    let (name, version) = line.strip_prefix("   Compiling ")?.split_once(' ')?;
    let version = version.strip_prefix('v')?;
    version.starts_with(|c: char| c.is_ascii_digit()).then_some(name)
}

/// A build that made no game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildFailure {
    /// Everything cargo said, or why there's nothing to run.
    pub output: String,
    /// The folder that the paths in it start from: cargo's workspace, which
    /// may be above the project. `None` if cargo can't say.
    pub workspace: Option<PathBuf>,
}

/// Asks `cargo` where the workspace of the project in `project` is.
fn workspace_command(cargo: &Path, project: &Path) -> Command {
    let mut command = Command::new(cargo);
    command.args(["locate-project", "--workspace", "--message-format=plain"]).current_dir(project);
    use_the_projects_toolchain(&mut command);
    process_tree::in_its_own(&mut command);
    command
}

/// What a build says while it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildEvent {
    /// It started compiling this crate.
    Compiling(String),
    /// It ended: the game it made, or why it failed.
    Ended(Result<BuiltGame, BuildFailure>),
}

/// One `cargo build`. Its thread reaps it, unless [`GameBuilds::stop`]
/// takes it first.
struct Run {
    child: Mutex<Option<Child>>,
}

/// What a build is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Quick to build again after a change.
    Play,
    /// Optimized, to give to others.
    Publish,
}

impl Purpose {
    /// The arguments of its `cargo` command.
    pub fn cargo_args(self) -> &'static [&'static str] {
        match self {
            Self::Play => &["build"],
            Self::Publish => &["build", "--release"],
        }
    }
}

/// The build Play or Publish waits for: at most one.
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
    /// `cargo`, into `target`, `purpose` deciding how. `emit` is called from a background thread
    /// with the build's number and what happens to it. A build that was
    /// stopped says nothing of its end.
    pub fn start(
        &mut self,
        cargo: &Path,
        project: &Path,
        target: &Path,
        purpose: Purpose,
        emit: impl Fn(u64, BuildEvent) + Send + Sync + 'static,
    ) -> io::Result<u64> {
        self.stop();
        let mut command = Command::new(cargo);
        command
            .args(purpose.cargo_args())
            // No colour codes, which the report would show, whatever the user's
            // own settings.
            .args(["--color=never", "--message-format=json-render-diagnostics", "--target-dir"])
            .arg(target)
            // For its `.cargo/config.toml` and `rust-toolchain.toml` too.
            .current_dir(project)
            // Git and ssh would ask for a password on the terminal, which
            // the build can't read: now they fail, and say why. A desktop's
            // own password dialogs still work.
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("SSH_ASKPASS_REQUIRE", "force")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        use_the_projects_toolchain(&mut command);
        process_tree::in_its_own(&mut command);
        let mut rust_libraries = target_libdir_command(cargo, project);
        let mut workspace = workspace_command(cargo, project);
        let mut child =
            command.spawn().map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", cargo.display())))?;
        let mut stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let target = target.to_owned();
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
        let emit = Arc::new(emit);
        let progress = emit.clone();
        let each = move |line: &str| {
            if let Some(name) = compiling(line) {
                progress(build, BuildEvent::Compiling(name.to_owned()));
            }
        };
        let keep = Keep::Whole(OUTPUT_LIMIT);
        StderrTail::follow(stderr, format!("build-{build}"), "cargo: ", keep, each, move |output| {
            let messages = messages.join().unwrap_or_default();
            let rust_libraries = rust_libraries.output().ok().filter(|output| output.status.success());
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
                Ok(status) if status.success() => built_game(&messages, &target).map(|mut game| {
                    let dir =
                        rust_libraries.map(|output| String::from_utf8_lossy(&output.stdout).into_owned());
                    game.libraries.extend(dir.map(|dir| PathBuf::from(dir.trim())));
                    game
                }),
                Ok(status) => Err(failure(status, &output)),
                Err(e) => Err(format!("Could not wait for cargo: {e}")),
            };
            let result = result.map_err(|output| {
                let manifest = workspace.output().ok().filter(|said| said.status.success());
                let manifest = manifest.and_then(|said| String::from_utf8(said.stdout).ok());
                let workspace = manifest.and_then(|file| Some(Path::new(file.trim()).parent()?.to_owned()));
                BuildFailure { output, workspace }
            });
            emit(build, BuildEvent::Ended(result));
        })?;
        Ok(build)
    }

    /// Whether `build` is the one waited for, which it then no longer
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
        let Some(child) = run.child.lock().unwrap().take() else { return };
        process_tree::stop(child);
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
    fn progress_is_read_from_cargos_compiling_lines_only() {
        assert_eq!(compiling("   Compiling libc v0.2.180"), Some("libc"));
        assert_eq!(compiling("   Compiling my_game v0.1.0 (/home/me/my game.bs2d)"), Some("my_game"));
        for other in [
            "    Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.02s",
            "error: could not compile `my_game` (bin \"my_game\") due to 1 previous error",
            "   Compiling",
            "   Compiling things very slowly",
            "12 |     Compiling v1",
            "",
        ] {
            assert_eq!(compiling(other), None, "{other:?}");
        }
    }

    #[test]
    fn the_one_program_is_found_among_cargos_messages() {
        let messages = [
            artifact("lib", "engine", "null"),
            artifact("custom-build", "build-script-build", "null"),
            "not json".into(),
            artifact("bin", "game", r#""/cache/debug/game""#),
            r#"{"reason":"build-script-executed","linked_paths":["native=/cache/out","/cache/all","native=/cache/out","native=/usr/lib"]}"#.into(),
            r#"{"reason":"build-finished","success":true}"#.into(),
        ];
        let game = built_game(&messages.join("\n"), Path::new("/cache")).unwrap();
        assert_eq!(game.program, Path::new("/cache/debug/game"));
        let libraries = ["/cache/out", "/cache/all", "/cache/debug/deps", "/cache/debug"];
        assert_eq!(game.libraries, libraries.map(PathBuf::from), "not the system's own");
    }

    #[test]
    fn no_program_or_several_is_an_error() {
        assert!(
            built_game(&artifact("lib", "game", "null"), Path::new("/c"))
                .unwrap_err()
                .contains("src/main.rs")
        );
        let two = [artifact("bin", "a", r#""/c/a""#), artifact("bin", "b", r#""/c/b""#)].join("\n");
        assert!(built_game(&two, Path::new("/c")).unwrap_err().contains("2 programs (a, b)"));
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
        assert_eq!(find(Some(&given), Some(&path)), Some(on_path));
        assert_eq!(find(Some(&given), None), Some(rustup.clone()));
        assert_eq!(find_cargo_in(Some(given.as_os_str()), None, None), Some(given));
        assert_eq!(find(None, Some(OsStr::new("relative"))), Some(rustup.clone()));
        assert_eq!(find(None, None), Some(rustup));
        assert_eq!(find_cargo_in(None, None, None), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn settings_above_a_project_are_found_but_not_the_users_own() {
        let root = std::env::temp_dir().join(format!("backstage-settings-above-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("pack/art.bs2d");
        std::fs::create_dir_all(project.join(".cargo")).unwrap();
        std::fs::write(project.join(".cargo/config.toml"), "").unwrap();
        let root = root.canonicalize().unwrap();
        let home = root.join(".cargo");
        let found = || settings_above_in(&project, Some(&home)).unwrap();
        // Above the scratch folder is this machine's business.
        let ours = || found().filter(|file| file.starts_with(&root));
        assert_eq!(ours(), None, "the project's own isn't above it");
        for name in [".cargo/config.toml", ".cargo/config", "rust-toolchain.toml", "rust-toolchain"] {
            let file = root.join("pack").join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "").unwrap();
            assert_eq!(ours(), Some(file.clone()));
            std::fs::remove_file(file).unwrap();
        }
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("config.toml"), "").unwrap();
        assert_eq!(ours(), None, "the user's own");
        assert_eq!(settings_above_in(&project, None).unwrap(), Some(home.join("config.toml")));
        assert!(settings_above_in(&root.join("gone"), None).is_err());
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
