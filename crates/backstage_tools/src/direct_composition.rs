//! Turns on Direct Composition in GTK on Windows. GTK 4.24 leaves it off
//! because it crashes on some hardware, but showing a window without it is
//! slow: 16 to 23 fps on a 4K laptop, against 60.
//!
//! It also lets GTK draw with OpenGL, which was no faster there and has no
//! transparency: windows and menus got a black border where their shadow
//! goes. So GTK keeps the renderer it uses without it, Cairo.
//!
//! GTK takes both from environment variables, which a running program can't
//! set safely, so the editor starts itself again with them ([`relaunch`])
//! and waits. The first process stands for the second: it passes on its exit
//! code, the second ends when the first does ([`end_with`]), and if Direct
//! Composition crashes it at the start, the first starts it once more without.
//!
//! What the editor starts that isn't ours gets the user's own values back
//! ([`restore`]). What the system opens for it (a browser, a file's own
//! program) inherits them; an editor started from there sees they aren't the
//! user's. [`SWITCH`] turns all this off.

use std::ffi::OsString;
use std::io::Read;
use std::net::{Ipv4Addr, TcpStream};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// `off` leaves GTK as it is.
pub const SWITCH: &str = "BACKSTAGE_DIRECT_COMPOSITION";

/// The first argument of an editor that was started again, with the port the
/// first one listens on. An argument, since what the editor starts would
/// inherit a variable: an editor that has it never starts itself again.
const STARTED_BY: &str = "--started-by=";

/// Set when [`VARIABLES`] are ours.
const OURS: &str = "BACKSTAGE_DIRECT_COMPOSITION_SET";

/// Keeps the user's own value of a variable, under this prefix.
const KEPT: &str = "BACKSTAGE_DIRECT_COMPOSITION_HOST_";

const DEBUG: &str = "GDK_DEBUG";
const RENDERER: &str = "GSK_RENDERER";
const VARIABLES: [&str; 2] = [DEBUG, RENDERER];

/// A crash this soon is blamed on Direct Composition.
const START: Duration = Duration::from_secs(30);

/// Variables to set, or to remove (`None`).
type Changes = Vec<(String, Option<OsString>)>;

/// The changes that give the user's own variables back.
fn restored(current: &impl Fn(&str) -> Option<OsString>) -> Changes {
    if current(OURS).is_none() {
        return Vec::new();
    }
    let mut changes = vec![(OURS.to_owned(), None)];
    for name in VARIABLES {
        let kept = format!("{KEPT}{name}");
        changes.push((name.to_owned(), current(&kept)));
        changes.push((kept, None));
    }
    changes
}

/// What to change to turn Direct Composition on, or, where it's to stay off,
/// to undo an editor's settings this one inherited. Empty when there's
/// nothing to do.
fn changes(current: impl Fn(&str) -> Option<OsString>) -> Changes {
    let mut changes = restored(&current);
    let own = |name: &str| if changes.is_empty() { current(name) } else { current(&format!("{KEPT}{name}")) };
    let (debug, renderer) = (own(DEBUG), own(RENDERER));
    let named = debug.as_ref().is_some_and(|debug| {
        // With `all`, the others named are the ones left out.
        debug.to_string_lossy().split([':', ';', ',', ' ', '\t']).any(|v| v == "dcomp" || v == "all")
    });
    let off = current(SWITCH).is_some_and(|v| v == "off");
    // The other renderers get the black borders, unless asked for by name.
    let other = renderer.as_ref().is_some_and(|r| r != "cairo");
    if off || (other && !named) {
        return changes;
    }
    changes.clear();
    changes.push((OURS.to_owned(), Some("1".into())));
    changes.push((format!("{KEPT}{DEBUG}"), debug.clone()));
    changes.push((format!("{KEPT}{RENDERER}"), renderer.clone()));
    let mut debug = debug.unwrap_or_default();
    if !named {
        if !debug.is_empty() {
            debug.push(":");
        }
        debug.push("dcomp");
    }
    changes.push((DEBUG.to_owned(), Some(debug)));
    changes.push((RENDERER.to_owned(), Some(renderer.unwrap_or_else(|| "cairo".into()))));
    changes
}

fn apply(command: &mut Command, changes: Changes) {
    for (name, value) in changes {
        match value {
            Some(value) => command.env(name, value),
            None => command.env_remove(name),
        };
    }
}

/// Whether a process that ended with `code` crashed: Windows gives the
/// exception's number, an NTSTATUS error. Ctrl+C is one too.
fn is_crash(code: i32) -> bool {
    const CTRL_C: u32 = 0xC000_013A;
    let code = code as u32;
    code >> 28 == 0xC && code != CTRL_C
}

/// On Windows, runs the same editor with Direct Composition on, waits for
/// it, and returns its exit code. `None` when there's nothing to do. Call it
/// before GTK starts, and not in an editor that was started again
/// ([`started_by`]).
pub fn relaunch(exe: &Path) -> std::io::Result<Option<i32>> {
    if !cfg!(windows) {
        return Ok(None);
    }
    let current = |name: &str| std::env::var_os(name);
    let changes = changes(current);
    if changes.is_empty() {
        return Ok(None);
    }
    let turned_on = changes.iter().any(|(name, value)| name == OURS && value.is_some());
    // The other end of `end_with`, for as long as this process lives.
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let started_by = format!("{STARTED_BY}{}", listener.local_addr()?.port());
    let editor = |changes| {
        let mut command = Command::new(exe);
        command.arg(&started_by).args(std::env::args_os().skip(1));
        apply(&mut command, changes);
        command
    };
    let start = Instant::now();
    let code = editor(changes).status()?.code().unwrap_or(1);
    if !turned_on || !is_crash(code) {
        return Ok(Some(code));
    }
    eprintln!("The editor crashed ({:#010x}). If it keeps doing so, set {SWITCH}=off.", code as u32);
    if start.elapsed() > START {
        return Ok(Some(code));
    }
    eprintln!("Starting it again without Direct Composition.");
    let mut without = restored(&current);
    without.push((SWITCH.to_owned(), Some("off".into())));
    Ok(Some(editor(without).status()?.code().unwrap_or(1)))
}

/// The port in `arg`, the first argument, if this editor was started again.
pub fn started_by(arg: &str) -> Option<u16> {
    arg.strip_prefix(STARTED_BY)?.parse().ok()
}

/// Ends this process when the one listening on `port` ends, so that stopping
/// the one the user or a tool started stops the editor. As when it's killed,
/// edits stay in the recovery folder.
pub fn end_with(port: u16) {
    std::thread::spawn(move || {
        if outlived(port) {
            std::process::exit(1);
        }
    });
}

/// Waits until the process listening on `port` ends. `false` if it can't be
/// reached.
fn outlived(port: u16) -> bool {
    let Ok(mut stream) = TcpStream::connect((Ipv4Addr::LOCALHOST, port)) else { return false };
    // It never accepts or sends: this only returns once the system closes it.
    while stream.read(&mut [0]).is_ok_and(|n| n > 0) {}
    true
}

/// Gives `command` the user's own variables back, where [`relaunch`] changed
/// them.
pub fn restore(command: &mut Command) {
    apply(command, restored(&|name| std::env::var_os(name)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    type Variables = HashMap<String, OsString>;

    fn variables(list: &[(&str, &str)]) -> Variables {
        list.iter().map(|(name, value)| ((*name).to_owned(), (*value).into())).collect()
    }

    fn with(mut variables: Variables, changes: Changes) -> Variables {
        for (name, value) in changes {
            match value {
                Some(value) => variables.insert(name, value),
                None => variables.remove(&name),
            };
        }
        variables
    }

    /// The variables of an editor started again by a user with `own`.
    fn started_again(own: &Variables) -> Variables {
        with(own.clone(), changes(|name| own.get(name).cloned()))
    }

    #[test]
    fn turns_on_direct_composition_and_keeps_cairo() {
        let ours = started_again(&variables(&[]));
        assert_eq!(ours, variables(&[(OURS, "1"), (DEBUG, "dcomp"), (RENDERER, "cairo")]));
    }

    #[test]
    fn adds_to_what_the_user_debugs() {
        for (own, expected) in [
            ("frames", "frames:dcomp"),
            ("dcomp", "dcomp"),
            ("frames,dcomp", "frames,dcomp"),
            ("all:dcomp", "all:dcomp"),
        ] {
            assert_eq!(started_again(&variables(&[(DEBUG, own)]))[DEBUG], expected);
        }
    }

    #[test]
    fn leaves_other_renderers_alone_unless_asked_by_name() {
        let gl = variables(&[(RENDERER, "gl")]);
        assert_eq!(started_again(&gl), gl);
        let both = started_again(&variables(&[(RENDERER, "gl"), (DEBUG, "dcomp")]));
        assert_eq!((&both[RENDERER], &both[DEBUG]), (&"gl".into(), &"dcomp".into()));
    }

    #[test]
    fn does_nothing_when_off() {
        let off = variables(&[(SWITCH, "off")]);
        assert_eq!(started_again(&off), off);
        assert!(started_again(&variables(&[(SWITCH, "on")])).contains_key(OURS));
    }

    #[test]
    fn other_programs_get_the_users_own_variables_back() {
        for own in [
            variables(&[]),
            variables(&[(DEBUG, "frames")]),
            variables(&[(DEBUG, "dcomp"), (RENDERER, "cairo")]),
        ] {
            let ours = started_again(&own);
            assert_eq!(with(ours.clone(), restored(&|name| ours.get(name).cloned())), own);
        }
        // An editor that wasn't started again changes nothing.
        assert_eq!(restored(&|name| (name == DEBUG).then(|| "frames".into())), []);
    }

    #[test]
    fn an_editor_that_inherits_the_settings_goes_by_the_users() {
        let ours = started_again(&variables(&[(DEBUG, "frames")]));
        assert_eq!(started_again(&ours), ours);
        // Turned off there, it must not keep Direct Composition on.
        let mut off = ours;
        off.insert(SWITCH.into(), "off".into());
        assert_eq!(started_again(&off), variables(&[(SWITCH, "off"), (DEBUG, "frames")]));
    }

    #[test]
    fn a_crash_is_told_from_an_exit_a_kill_and_ctrl_c() {
        let access_violation = 0xC000_0005_u32 as i32;
        let fail_fast = 0xC000_0409_u32 as i32;
        assert!(is_crash(access_violation) && is_crash(fail_fast));
        let ctrl_c = 0xC000_013A_u32 as i32;
        for code in [0, 1, 2, 101, -1, ctrl_c] {
            assert!(!is_crash(code), "{code}");
        }
    }

    #[test]
    fn only_our_argument_says_it_was_started_again() {
        assert_eq!(started_by("--started-by=4242"), Some(4242));
        for arg in ["", "game.bs2d", "--started-by=", "--started-by=x", "--started-by=70000"] {
            assert_eq!(started_by(arg), None, "{arg}");
        }
    }

    #[test]
    fn the_second_process_notices_the_end_of_the_first() {
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || done.send(outlived(port)));
        assert!(ended.recv_timeout(Duration::from_millis(300)).is_err(), "it still listens");
        drop(listener);
        assert_eq!(ended.recv_timeout(Duration::from_secs(20)), Ok(true));
        assert!(!outlived(port), "nothing listens there now");
    }
}
