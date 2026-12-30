//! The editor as a macOS app: GTK's files (settings schemas, icons, picture
//! loaders) are in `Backstage2D.app/Contents/Resources`, not where the
//! bundled libraries were built to look for them. GTK learns where from
//! environment variables, which a running program can't set safely, so the
//! editor starts itself again with them ([`relaunch`]). What it starts that
//! isn't ours (cargo, a game, a code editor) gets the user's own values back
//! ([`restore`]).

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Set to the resource folder in the editor that was started again, so it
/// doesn't do so forever.
const DONE: &str = "BACKSTAGE_RESOURCES";

/// Keeps the user's own value of a variable, under this prefix.
const KEPT: &str = "BACKSTAGE_HOST_";

const SCHEMAS: &str = "GSETTINGS_SCHEMA_DIR";
const DATA: &str = "XDG_DATA_DIRS";
const LOADERS: &str = "GDK_PIXBUF_MODULE_FILE";
/// GLib's plug-ins. We bring none, but Homebrew's would load a second GLib.
const MODULES: &str = "GIO_MODULE_DIR";
const VARIABLES: [&str; 4] = [SCHEMAS, DATA, LOADERS, MODULES];

/// The app's resource folder, if `exe` is in a macOS app that brings GTK's
/// files along.
fn resources(exe: &Path) -> Option<PathBuf> {
    let programs = exe.parent().filter(|dir| dir.ends_with("Contents/MacOS"))?;
    let resources = programs.with_file_name("Resources");
    resources.join("share/glib-2.0/schemas/gschemas.compiled").is_file().then_some(resources)
}

/// What to set for GTK to find its files in `resources`, given the user's
/// own variables.
fn settings(resources: &Path, own: impl Fn(&str) -> Option<OsString>) -> Vec<(String, OsString)> {
    let mut set = vec![(DONE.to_owned(), resources.into())];
    for name in VARIABLES {
        if let Some(value) = own(name) {
            set.push((format!("{KEPT}{name}"), value));
        }
    }
    let share = resources.join("share");
    let mut data = share.clone().into_os_string();
    if let Some(own) = own(DATA).filter(|own| !own.is_empty()) {
        data.push(":");
        data.push(own);
    }
    set.push((SCHEMAS.into(), share.join("glib-2.0/schemas").into()));
    set.push((DATA.into(), data));
    set.push((MODULES.into(), resources.join("lib/gio/modules").into()));
    let loaders = resources.join("lib/gdk-pixbuf-2.0/loaders.cache");
    if loaders.is_file() {
        set.push((LOADERS.into(), loaders.into()));
    }
    set
}

/// In an app that brings GTK's files along, replaces this process with the
/// same editor, told where they are. Returns when there's nothing to do, or
/// with why it couldn't. Call it before GTK starts.
pub fn relaunch(exe: &Path) -> std::io::Result<()> {
    let Some(resources) = resources(exe) else { return Ok(()) };
    if std::env::var_os(DONE).as_deref() == Some(resources.as_os_str()) {
        return Ok(());
    }
    // GLib splits its lists of folders there. (Finder shows it as `/`.)
    if resources.to_string_lossy().contains(':') {
        let why = format!("{} has a \":\" in its path: move the app to another folder", resources.display());
        return Err(std::io::Error::other(why));
    }
    let mut again = Command::new(exe);
    again.args(std::env::args_os().skip(1)).envs(settings(&resources, |name| std::env::var_os(name)));
    #[cfg(unix)]
    return Err(std::os::unix::process::CommandExt::exec(&mut again));
    #[cfg(not(unix))]
    Ok(())
}

/// Gives `command` the user's own variables back, where [`relaunch`] changed
/// them: ours would point other programs at the app's files. The same for
/// those of [`crate::direct_composition`].
pub fn restore(command: &mut Command) {
    crate::direct_composition::restore(command);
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
        command.env_remove(OsStr::new(&kept));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;

    /// An empty app in a temporary folder: its editor and its resources.
    fn app(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("bs2d-bundle-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let contents = root.join("Backstage2D.app/Contents");
        fs::create_dir_all(contents.join("MacOS")).unwrap();
        let schemas = contents.join("Resources/share/glib-2.0/schemas");
        fs::create_dir_all(&schemas).unwrap();
        fs::write(schemas.join("gschemas.compiled"), "").unwrap();
        (contents.join("MacOS/backstage_tools"), contents.join("Resources"))
    }

    #[test]
    fn only_an_app_with_gtks_files_has_resources() {
        let (exe, expected) = app("resources");
        assert_eq!(resources(&exe), Some(expected.clone()));
        assert_eq!(resources(Path::new("/repo/target/debug/backstage_tools")), None);
        // An app that relies on the system's GTK.
        fs::remove_file(expected.join("share/glib-2.0/schemas/gschemas.compiled")).unwrap();
        assert_eq!(resources(&exe), None);
    }

    #[test]
    fn gtk_is_sent_to_the_apps_files_before_the_users() {
        let (_, dir) = app("settings");
        let set: HashMap<_, _> = settings(&dir, |_| None).into_iter().collect();
        assert_eq!(set[SCHEMAS], dir.join("share/glib-2.0/schemas"));
        assert_eq!(set[DATA], dir.join("share"));
        // Never Homebrew's, even with none of our own.
        assert_eq!(set[MODULES], dir.join("lib/gio/modules"));
        // Naming a file that isn't there would lose GTK its built-in loaders.
        assert!(!set.contains_key(LOADERS));

        let loaders = dir.join("lib/gdk-pixbuf-2.0/loaders.cache");
        fs::create_dir_all(loaders.parent().unwrap()).unwrap();
        fs::write(&loaders, "").unwrap();
        let own = |name: &str| (name == DATA).then(|| OsString::from("/mine"));
        let set: HashMap<_, _> = settings(&dir, own).into_iter().collect();
        assert_eq!(set[LOADERS], loaders);
        assert_eq!(set[DATA].to_str().unwrap(), format!("{}:/mine", dir.join("share").display()));
    }

    #[test]
    fn other_programs_get_the_users_own_variables_back() {
        let (_, dir) = app("restore");
        let own = |name: &str| (name == DATA).then(|| OsString::from("/mine"));
        let ours: HashMap<_, _> = settings(&dir, own).into_iter().collect();
        let mut command = Command::new("cargo");
        restore_from(&mut command, |name| ours.get(name).cloned());
        let changes: HashMap<_, _> = command.get_envs().collect();
        assert_eq!(changes[OsStr::new(DATA)], Some(OsStr::new("/mine")));
        for name in ours.keys().filter(|name| *name != DATA) {
            assert_eq!(changes[OsStr::new(name)], None, "{name} is still ours");
        }

        // An editor that wasn't started again changes nothing.
        let mut command = Command::new("cargo");
        restore_from(&mut command, own);
        assert_eq!(command.get_envs().count(), 0);
    }
}
