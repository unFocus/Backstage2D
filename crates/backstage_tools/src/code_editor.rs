//! Opening game code in the user's own code editor (EP-33): the editors we
//! know, where they're installed, and how each is told what to open. The
//! editor has none of its own (ADR 0009's addendum).

use crate::{game_build, process_tree};
use backstage_protocol::dirs::Platform;
use gtk::prelude::*;
use relm4::gtk;
use serde::{Deserialize, Serialize};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::rc::Rc;
use std::time::{Duration, Instant};
use std::{fs, io, thread};

/// The code editor the user chose, as kept in the preferences.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeEditor {
    App(App),
    /// Whatever the system opens the file with.
    System,
    /// A command line: see [`custom_command`].
    Command(String),
}

/// A code editor we know how to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum App {
    VsCode,
    VsCodium,
    Cursor,
    Zed,
    RustRover,
    SublimeText,
    Kate,
}

impl App {
    pub const ALL: [Self; 7] = [
        Self::VsCode,
        Self::VsCodium,
        Self::Cursor,
        Self::Zed,
        Self::RustRover,
        Self::SublimeText,
        Self::Kate,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::VsCode => "Visual Studio Code",
            Self::VsCodium => "VSCodium",
            Self::Cursor => "Cursor",
            Self::Zed => "Zed",
            Self::RustRover => "RustRover",
            Self::SublimeText => "Sublime Text",
            Self::Kate => "Kate",
        }
    }

    /// Where its program may be, best first.
    fn candidates(self, places: &Places) -> Vec<PathBuf> {
        match places.platform {
            Platform::Windows => self.windows_candidates(places),
            Platform::Macos => {
                let inside = match self {
                    Self::VsCode => "Visual Studio Code.app/Contents/Resources/app/bin/code",
                    Self::VsCodium => "VSCodium.app/Contents/Resources/app/bin/codium",
                    Self::Cursor => "Cursor.app/Contents/Resources/app/bin/cursor",
                    Self::Zed => "Zed.app/Contents/MacOS/cli",
                    Self::RustRover => "RustRover.app/Contents/MacOS/rustrover",
                    Self::SublimeText => "Sublime Text.app/Contents/SharedSupport/bin/subl",
                    Self::Kate => "Kate.app/Contents/MacOS/kate",
                };
                let mut found = self.on_path(places);
                found.push(Path::new("/Applications").join(inside));
                found.extend(places.home.iter().map(|home| home.join("Applications").join(inside)));
                found
            }
            Platform::Xdg => {
                let mut found = self.on_path(places);
                let flatpak = match self {
                    Self::VsCode => Some("com.visualstudio.code"),
                    Self::VsCodium => Some("com.vscodium.codium"),
                    Self::Zed => Some("dev.zed.Zed"),
                    Self::RustRover => Some("com.jetbrains.RustRover"),
                    Self::Kate => Some("org.kde.kate"),
                    Self::Cursor | Self::SublimeText => None,
                };
                if let Some(id) = flatpak {
                    let data = places.data_home.iter().cloned().chain(["/var/lib".into()]);
                    found.extend(data.map(|dir| dir.join("flatpak/exports/bin").join(id)));
                }
                found
            }
        }
    }

    /// Its command in each folder of `PATH`, and in those that a desktop's
    /// `PATH` often lacks.
    fn on_path(self, places: &Places) -> Vec<PathBuf> {
        let names: &[&str] = match self {
            Self::VsCode => &["code"],
            Self::VsCodium => &["codium"],
            Self::Cursor => &["cursor"],
            Self::Zed => &["zeditor", "zed"],
            Self::RustRover => &["rustrover"],
            Self::SublimeText => &["subl"],
            Self::Kate => &["kate"],
        };
        let mut dirs = places.path.clone();
        dirs.extend(
            places.home.iter().flat_map(|home| {
                [home.join(".local/bin"), home.join(".local/share/JetBrains/Toolbox/scripts")]
            }),
        );
        dirs.extend(
            ["/home/linuxbrew/.linuxbrew/bin", "/opt/homebrew/bin", "/usr/local/bin", "/snap/bin"]
                .map(PathBuf::from),
        );
        // ZFS has a `zed` too, its event daemon.
        let zfs = |dir: &Path, name: &str| {
            name == "zed" && (dir.ends_with("sbin") || dir.join("zfs").exists() || dir.join("zpool").exists())
        };
        let mut found = Vec::new();
        for name in names {
            found.extend(dirs.iter().filter(|dir| !zfs(dir, name)).map(|dir| dir.join(name)));
        }
        found
    }

    /// The programs themselves, not the `.cmd` files that `PATH` has for some
    /// of them: those open a console, and have rules of their own for quoting.
    fn windows_candidates(self, places: &Places) -> Vec<PathBuf> {
        let mut found = Vec::new();
        let user = places.local_app_data.iter().map(|dir| dir.join("Programs"));
        let programs: Vec<_> = user.chain(places.program_files.iter().cloned()).collect();
        // Installed elsewhere, VS Code and its kin have `bin` in `PATH`.
        let beside_bin = |exe: &str| {
            let bins = places.path.iter().filter(|dir| dir.ends_with("bin"));
            bins.filter_map(|bin| Some(bin.parent()?.join(exe))).collect::<Vec<_>>()
        };
        let mut installed = |inside: &str| found.extend(programs.iter().map(|dir| dir.join(inside)));
        match self {
            Self::VsCode => {
                installed("Microsoft VS Code/Code.exe");
                found.extend(beside_bin("Code.exe"));
            }
            Self::VsCodium => {
                installed("VSCodium/VSCodium.exe");
                found.extend(beside_bin("VSCodium.exe"));
            }
            Self::Cursor => installed("cursor/Cursor.exe"),
            Self::Zed => installed("Zed/bin/zed.exe"),
            Self::SublimeText => installed("Sublime Text/subl.exe"),
            Self::Kate => installed("Kate/bin/kate.exe"),
            Self::RustRover => {
                // The folder may have the version in its name.
                for dir in programs.iter().flat_map(|dir| [dir.clone(), dir.join("JetBrains")]) {
                    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
                    let mut versions: Vec<_> = entries
                        .filter(|e| e.file_name().to_string_lossy().starts_with("RustRover"))
                        .map(|e| e.path().join("bin/rustrover64.exe"))
                        .collect();
                    versions.sort();
                    found.extend(versions.into_iter().rev());
                }
            }
        }
        found
    }

    /// Its program, if it's installed.
    pub fn find(self, places: &Places) -> Option<PathBuf> {
        self.candidates(places).into_iter().find(|program| program.is_file())
    }

    /// What to start it with to open `target`.
    fn arguments(self, target: &Target) -> Vec<OsString> {
        let mut args: Vec<OsString> = target.folder.iter().map(|folder| folder.into()).collect();
        let file = target.file.as_os_str();
        let Some(line) = target.line else {
            args.push(file.into());
            return args;
        };
        let mut file_and_line = file.to_owned();
        file_and_line.push(format!(":{line}"));
        match self {
            Self::VsCode | Self::VsCodium | Self::Cursor => args.extend(["--goto".into(), file_and_line]),
            Self::Zed | Self::SublimeText => args.push(file_and_line),
            Self::RustRover | Self::Kate => {
                args.extend(["--line".into(), line.to_string().into(), file.into()])
            }
        }
        args
    }
}

/// Where to look for programs.
pub struct Places {
    platform: Platform,
    path: Vec<PathBuf>,
    home: Option<PathBuf>,
    /// `$XDG_DATA_HOME` or `~/.local/share`, where a user's Flatpaks are.
    data_home: Option<PathBuf>,
    local_app_data: Option<PathBuf>,
    program_files: Vec<PathBuf>,
}

impl Places {
    /// This computer's.
    pub fn here() -> Self {
        let var = |name| std::env::var_os(name).filter(|v| !v.is_empty());
        let home = std::env::home_dir();
        Self {
            platform: Platform::CURRENT,
            path: var("PATH")
                .map(|path| std::env::split_paths(&path).filter(|dir| dir.is_absolute()).collect())
                .unwrap_or_default(),
            data_home: var("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| Some(home.as_ref()?.join(".local/share"))),
            home,
            local_app_data: var("LOCALAPPDATA").map(PathBuf::from),
            program_files: ["ProgramFiles", "ProgramFiles(x86)"]
                .into_iter()
                .filter_map(var)
                .map(PathBuf::from)
                .collect(),
        }
    }
}

/// What to open. Its paths are full ones.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    /// The project's folder, if the user trusts it: an editor given the
    /// folder may run what's in it, as rust-analyzer does build scripts.
    pub folder: Option<PathBuf>,
    pub file: PathBuf,
    /// From 1.
    pub line: Option<u32>,
}

/// A program to start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

/// `text` split at spaces, but for those in single or double quotes. A
/// backslash is only a backslash, since Windows' paths have them. `None` if
/// a quote isn't closed.
fn words(text: &str) -> Option<Vec<String>> {
    let (mut words, mut word, mut quote) = (Vec::new(), None::<String>, None);
    for c in text.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    quote.is_none().then_some(words)
}

/// `word` with `{file}`, `{line}`, and `{folder}` filled in, or `None` if it
/// names a folder that can't be given.
fn filled(word: &str, target: &Target) -> Option<OsString> {
    let mut out = OsString::new();
    let mut rest = word;
    while let Some(at) = rest.find('{') {
        out.push(&rest[..at]);
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("{file}") {
            out.push(&target.file);
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{line}") {
            out.push(target.line.unwrap_or(1).to_string());
            rest = after;
        } else if let Some(after) = rest.strip_prefix("{folder}") {
            out.push(target.folder.as_ref()?);
            rest = after;
        } else {
            out.push("{");
            rest = &rest[1..];
        }
    }
    out.push(rest);
    Some(out)
}

/// Kinds of files that every system's default app shows. What isn't listed may
/// be run instead: Windows starts a `.bat` or `.js`, and macOS a `.command`.
const SHOWN: [&str; 14] =
    ["rs", "toml", "ron", "json", "md", "txt", "csv", "tsv", "yaml", "yml", "wgsl", "glsl", "xml", "lock"];

/// Whether the system may be asked to open `file`.
fn system_shows(file: &Path) -> bool {
    let kind = file.extension().and_then(|kind| kind.to_str());
    kind.is_some_and(|kind| SHOWN.iter().any(|shown| kind.eq_ignore_ascii_case(shown)))
}

/// `launch`, let into `target`'s folder or file if it's a Flatpak: its sandbox
/// may have only the home folder, or none of it.
fn through_flatpak(launch: Launch, target: &Target) -> Launch {
    let Some(id) = launch
        .program
        .file_name()
        .filter(|_| launch.program.parent().is_some_and(|dir| dir.ends_with("flatpak/exports/bin")))
    else {
        return launch;
    };
    let path = target.folder.as_ref().unwrap_or(&target.file).to_string_lossy();
    // A `:` would start its options.
    let path = path.replace('\\', r"\\").replace(':', r"\:");
    let mut args = vec!["run".into(), format!("--filesystem={path}").into(), id.to_owned()];
    args.extend(launch.args);
    Launch { program: "flatpak".into(), args }
}

/// The user's own command line, filled in for `target`. It's split into
/// words here and never goes through a shell, so a file's name can't be
/// taken for part of the command. Without `{file}`, the file goes last. One
/// with `{folder}` is refused when there's none to give: what's left without
/// it could mean something else. `{line}` is 1 when there's no other.
fn custom_command(text: &str, target: &Target) -> Result<Launch, String> {
    let words = words(text).ok_or("The command has a quote that isn't closed.")?;
    let (program, args) =
        words.split_first().filter(|(p, _)| !p.is_empty()).ok_or("The command is empty.")?;
    let names_file = args.iter().any(|arg| arg.contains("{file}"));
    let args: Option<Vec<_>> = args.iter().map(|arg| filled(arg, target)).collect();
    let mut args = args.ok_or(
        "Your command needs the project's folder, which a code editor gets only if you trust the project.",
    )?;
    if !names_file {
        args.push(target.file.clone().into());
    }
    Ok(Launch { program: program.into(), args })
}

impl CodeEditor {
    /// What's wrong with it, if the user has to correct it.
    fn problem(&self) -> Option<String> {
        let Self::Command(text) = self else { return None };
        let target = Target { folder: Some(PathBuf::new()), file: PathBuf::new(), line: None };
        custom_command(text, &target).err()
    }

    /// The program that opens `target`: `None` if the system knows it.
    pub fn launch(&self, target: &Target, places: &Places) -> Result<Option<Launch>, String> {
        match self {
            Self::System if system_shows(&target.file) => Ok(None),
            Self::System => {
                let name = target.file.file_name().unwrap_or_default().to_string_lossy();
                Err(format!(
                    "The system might run {name} rather than show it. A code editor of your own can open it."
                ))
            }
            Self::Command(text) => custom_command(text, target).map(Some),
            Self::App(app) => {
                let program = app.find(places).ok_or_else(|| format!("{} wasn't found.", app.name()))?;
                Ok(Some(through_flatpak(Launch { program, args: app.arguments(target) }, target)))
            }
        }
    }
}

/// How soon a code editor must end to have failed to start: one that the user
/// closes later may end in any way.
const STARTING: Duration = Duration::from_secs(5);

/// Starts `launch`. `failed` is called, from another thread, if it ends at
/// once with an error. It isn't stopped when this editor quits.
pub fn start(launch: &Launch, failed: impl FnOnce(String) + Send + 'static) -> io::Result<()> {
    let mut command = std::process::Command::new(&launch.program);
    command.args(&launch.args).stdout(Stdio::null()).stderr(Stdio::null());
    game_build::use_the_projects_toolchain(&mut command);
    process_tree::in_its_own(&mut command);
    let started = Instant::now();
    let mut child = command.spawn()?;
    let program = launch.program.display().to_string();
    thread::spawn(move || {
        if let Ok(status) = child.wait()
            && !status.success()
            && started.elapsed() < STARTING
        {
            failed(format!("{program} stopped at once ({status})."));
        }
    });
    Ok(())
}

/// What an [`EditorPicker`] lists: `chosen`, installed or not, among the
/// editors found.
fn listed(found: &[App], chosen: Option<&CodeEditor>, may_ask: bool) -> Vec<(String, Pick)> {
    let mut list = Vec::new();
    if may_ask {
        list.push(("Ask when it's needed".to_owned(), Pick::Ask));
    }
    for app in App::ALL {
        if found.contains(&app) {
            list.push((app.name().to_owned(), Pick::App(app)));
        } else if chosen == Some(&CodeEditor::App(app)) {
            list.push((format!("{} (not found)", app.name()), Pick::App(app)));
        }
    }
    list.push(("The system's default app".to_owned(), Pick::System));
    list.push(("Custom command".to_owned(), Pick::Command));
    list
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pick {
    Ask,
    App(App),
    System,
    Command,
}

impl Pick {
    fn of(chosen: Option<&CodeEditor>) -> Self {
        match chosen {
            None => Self::Ask,
            Some(CodeEditor::App(app)) => Self::App(*app),
            Some(CodeEditor::System) => Self::System,
            Some(CodeEditor::Command(_)) => Self::Command,
        }
    }
}

const COMMAND_HINT: &str = "{file} is the file, {line} its line, and {folder} the project's folder.";

/// A list of code editors to choose from, with a field for a command.
#[derive(Clone)]
pub struct EditorPicker {
    root: gtk::Box,
    list: gtk::DropDown,
    command: gtk::Entry,
    hint: gtk::Label,
    may_ask: bool,
    picks: Rc<RefCell<Vec<Pick>>>,
    /// What it was last set to, or told.
    current: Rc<RefCell<Option<CodeEditor>>>,
    quiet: Rc<Cell<bool>>,
}

impl EditorPicker {
    /// `may_ask` lists choosing none, too. `on_change` gets each choice once
    /// it's whole: a command when its field is left.
    pub fn new(may_ask: bool, on_change: impl Fn(Option<CodeEditor>) + 'static) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let list = gtk::DropDown::from_strings(&[]);
        // Enter also presses the default button, where there is one.
        let command = gtk::Entry::builder()
            .placeholder_text("my-editor {folder} {file}:{line}")
            .activates_default(true)
            .build();
        let hint = gtk::Label::builder().xalign(0.0).wrap(true).build();
        hint.add_css_class("dim-label");
        hint.add_css_class("caption");
        root.append(&list);
        root.append(&command);
        root.append(&hint);
        let picker = Self {
            root,
            list,
            command,
            hint,
            may_ask,
            picks: Rc::default(),
            current: Rc::default(),
            quiet: Rc::default(),
        };
        let on_change: Rc<dyn Fn(Option<CodeEditor>)> = Rc::new(on_change);
        // The widgets' own signals hold them weakly, or they'd never be freed.
        let tell = {
            let (list, command, hint) =
                (picker.list.downgrade(), picker.command.downgrade(), picker.hint.downgrade());
            let (picks, current, quiet) =
                (picker.picks.clone(), picker.current.clone(), picker.quiet.clone());
            move || {
                let (Some(list), Some(command), Some(hint)) =
                    (list.upgrade(), command.upgrade(), hint.upgrade())
                else {
                    return;
                };
                if quiet.get() {
                    return;
                }
                let chosen = picks.borrow().get(list.selected() as usize).copied();
                show_command(chosen, &command, &hint);
                if let Some(Ok(value)) = chosen.map(|pick| value(pick, &command))
                    && *current.borrow() != value
                {
                    current.replace(value.clone());
                    on_change(value);
                }
            }
        };
        let t = tell.clone();
        let (command, quiet) = (picker.command.downgrade(), picker.quiet.clone());
        picker.list.connect_selected_notify(move |_| {
            t();
            // Chosen with no command yet: it's to be typed.
            if let Some(command) = command.upgrade()
                && !quiet.get()
                && WidgetExt::is_visible(&command)
            {
                // Once the list has closed, which takes the focus back.
                gtk::glib::idle_add_local_once(move || {
                    command.grab_focus();
                });
            }
        });
        let t = tell.clone();
        picker.command.connect_activate(move |_| t());
        let focus = gtk::EventControllerFocus::new();
        focus.connect_leave(move |_| tell());
        picker.command.add_controller(focus);
        picker
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// Shows `chosen` among the editors installed now. One already shown
    /// stays as it is, with a command that's still being typed.
    pub fn set(&self, chosen: Option<&CodeEditor>) {
        if !self.picks.borrow().is_empty() && self.current.borrow().as_ref() == chosen {
            return;
        }
        self.look(chosen);
    }

    /// Looks for the installed editors again, and shows `chosen`.
    pub fn look(&self, chosen: Option<&CodeEditor>) {
        let places = Places::here();
        let found: Vec<_> = App::ALL.into_iter().filter(|app| app.find(&places).is_some()).collect();
        let listed = listed(&found, chosen, self.may_ask);
        let names: Vec<&str> = listed.iter().map(|(name, _)| name.as_str()).collect();
        let picks: Vec<_> = listed.iter().map(|(_, pick)| *pick).collect();
        let at = picks.iter().position(|pick| *pick == Pick::of(chosen)).unwrap_or(0);
        self.quiet.set(true);
        self.list.set_model(Some(&gtk::StringList::new(&names)));
        self.list.set_selected(at as u32);
        self.command.set_text(match chosen {
            Some(CodeEditor::Command(text)) => text,
            _ => "",
        });
        show_command(picks.get(at).copied(), &self.command, &self.hint);
        self.picks.replace(picks);
        self.current.replace(chosen.cloned());
        self.quiet.set(false);
    }

    /// The choice as it is now, or what's wrong with it.
    pub fn value(&self) -> Result<Option<CodeEditor>, String> {
        let pick = self.picks.borrow().get(self.list.selected() as usize).copied();
        value(pick.unwrap_or(Pick::Ask), &self.command)
    }
}

fn value(pick: Pick, command: &gtk::Entry) -> Result<Option<CodeEditor>, String> {
    let editor = match pick {
        Pick::Ask => return Ok(None),
        Pick::App(app) => CodeEditor::App(app),
        Pick::System => CodeEditor::System,
        Pick::Command => CodeEditor::Command(command.text().trim().to_owned()),
    };
    editor.problem().map_or(Ok(Some(editor)), Err)
}

/// Shows the command's field if `pick` is that, with what's wrong in it.
fn show_command(pick: Option<Pick>, command: &gtk::Entry, hint: &gtk::Label) {
    let shown = pick == Some(Pick::Command);
    command.set_visible(shown);
    hint.set_visible(shown);
    let problem = value(Pick::Command, command).err().filter(|_| !command.text().is_empty());
    hint.set_label(&problem.unwrap_or_else(|| COMMAND_HINT.to_owned()));
}

/// Asks which code editor to use, the first time one is needed. `on_open`
/// gets the answer, which the preferences keep.
pub fn ask(parent: &gtk::ApplicationWindow, on_open: impl Fn(CodeEditor) + 'static) -> gtk::Window {
    let window = gtk::Window::builder()
        .title("Open Game Code")
        .transient_for(parent)
        .destroy_with_parent(true)
        .modal(true)
        .resizable(false)
        .default_width(420)
        .build();
    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.set_margin_top(18);
    root.set_margin_bottom(18);
    root.set_margin_start(18);
    root.set_margin_end(18);
    let label = gtk::Label::builder()
        .label("Game code opens in a code editor of your own. Which one? You can change it later in Preferences.")
        .xalign(0.0)
        .wrap(true)
        .max_width_chars(50)
        .build();
    root.append(&label);
    let picker = EditorPicker::new(false, |_| {});
    picker.look(None);
    root.append(picker.widget());

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    let cancel = gtk::Button::with_label("Cancel");
    let open = gtk::Button::with_label("Open");
    open.add_css_class("suggested-action");
    buttons.append(&cancel);
    buttons.append(&open);
    root.append(&buttons);
    window.set_child(Some(&root));
    window.set_default_widget(Some(&open));

    // Weak: the window owns what would keep it.
    let win = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(win) = win.upgrade() {
            win.close();
        }
    });
    let win = window.downgrade();
    open.connect_clicked(move |_| match picker.value() {
        Ok(Some(editor)) => {
            if let Some(win) = win.upgrade() {
                win.close();
            }
            on_open(editor);
        }
        Ok(None) => {}
        Err(why) => {
            picker.hint.set_label(&why);
            picker.command.grab_focus();
        }
    });
    let keys = gtk::EventControllerKey::new();
    let win = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| match win.upgrade() {
        Some(win) if key == gtk::gdk::Key::Escape => {
            win.close();
            gtk::glib::Propagation::Stop
        }
        _ => gtk::glib::Propagation::Proceed,
    });
    window.add_controller(keys);
    window.present();
    window
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(folder: bool, line: Option<u32>) -> Target {
        Target {
            folder: folder.then(|| "/my games/a.bs2d".into()),
            file: "/my games/a.bs2d/src/game.rs".into(),
            line,
        }
    }

    const FOLDER: &str = "/my games/a.bs2d";
    const FILE: &str = "/my games/a.bs2d/src/game.rs";
    const FILE_12: &str = "/my games/a.bs2d/src/game.rs:12";

    #[test]
    fn each_editor_is_told_the_folder_the_file_and_the_line() {
        for app in App::ALL {
            assert_eq!(app.arguments(&target(true, None)), [FOLDER, FILE], "{app:?}");
            assert_eq!(app.arguments(&target(false, None)), [FILE], "{app:?}");
            let at_line: &[&str] = match app {
                App::VsCode | App::VsCodium | App::Cursor => &[FOLDER, "--goto", FILE_12],
                App::Zed | App::SublimeText => &[FOLDER, FILE_12],
                App::RustRover | App::Kate => &[FOLDER, "--line", "12", FILE],
            };
            assert_eq!(app.arguments(&target(true, Some(12))), at_line, "{app:?}");
        }
    }

    #[test]
    fn a_custom_command_is_split_then_filled_in() {
        let run = |text: &str, target: &Target| custom_command(text, target).unwrap();
        let launch =
            run(r#""C:\My Apps\ed.exe" -n '{folder}' {file}:{line} {other}"#, &target(true, Some(12)));
        assert_eq!(launch.program, Path::new(r"C:\My Apps\ed.exe"));
        assert_eq!(launch.args, ["-n", FOLDER, FILE_12, "{other}"], "spaces in a path don't split it");

        assert_eq!(run("ed --at={line} {file}", &target(false, None)).args, ["--at=1", FILE]);
        for needs_folder in ["ed --workdir {folder} -e vi {file}", "ed --open={folder}:{file}"] {
            assert!(custom_command(needs_folder, &target(false, None)).is_err(), "{needs_folder}");
            assert_eq!(CodeEditor::Command(needs_folder.into()).problem(), None, "it's fine for others");
        }
        assert_eq!(run("ed -w", &target(true, None)).args, ["-w", FILE], "the file goes last");
        assert_eq!(run("ed ''", &target(true, None)).args, ["", FILE]);

        // Names with our own marks, or a shell's, are only names.
        let odd = Target { file: "/a/{line} $(b);.rs".into(), ..target(false, None) };
        assert_eq!(run("ed {file}", &odd).args, ["/a/{line} $(b);.rs"]);

        for bad in ["", "  ", "''", "ed '{file}"] {
            assert!(custom_command(bad, &target(true, None)).is_err(), "{bad:?}");
            assert!(CodeEditor::Command(bad.into()).problem().is_some(), "{bad:?}");
        }
    }

    #[test]
    fn a_flatpak_is_let_into_what_it_opens() {
        let program = PathBuf::from("/var/lib/flatpak/exports/bin/dev.zed.Zed");
        let launch = |folder| {
            let target = target(folder, None);
            through_flatpak(Launch { program: program.clone(), args: App::Zed.arguments(&target) }, &target)
        };
        assert_eq!(launch(true).program, Path::new("flatpak"));
        let whole = ["run", "--filesystem=/my games/a.bs2d", "dev.zed.Zed", FOLDER, FILE];
        assert_eq!(launch(true).args, whole);
        let alone = ["run", "--filesystem=/my games/a.bs2d/src/game.rs", "dev.zed.Zed", FILE];
        assert_eq!(launch(false).args, alone);

        let odd = Target { folder: None, file: "/a:ro".into(), line: None };
        let launch = through_flatpak(Launch { program, args: vec![] }, &odd);
        assert_eq!(launch.args[1], r"--filesystem=/a\:ro");
        let own = Launch { program: "/usr/bin/kate".into(), args: vec![] };
        assert_eq!(through_flatpak(own.clone(), &odd), own);
    }

    #[test]
    fn the_system_is_never_asked_to_open_what_it_might_run() {
        let here = places(Platform::Windows, Path::new("/nowhere"), &[]);
        let ask = |file: &str| {
            CodeEditor::System.launch(&Target { file: file.into(), ..target(true, None) }, &here)
        };
        for shown in ["game.rs", "LEVELS.JSON", "a.b.toml"] {
            assert_eq!(ask(shown), Ok(None), "{shown}");
        }
        for run in ["setup.bat", "a.rs.exe", "a.js", "a.command", "setup", ".rs"] {
            assert!(ask(run).is_err(), "{run}");
        }
    }

    fn scratch(name: &str, files: &[&str]) -> PathBuf {
        let root = std::env::temp_dir().join(format!("backstage-code-editor-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for file in files {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
        root
    }

    fn places(platform: Platform, root: &Path, path: &[&str]) -> Places {
        Places {
            platform,
            path: path.iter().map(|dir| root.join(dir)).collect(),
            home: Some(root.join("home")),
            data_home: Some(root.join("data")),
            local_app_data: Some(root.join("local")),
            program_files: vec![root.join("programs")],
        }
    }

    #[test]
    fn editors_are_found_on_path_and_among_flatpaks() {
        let root = scratch(
            "linux",
            &[
                "bin/kate",
                "home/.local/bin/codium",
                "data/flatpak/exports/bin/dev.zed.Zed",
                "zfs/zed",
                "zfs/zfs",
            ],
        );
        // Only what's in the scratch folder: this computer has its own.
        let find = |app: App, path: &[&str]| {
            let found = app.candidates(&places(Platform::Xdg, &root, path));
            found.into_iter().filter(|p| p.starts_with(&root)).find(|p| p.is_file())
        };
        assert_eq!(find(App::Kate, &["empty", "bin"]), Some(root.join("bin/kate")));
        assert_eq!(find(App::Kate, &[]), None);
        assert_eq!(find(App::VsCodium, &[]), Some(root.join("home/.local/bin/codium")));
        let flatpak = root.join("data/flatpak/exports/bin/dev.zed.Zed");
        assert_eq!(find(App::Zed, &["zfs"]), Some(flatpak), "ZFS's zed isn't an editor");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn editors_are_found_where_macos_and_windows_install_them() {
        let zed = "home/Applications/Zed.app/Contents/MacOS/cli";
        let windows = [
            "local/Programs/Microsoft VS Code/Code.exe",
            "elsewhere/VSCodium.exe",
            "elsewhere/bin/codium.cmd",
            "programs/JetBrains/RustRover 2026.1/bin/rustrover64.exe",
            "programs/JetBrains/RustRover 2026.3/bin/rustrover64.exe",
        ];
        let root = scratch("installed", &[&[zed][..], &windows].concat());
        let mac = App::Zed.candidates(&places(Platform::Macos, &root, &[]));
        assert!(mac.contains(&root.join(zed)), "{mac:?}");
        let here = places(Platform::Windows, &root, &["elsewhere/bin"]);
        for (app, at) in [(App::VsCode, 0), (App::VsCodium, 1), (App::RustRover, 4)] {
            assert_eq!(app.find(&here), Some(root.join(windows[at])), "{app:?}");
        }
        assert_eq!(App::Kate.find(&here), None);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn an_editor_thats_gone_says_so_and_stays_listed() {
        let root = scratch("gone", &[]);
        let here = places(Platform::Windows, &root, &[]);
        let chosen = CodeEditor::App(App::Cursor);
        let why = chosen.launch(&target(true, None), &here).unwrap_err();
        assert_eq!(why, "Cursor wasn't found.");
        assert_eq!(CodeEditor::System.launch(&target(true, None), &here), Ok(None));

        let names = |found: &[App], chosen: Option<&CodeEditor>, may_ask| {
            listed(found, chosen, may_ask).into_iter().map(|(name, _)| name).collect::<Vec<_>>()
        };
        let (system, custom) = ("The system's default app", "Custom command");
        assert_eq!(names(&[App::Zed], Some(&chosen), false), ["Cursor (not found)", "Zed", system, custom]);
        assert_eq!(
            names(&[App::Cursor], Some(&chosen), true),
            ["Ask when it's needed", "Cursor", system, custom]
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_editor_that_fails_to_start_is_reported() {
        let run = |text: &str| {
            let (tx, rx) = std::sync::mpsc::channel();
            let launch = custom_command(text, &target(false, None)).unwrap();
            start(&launch, move |why| tx.send(why).unwrap()).map(|()| rx.recv().ok())
        };
        assert!(run("/nowhere/at/all").is_err());
        assert!(run("false").unwrap().unwrap().contains("stopped at once"));
        assert_eq!(run("true").unwrap(), None);
    }
}
