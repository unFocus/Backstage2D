//! Turns on Direct Composition in GTK on Windows. GTK 4.24 leaves it off
//! because it crashes on some hardware, but showing a window without it is
//! slow: 16 to 23 fps on a 4K laptop, against 60.
//!
//! It also lets GTK draw with the GPU, and Vulkan is about twice as fast there
//! as Cairo on a maximized window. A GTK built without Vulkan, or a computer
//! without it, gets GTK's next choice, OpenGL or else Cairo. Vulkan and OpenGL
//! have no transparency on Windows: windows and menus get a black border where
//! their shadow goes. So Windows draws the title bars, and the menus are flat
//! ([`opaque`]). With the editor's own header bar that border would stay, so
//! GTK draws with Cairo then.
//!
//! To show the stage's textures without copying them, GTK also has to draw on
//! the stage's GPU ([`crate::frames::gtk_driver`]). It takes the first that
//! Vulkan lists, so then Vulkan lists only that one.
//!
//! GTK takes all this from environment variables, which a running program can't
//! set safely, so the editor starts itself again with them ([`relaunch`])
//! and waits. The first process stands for the second: it passes on its exit
//! code, the second ends when the first does ([`end_with`]), and if Vulkan
//! crashes it at the start, the first starts it once more with Cairo, and then
//! without Direct Composition ([`attempts`]).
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
/// `0` has Windows draw the title bars.
const TITLE_BARS: &str = "GTK_CSD";
/// Which of the computer's Vulkan drivers there are, for its loader.
const DRIVERS: &str = "VK_LOADER_DRIVERS_SELECT";
const VARIABLES: [&str; 4] = [DEBUG, RENDERER, TITLE_BARS, DRIVERS];

/// A crash this soon is blamed on Vulkan or Direct Composition.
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
/// nothing to do. `native_title_bar`: Windows draws the main window's.
/// `driver`: the Vulkan driver GTK is to use, if it matters.
fn changes(
    current: impl Fn(&str) -> Option<OsString>,
    native_title_bar: bool,
    driver: Option<&str>,
) -> Changes {
    let mut changes = restored(&current);
    let own = |name: &str| if changes.is_empty() { current(name) } else { current(&format!("{KEPT}{name}")) };
    let (debug, renderer, title_bars) = (own(DEBUG), own(RENDERER), own(TITLE_BARS));
    let drivers = own(DRIVERS);
    let named = debug.as_ref().is_some_and(|debug| {
        // With `all`, the others named are the ones left out.
        debug.to_string_lossy().split([':', ';', ',', ' ', '\t']).any(|v| v == "dcomp" || v == "all")
    });
    if current(SWITCH).is_some_and(|v| v == "off") {
        return changes;
    }
    changes.clear();
    changes.push((OURS.to_owned(), Some("1".into())));
    changes.push((format!("{KEPT}{DEBUG}"), debug.clone()));
    changes.push((format!("{KEPT}{RENDERER}"), renderer.clone()));
    changes.push((format!("{KEPT}{TITLE_BARS}"), title_bars.clone()));
    changes.push((format!("{KEPT}{DRIVERS}"), drivers.clone()));
    let mut debug = debug.unwrap_or_default();
    if !named {
        if !debug.is_empty() {
            debug.push(":");
        }
        debug.push("dcomp");
    }
    changes.push((DEBUG.to_owned(), Some(debug)));
    let renderer = renderer.unwrap_or_else(|| if native_title_bar { "vulkan" } else { "cairo" }.into());
    let title_bars = title_bars.or_else(|| (renderer != "cairo").then(|| "0".into()));
    let drivers = drivers.or_else(|| driver.filter(|_| renderer == "vulkan").map(Into::into));
    changes.push((DRIVERS.to_owned(), drivers));
    changes.push((RENDERER.to_owned(), Some(renderer)));
    changes.push((TITLE_BARS.to_owned(), title_bars));
    changes
}

/// One way to start the editor again.
#[derive(Debug, PartialEq)]
struct Attempt {
    changes: Changes,
    /// What to do if it crashes: the variable that always starts it as the
    /// next attempt does, and how that is, in words. `None` for the last.
    otherwise: Option<(&'static str, &'static str)>,
}

/// The ways to start the editor again, each for when the one before crashes at
/// the start: showing the stage's textures, then copying its frames, with
/// Cairo, and without Direct Composition. Empty when there's nothing to do.
/// `native_title_bar`: as for [`changes`]. `sharing`: whether to start with the
/// first, and the driver for it ([`crate::frames::gtk_driver`]).
fn attempts(
    current: impl Fn(&str) -> Option<OsString>,
    native_title_bar: bool,
    sharing: Option<Option<&str>>,
) -> Vec<Attempt> {
    let first = changes(&current, native_title_bar, None);
    if first.is_empty() {
        return Vec::new();
    }
    if !first.iter().any(|(name, value)| name == OURS && value.is_some()) {
        return vec![Attempt { changes: first, otherwise: None }];
    }
    let mut attempts = Vec::new();
    // Only Vulkan shows them.
    let vulkan =
        first.iter().any(|(name, value)| name == RENDERER && value.as_deref() == Some("vulkan".as_ref()));
    let sharing = sharing.filter(|_| vulkan);
    if let Some(driver) = sharing {
        let otherwise = Some(("BACKSTAGE_FRAMES=copied", "copying the stage's frames"));
        attempts.push(Attempt { changes: changes(&current, native_title_bar, driver), otherwise });
    }
    // The same when the user chose the renderer.
    let cairo = changes(&current, false, None);
    if cairo != first {
        let otherwise = Some(("GSK_RENDERER=cairo", "without Vulkan"));
        attempts.push(Attempt { changes: first, otherwise });
    }
    let otherwise = Some(("BACKSTAGE_DIRECT_COMPOSITION=off", "without Direct Composition"));
    attempts.push(Attempt { changes: cairo, otherwise });
    let mut without = restored(&current);
    without.push((SWITCH.to_owned(), Some("off".into())));
    attempts.push(Attempt { changes: without, otherwise: None });
    if sharing.is_some() {
        for attempt in &mut attempts[1..] {
            attempt.changes.push((crate::frames::FRAMES_ENV.to_owned(), Some("copied".into())));
        }
    }
    attempts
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
/// ([`started_by`]). `native_title_bar`: Windows draws the main window's.
pub fn relaunch(exe: &Path, native_title_bar: bool) -> std::io::Result<Option<i32>> {
    if !cfg!(windows) {
        return Ok(None);
    }
    let sharing = crate::frames::gtk_driver();
    let attempts = attempts(|name| std::env::var_os(name), native_title_bar, sharing);
    if attempts.is_empty() {
        return Ok(None);
    }
    // The other end of `end_with`, for as long as this process lives.
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let started_by = format!("{STARTED_BY}{}", listener.local_addr()?.port());
    let mut code = 1;
    for Attempt { changes, otherwise } in attempts {
        let mut command = Command::new(exe);
        command.arg(&started_by).args(std::env::args_os().skip(1));
        apply(&mut command, changes);
        let start = Instant::now();
        code = command.status()?.code().unwrap_or(1);
        let Some((set, how)) = otherwise.filter(|_| is_crash(code)) else { break };
        eprintln!("The editor crashed ({:#010x}). If it keeps doing so, set {set}.", code as u32);
        if start.elapsed() > START {
            break;
        }
        eprintln!("Starting it again {how}.");
    }
    Ok(Some(code))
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

/// Whether this editor's windows have no transparency, going by what
/// [`relaunch`] set. (Also `true` if GTK then fell back to Cairo.)
pub fn opaque() -> bool {
    std::env::var_os(OURS).is_some() && std::env::var_os(RENDERER).is_some_and(|r| r != "cairo")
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
        with(own.clone(), changes(|name| own.get(name).cloned(), true, None))
    }

    #[test]
    fn turns_on_direct_composition_and_vulkan() {
        let ours = started_again(&variables(&[]));
        let expected = [(OURS, "1"), (DEBUG, "dcomp"), (RENDERER, "vulkan"), (TITLE_BARS, "0")];
        assert_eq!(ours, variables(&expected));
    }

    #[test]
    fn keeps_cairo_with_the_editors_own_header_bar() {
        let ours = with(variables(&[]), changes(|_| None, false, Some("*nv*")));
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
    fn keeps_the_users_renderer_and_title_bars() {
        let gl = started_again(&variables(&[(RENDERER, "gl")]));
        assert_eq!((&gl[RENDERER], &gl[TITLE_BARS]), (&"gl".into(), &"0".into()));
        let cairo = started_again(&variables(&[(RENDERER, "cairo")]));
        assert_eq!((&cairo[RENDERER], cairo.get(TITLE_BARS)), (&"cairo".into(), None));
        assert_eq!(started_again(&variables(&[(TITLE_BARS, "1")]))[TITLE_BARS], "1");
    }

    #[test]
    fn does_nothing_when_off() {
        let off = variables(&[(SWITCH, "off")]);
        assert_eq!(started_again(&off), off);
        assert!(started_again(&variables(&[(SWITCH, "on")])).contains_key(OURS));
    }

    #[test]
    fn a_crash_tries_cairo_before_turning_direct_composition_off() {
        let after = |own: &Variables, native_title_bar| -> Vec<Variables> {
            let attempts = attempts(|name| own.get(name).cloned(), native_title_bar, None);
            let last = attempts.len().saturating_sub(1);
            assert!(attempts.iter().enumerate().all(|(i, a)| a.otherwise.is_none() == (i == last)));
            attempts.into_iter().map(|a| with(own.clone(), a.changes)).collect()
        };
        let none = variables(&[]);
        let vulkan = started_again(&none);
        let cairo = variables(&[(OURS, "1"), (DEBUG, "dcomp"), (RENDERER, "cairo")]);
        let off = variables(&[(SWITCH, "off")]);
        assert_eq!(after(&none, true), [vulkan.clone(), cairo.clone(), off.clone()]);
        assert_eq!(after(&none, false), [cairo.clone(), off.clone()]);
        // The user's own renderer isn't swapped for another.
        let own = variables(&[(RENDERER, "vulkan")]);
        assert_eq!(
            after(&own, true),
            [started_again(&own), with(own.clone(), vec![(SWITCH.into(), Some("off".into()))])]
        );
        // An editor started from ours goes the same way.
        assert_eq!(after(&vulkan, true), [vulkan.clone(), cairo, off.clone()]);
        assert_eq!(after(&off, true), Vec::<Variables>::new());
        let inherited = with(vulkan, vec![(SWITCH.into(), Some("off".into()))]);
        assert_eq!(after(&inherited, true), [off]);
    }

    #[test]
    fn frames_are_shared_on_the_driver_asked_for_until_that_crashes() {
        let shares = |own: &Variables, driver| -> Vec<Variables> {
            let attempts = attempts(|name| own.get(name).cloned(), true, Some(driver));
            attempts.into_iter().map(|a| with(own.clone(), a.changes)).collect()
        };
        let after = |own: &Variables| shares(own, Some("*nv*"));
        let none = variables(&[]);
        let tries = after(&none);
        assert_eq!(tries.len(), 4);
        assert_eq!(tries[0], with(started_again(&none), vec![(DRIVERS.into(), Some("*nv*".into()))]));
        let copies = |v: Variables| with(v, vec![("BACKSTAGE_FRAMES".into(), Some("copied".into()))]);
        assert_eq!(tries[1], copies(started_again(&none)));
        assert!(tries[1..].iter().all(|v| v["BACKSTAGE_FRAMES"] == "copied"));
        // The same where GTK needs no other driver.
        assert_eq!(shares(&none, None)[..2], [started_again(&none), copies(started_again(&none))]);
        // Nothing else that's started gets it.
        assert_eq!(with(tries[0].clone(), restored(&|name| tries[0].get(name).cloned())), none);
        // The user's own choice of driver or renderer stays.
        for own in [variables(&[(DRIVERS, "*igvk*")]), variables(&[(RENDERER, "gl")])] {
            assert_eq!(after(&own)[0], started_again(&own));
        }
        // Without Vulkan there's nothing to share.
        assert!(after(&variables(&[(RENDERER, "gl")])).iter().all(|v| !v.contains_key("BACKSTAGE_FRAMES")));
    }

    #[test]
    fn other_programs_get_the_users_own_variables_back() {
        for own in [
            variables(&[]),
            variables(&[(DEBUG, "frames")]),
            variables(&[(DEBUG, "dcomp"), (RENDERER, "cairo"), (TITLE_BARS, "1")]),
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
