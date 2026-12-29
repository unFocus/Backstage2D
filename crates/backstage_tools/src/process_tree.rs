//! Stopping a process with whatever it started: a build's compilers, or a
//! game's own server.

use std::process::{Child, Command};

/// Makes `command` start in a process group of its own, which [`stop`] can
/// then stop whole. It's in the background of a terminal the editor was
/// started from, so it must never read from it: the system would stop it.
/// It gets the user's own environment, without what an app bundle sets for
/// itself.
pub fn in_its_own(command: &mut Command) {
    crate::bundle::restore(command);
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    command.stdin(std::process::Stdio::null());
}

/// Kills `child`, started from a command given to [`in_its_own`], and what it
/// started, and waits for it.
pub fn stop(mut child: Child) {
    // Not after it's reaped: its number may be another process's by then.
    if matches!(child.try_wait(), Ok(None)) {
        #[cfg(unix)]
        {
            let group = rustix::process::Pid::from_child(&child);
            let _ = rustix::process::kill_process_group(group, rustix::process::Signal::KILL);
        }
        #[cfg(windows)]
        {
            use std::process::Stdio;
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &child.id().to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}
