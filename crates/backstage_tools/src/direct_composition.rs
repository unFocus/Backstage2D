//! Turns on Direct Composition in GTK on Windows. GTK 4.24 leaves it off
//! because it crashes on some hardware, but showing a window without it is
//! slow: 16 to 23 fps on a 4K laptop, against 60.
//!
//! It also lets GTK draw with OpenGL, which was no faster there and has no
//! transparency: windows and menus got a black border where their shadow
//! goes. So GTK keeps the renderer it uses without it, Cairo.
//!
//! GTK takes both from environment variables, which a running program can't
//! set safely, so the editor starts itself again with them ([`relaunch`]).
//! What it starts that isn't ours gets the user's own values back
//! ([`restore`]). [`SWITCH`] turns all this off.

use std::ffi::OsString;
use std::path::Path;
use std::process::Command;

/// `off` leaves GTK as it is.
pub const SWITCH: &str = "BACKSTAGE_DIRECT_COMPOSITION";

/// Set in the editor that was started again, so it doesn't do so forever.
const DONE: &str = "BACKSTAGE_DIRECT_COMPOSITION_SET";

/// Keeps the user's own value of a variable, under this prefix.
const KEPT: &str = "BACKSTAGE_DIRECT_COMPOSITION_HOST_";

const DEBUG: &str = "GDK_DEBUG";
const RENDERER: &str = "GSK_RENDERER";
const VARIABLES: [&str; 2] = [DEBUG, RENDERER];

/// What to set, given the user's own variables. `None` if it's turned off or
/// already set.
fn settings(own: impl Fn(&str) -> Option<OsString>) -> Option<Vec<(String, OsString)>> {
    if own(DONE).is_some() || own(SWITCH).is_some_and(|v| v == "off") {
        return None;
    }
    let mut set = vec![(DONE.to_owned(), "1".into())];
    for name in VARIABLES {
        if let Some(value) = own(name) {
            set.push((format!("{KEPT}{name}"), value));
        }
    }
    let mut debug = own(DEBUG).unwrap_or_default();
    // With `all`, the others named are the ones left out.
    let named = debug.to_string_lossy().split([':', ';', ',', ' ', '\t']).any(|v| v == "dcomp" || v == "all");
    if !named {
        if !debug.is_empty() {
            debug.push(":");
        }
        debug.push("dcomp");
        set.push((DEBUG.into(), debug));
    }
    if own(RENDERER).is_none() {
        set.push((RENDERER.into(), "cairo".into()));
    }
    Some(set)
}

/// On Windows, runs the same editor with Direct Composition on, waits for
/// it, and returns its exit code. `None` when there's nothing to do. Call it
/// before GTK starts.
pub fn relaunch(exe: &Path) -> std::io::Result<Option<i32>> {
    if !cfg!(windows) {
        return Ok(None);
    }
    let Some(settings) = settings(|name| std::env::var_os(name)) else { return Ok(None) };
    let status = Command::new(exe).args(std::env::args_os().skip(1)).envs(settings).status()?;
    Ok(Some(status.code().unwrap_or(1)))
}

/// Gives `command` the user's own variables back, where [`relaunch`] changed
/// them.
pub fn restore(command: &mut Command) {
    restore_from(command, |name| std::env::var_os(name));
}

fn restore_from(command: &mut Command, current: impl Fn(&str) -> Option<OsString>) {
    if current(DONE).is_none() {
        return;
    }
    command.env_remove(DONE);
    for name in VARIABLES {
        let kept = format!("{KEPT}{name}");
        match current(&kept) {
            Some(own) => command.env(name, own),
            None => command.env_remove(name),
        };
        command.env_remove(kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::ffi::OsStr;

    type Variables = HashMap<String, OsString>;

    fn variables(list: &[(&str, &str)]) -> Variables {
        list.iter().map(|(name, value)| ((*name).to_owned(), (*value).into())).collect()
    }

    fn set_for(own: &[(&str, &str)]) -> Option<Variables> {
        let own = variables(own);
        settings(|name| own.get(name).cloned()).map(|set| set.into_iter().collect())
    }

    #[test]
    fn turns_on_direct_composition_and_keeps_cairo() {
        let set = set_for(&[]).unwrap();
        assert_eq!(set, variables(&[(DONE, "1"), (DEBUG, "dcomp"), (RENDERER, "cairo")]));
    }

    #[test]
    fn keeps_what_the_user_set() {
        let set = set_for(&[(DEBUG, "frames"), (RENDERER, "gl")]).unwrap();
        assert_eq!(set[DEBUG], "frames:dcomp");
        assert!(!set.contains_key(RENDERER));
        for debug in ["dcomp", "frames,dcomp", "all:dcomp", "all"] {
            assert!(!set_for(&[(DEBUG, debug)]).unwrap().contains_key(DEBUG), "{debug}");
        }
    }

    #[test]
    fn does_nothing_when_off_or_done() {
        assert_eq!(set_for(&[(SWITCH, "off")]), None);
        assert_eq!(set_for(&[(DONE, "1")]), None);
        assert!(set_for(&[(SWITCH, "on")]).is_some());
    }

    #[test]
    fn other_programs_get_the_users_own_variables_back() {
        let mut ours = variables(&[(DEBUG, "frames")]);
        ours.extend(set_for(&[(DEBUG, "frames")]).unwrap());
        let mut command = Command::new("cargo");
        restore_from(&mut command, |name| ours.get(name).cloned());
        let changes: HashMap<_, _> = command.get_envs().collect();
        assert_eq!(changes[OsStr::new(DEBUG)], Some(OsStr::new("frames")));
        for name in ours.keys().filter(|name| *name != DEBUG) {
            assert_eq!(changes[OsStr::new(name)], None, "{name} is still ours");
        }

        // An editor that wasn't started again changes nothing.
        let mut command = Command::new("cargo");
        restore_from(&mut command, |name| (name == DEBUG).then(|| "frames".into()));
        assert_eq!(command.get_envs().count(), 0);
    }
}
