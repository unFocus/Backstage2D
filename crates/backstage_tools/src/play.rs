//! Play (Ctrl+Enter): runs the edited project in `backstage_player`, beside
//! the editor, or in the project's own game when it has code
//! ([`crate::game_build`]). The app publishes a temporary movie ([`movie_path`]) and
//! starts a player on it. Playing again replaces the running player. A
//! player that fails or crashes is reported with the end of its stderr. One
//! the user closes, or one we stopped, is not.
//!
//! Game code runs here, never in the editing stage (ADR 0008).

use crate::game_build::BuiltGame;
use crate::process_tree;
use crate::stderr_tail::{Keep, StderrTail};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How many of the player's last stderr lines a report shows.
const TAIL_LINES: usize = 20;

/// How long an exited player's last lines may take to arrive.
const LAST_LINES_WAIT: Duration = Duration::from_secs(1);

/// Run numbers are unique across all players in this process.
static NEXT_RUN: AtomicU64 = AtomicU64::new(1);

/// The temporary movie Play writes, in the runtime directory: one per
/// editor process, overwritten by each Play.
pub fn movie_path(runtime_dir: &Path, tools_pid: u32) -> PathBuf {
    runtime_dir.join(format!("play-{tools_pid}.{}", backstage_core::MOVIE_EXTENSION))
}

#[derive(Debug, PartialEq)]
pub enum PlayerEvent {
    /// The player exited. `report` says why if it failed or crashed. It is
    /// `None` when it quit normally or we stopped it.
    Exited { report: Option<String> },
}

/// One player process. The reader thread reaps it, unless [`Player::stop`]
/// takes it first.
struct Run {
    child: Mutex<Option<Child>>,
    /// A project's own game, which may have started processes too.
    is_game: bool,
}

pub struct Player {
    binary: PathBuf,
    current: Option<(u64, Arc<Run>)>,
}

impl Player {
    pub fn new(binary: PathBuf) -> Self {
        Self { binary, current: None }
    }

    /// The running player's run number and process id, if one runs.
    pub fn running(&self) -> Option<(u64, u32)> {
        let (run, state) = self.current.as_ref()?;
        let pid = state.child.lock().unwrap().as_ref()?.id();
        Some((*run, pid))
    }

    /// Stops any running player and starts a new one on `movie`. `emit` is
    /// called once, from a background thread, with the run number when it
    /// exits.
    pub fn start(
        &mut self,
        movie: &Path,
        emit: impl FnOnce(u64, PlayerEvent) + Send + 'static,
    ) -> io::Result<u64> {
        let command = Command::new(&self.binary);
        self.run(command, false, movie, emit)
            .map_err(|e| crate::cli::spawn_error(&self.binary, "backstage_player", e))
    }

    /// [`start`](Self::start), with a project's own game (the player with
    /// its code built in) in place of the player. It runs in the project's
    /// `folder`, as `cargo run` there does, so relative paths mean the same.
    /// `movie` must be absolute.
    pub fn start_game(
        &mut self,
        game: &BuiltGame,
        folder: &Path,
        movie: &Path,
        emit: impl FnOnce(u64, PlayerEvent) + Send + 'static,
    ) -> io::Result<u64> {
        let mut command = game.command();
        command.current_dir(folder);
        // As `cargo run` sets it. The editor may have its own.
        command.env("CARGO_MANIFEST_DIR", std::path::absolute(folder)?);
        // So stopping it stops what it started too.
        process_tree::in_its_own(&mut command);
        self.run(command, true, movie, emit)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", game.program.display())))
    }

    fn run(
        &mut self,
        mut program: Command,
        is_game: bool,
        movie: &Path,
        emit: impl FnOnce(u64, PlayerEvent) + Send + 'static,
    ) -> io::Result<u64> {
        self.stop();
        let mut child = program.arg(movie).arg("--dev-keys").stderr(Stdio::piped()).spawn()?;
        let stderr = child.stderr.take().expect("stderr is piped");
        let run = NEXT_RUN.fetch_add(1, Ordering::Relaxed);
        let state = Arc::new(Run { child: Mutex::new(Some(child)), is_game });
        let watched = state.clone();
        let tail = StderrTail::follow(
            stderr,
            format!("player-{run}"),
            "player: ",
            Keep::Last(TAIL_LINES),
            |_| {},
            drop,
        )?;
        std::thread::Builder::new().name(format!("player-{run}-exit")).spawn(move || {
            let status = reap(&watched);
            // Its last lines may still be on their way. But something it
            // started may keep its stderr open for as long as it likes.
            let exited = Instant::now();
            while status.is_some() && !tail.closed() && exited.elapsed() < LAST_LINES_WAIT {
                std::thread::sleep(Duration::from_millis(10));
            }
            let report = match status {
                Some(Ok(status)) => exit_report(status, &tail.lines()),
                Some(Err(e)) => Some(format!("Could not wait for the player: {e}")),
                None => None, // stopped by us
            };
            emit(run, PlayerEvent::Exited { report });
        })?;
        self.current = Some((run, state));
        Ok(run)
    }

    /// Kills the running player, if any, and waits for it. Its exit is not
    /// reported as a failure.
    pub fn stop(&mut self) {
        let Some((_, state)) = self.current.take() else { return };
        let child = state.child.lock().unwrap().take();
        if let Some(mut child) = child {
            if state.is_game {
                process_tree::stop(child);
            } else {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Waits for the run's process to exit, polling so that [`Player::stop`] can
/// still take it. `None` if `stop` did.
fn reap(run: &Run) -> Option<io::Result<ExitStatus>> {
    loop {
        {
            let mut child = run.child.lock().unwrap();
            match child.as_mut()?.try_wait() {
                Ok(Some(status)) => {
                    child.take();
                    return Some(Ok(status));
                }
                Ok(None) => {}
                Err(e) => return Some(Err(e)),
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What to tell the user about a player that exited with `status` by itself,
/// with the end of its stderr. Nothing if it quit normally.
pub fn exit_report(status: ExitStatus, tail: &[String]) -> Option<String> {
    let why = why_it_stopped(status)?;
    Some(if tail.is_empty() { why } else { format!("{why}\n\n{}", tail.join("\n")) })
}

/// On Unix a crash is a signal.
#[cfg(unix)]
fn why_it_stopped(status: ExitStatus) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    Some(match (status.code(), status.signal()) {
        (Some(0), _) => return None,
        (Some(code), _) => format!("The player exited with code {code}."),
        (None, Some(signal)) => match signal_name(signal) {
            Some(name) => format!("The player crashed ({name}, signal {signal})."),
            None => format!("The player was stopped by signal {signal}."),
        },
        (None, None) => format!("The player stopped ({status})."),
    })
}

/// On Windows a crash is an exit code: the NTSTATUS of the exception.
#[cfg(not(unix))]
fn why_it_stopped(status: ExitStatus) -> Option<String> {
    Some(match status.code() {
        Some(0) => return None,
        Some(code) => match ntstatus_name(code as u32) {
            Some(name) => format!("The player crashed ({name}, 0x{:08X}).", code as u32),
            None => format!("The player exited with code {code}."),
        },
        None => format!("The player stopped ({status})."),
    })
}

/// The Windows crash codes worth naming. (Unix builds test it too.)
#[cfg_attr(unix, allow(dead_code))]
fn ntstatus_name(code: u32) -> Option<&'static str> {
    Some(match code {
        0xC000_0005 => "access violation",
        0xC000_001D => "illegal instruction",
        0xC000_0094 => "integer divide by zero",
        0xC000_00FD => "stack overflow",
        // __fastfail: how Rust's `abort` and a panic while panicking end.
        0xC000_0409 => "fail-fast abort",
        _ => return None,
    })
}

#[cfg(unix)]
fn signal_name(signal: i32) -> Option<&'static str> {
    Some(match signal {
        libc::SIGILL => "SIGILL",
        libc::SIGABRT => "SIGABRT",
        libc::SIGBUS => "SIGBUS",
        libc::SIGFPE => "SIGFPE",
        libc::SIGKILL => "SIGKILL",
        libc::SIGSEGV => "SIGSEGV",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{movie_path, ntstatus_name};
    use std::path::Path;

    #[test]
    fn windows_crash_codes_are_named() {
        assert_eq!(ntstatus_name(0xC000_0005), Some("access violation"));
        assert_eq!(ntstatus_name(0xC000_00FD), Some("stack overflow"));
        assert_eq!(ntstatus_name(101), None);
    }

    #[test]
    fn the_movie_is_named_after_the_editor_process() {
        assert_eq!(movie_path(Path::new("/run/b"), 42), Path::new("/run/b/play-42.bs2m"));
    }
}

/// Exit statuses can only be made up on Unix.
#[cfg(all(test, unix))]
mod unix_tests {
    use super::exit_report;
    use std::os::unix::process::ExitStatusExt;
    use std::process::ExitStatus;

    fn exited(code: i32) -> ExitStatus {
        ExitStatus::from_raw(code << 8)
    }

    #[test]
    fn a_clean_exit_is_not_reported() {
        assert_eq!(exit_report(exited(0), &["bye".into()]), None);
    }

    #[test]
    fn a_failure_is_reported_with_the_end_of_stderr() {
        let tail = ["Error: opening /x.bs2m".to_owned(), "Caused by: not a movie".to_owned()];
        assert_eq!(
            exit_report(exited(3), &tail).as_deref(),
            Some("The player exited with code 3.\n\nError: opening /x.bs2m\nCaused by: not a movie")
        );
        assert_eq!(exit_report(exited(1), &[]).as_deref(), Some("The player exited with code 1."));
    }

    #[test]
    fn a_crash_names_its_signal() {
        assert_eq!(
            exit_report(ExitStatus::from_raw(11), &[]).as_deref(),
            Some("The player crashed (SIGSEGV, signal 11).")
        );
        assert_eq!(
            exit_report(ExitStatus::from_raw(15), &[]).as_deref(),
            Some("The player was stopped by signal 15.")
        );
        assert_eq!(
            exit_report(ExitStatus::from_raw(libc::SIGBUS), &[]).as_deref(),
            Some(format!("The player crashed (SIGBUS, signal {}).", libc::SIGBUS).as_str())
        );
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::exit_report;
    use std::os::windows::process::ExitStatusExt;
    use std::process::ExitStatus;

    #[test]
    fn a_crash_names_its_exception() {
        assert_eq!(exit_report(ExitStatus::from_raw(0), &[]), None);
        assert_eq!(
            exit_report(ExitStatus::from_raw(0xC000_0005), &[]).as_deref(),
            Some("The player crashed (access violation, 0xC0000005).")
        );
        assert_eq!(
            exit_report(ExitStatus::from_raw(3), &[]).as_deref(),
            Some("The player exited with code 3.")
        );
    }
}
