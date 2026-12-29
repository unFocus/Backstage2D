//! What Play and Publish show of a build of game code (PB-14, EP-34): a strip over the
//! stage while it runs, a window with everything cargo said when it fails,
//! and what to do when there's no Rust to build with.

use crate::game_build::{BuildFailure, Purpose};
use relm4::gtk;
use relm4::gtk::prelude::*;
use relm4::gtk::{gdk, glib};
use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Where Rust comes from.
pub const GET_RUST: &str = "https://rustup.rs";

/// What to say when there's no `cargo`, on the system `os` names (as
/// `std::env::consts::OS` does).
pub fn missing_rust(os: &str) -> String {
    let also = match os {
        "windows" => {
            " On Windows it also needs the Visual Studio Build Tools, which Rust's installer offers to install."
        }
        "macos" => {
            " On macOS it also needs Apple's command-line tools: run “xcode-select --install” in Terminal."
        }
        _ => "",
    };
    format!(
        "This project has game code, and building it needs Rust, which wasn't found. \
         Install it with rustup, then try again.{also}"
    )
}

/// What the strip says of a build: the crate being compiled, if cargo has
/// said, and how long the build has run.
fn strip_text(compiling: Option<&str>, elapsed: Duration) -> String {
    let seconds = elapsed.as_secs();
    let time = format!("{}:{:02}", seconds / 60, seconds % 60);
    match compiling {
        Some(name) => format!("Building the game · {name} · {time}"),
        None => format!("Building the game · {time}"),
    }
}

struct Progress {
    started: Instant,
    compiling: Option<String>,
}

/// The strip over the stage while a build runs.
pub struct BuildStrip {
    root: gtk::Box,
    label: gtk::Label,
    progress: Option<Progress>,
}

impl BuildStrip {
    /// Hidden at first. `on_stop` is called when Stop is clicked.
    pub fn new(on_stop: impl Fn() + 'static) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        root.add_css_class("backstage-build-strip");
        root.set_halign(gtk::Align::Start);
        root.set_visible(false);
        let label = gtk::Label::new(None);
        // So the time doesn't shake as it counts.
        label.add_css_class("numeric");
        label.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        root.append(&label);
        let stop = gtk::Button::with_label("Stop");
        stop.set_tooltip_text(Some("Stop building the game"));
        // The stage keeps the keys.
        stop.set_focus_on_click(false);
        stop.connect_clicked(move |_| on_stop());
        root.append(&stop);
        Self { root, label, progress: None }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// A build started.
    pub fn show(&mut self) {
        self.progress = Some(Progress { started: Instant::now(), compiling: None });
        self.refresh();
        self.root.set_visible(true);
    }

    /// The build started compiling the crate `name`.
    pub fn compiling(&mut self, name: String) {
        if let Some(progress) = &mut self.progress {
            progress.compiling = Some(name);
        }
        self.refresh();
    }

    /// Shows the time as it is now.
    pub fn refresh(&self) {
        if let Some(Progress { started, compiling }) = &self.progress {
            self.label.set_label(&strip_text(compiling.as_deref(), started.elapsed()));
        }
    }

    /// The build ended or was stopped.
    pub fn hide(&mut self) {
        self.progress = None;
        self.root.set_visible(false);
    }
}

/// A build that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// The project's folder, in full.
    pub folder: PathBuf,
    /// Everything cargo said.
    pub output: String,
    /// What the build was for.
    purpose: Purpose,
    /// The folder its paths start from.
    workspace: PathBuf,
}

impl Report {
    pub fn new(folder: PathBuf, purpose: Purpose, failure: BuildFailure) -> Self {
        // As the text shown has them: GTK starts a line at each of these.
        let output = failure.output.replace("\r\n", "\n").replace(['\r', '\u{2029}'], "\n");
        let workspace = failure.workspace.unwrap_or_else(|| folder.clone());
        Self { folder, output, purpose, workspace }
    }

    /// The line of the first error, from 0: the later ones, and cargo's
    /// summary, often follow from it.
    fn first_error(&self) -> Option<usize> {
        self.output.lines().position(|line| line.starts_with("error:") || line.starts_with("error["))
    }

    /// The places in the project's own files that the output names, as the
    /// compiler does: `  --> src/game.rs:12:5`.
    fn links(&self) -> Vec<Link> {
        let mut found: HashMap<&str, Option<PathBuf>> = HashMap::new();
        let named = self.output.lines().enumerate().filter_map(|(row, text)| {
            let (file, line, columns) = location(text)?;
            let path = found.entry(file).or_insert_with(|| self.own_file(file)).clone()?;
            Some(Link { row, columns, file: path, line })
        });
        named.collect()
    }

    /// The full path of `file`, if it's in the project's folder.
    fn own_file(&self, file: &str) -> Option<PathBuf> {
        // The compiler's `..` may lead out of the folder, and so may a link.
        let path = self.workspace.join(file).canonicalize().ok().filter(|path| path.is_file())?;
        let inside = path.strip_prefix(self.folder.canonicalize().ok()?).ok()?;
        // By the folder's own name, as the code editor is given it.
        Some(self.folder.join(inside))
    }

    /// What Copy All copies: enough for a coding agent to start from.
    fn to_copy(&self) -> String {
        format!(
            "The game code of the Backstage2D project in this folder doesn't build:\n{}\n\n$ cargo {}\n{}\n",
            self.folder.display(),
            self.purpose.cargo_args().join(" "),
            self.output.trim_end()
        )
    }
}

/// A place in the project's code that a report names.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Link {
    /// The line of the report it's on, from 0.
    row: usize,
    /// Where on that line, in characters.
    columns: std::ops::Range<usize>,
    file: PathBuf,
    /// The line of the file, from 1.
    line: u32,
}

/// The file and line that a line of the compiler's output points to, and
/// where on it that's written: `  --> src/game.rs:12:5`, or `:::` for a
/// second file.
fn location(text: &str) -> Option<(&str, u32, std::ops::Range<usize>)> {
    let start = text.trim_start();
    let place = start.strip_prefix("--> ").or_else(|| start.strip_prefix("::: "))?.trim_end();
    let mut parts = place.rsplitn(3, ':');
    let _column: u32 = parts.next()?.parse().ok()?;
    let line = parts.next()?.parse().ok()?;
    let file = parts.next().filter(|file| !file.is_empty())?;
    let from = text.len() - start.len() + "--> ".len();
    Some((file, line, from..from + place.chars().count()))
}

/// Makes `links` in `text` open with a click, underlined. Dragging over one
/// still selects.
fn add_links(text: &gtk::TextView, links: Vec<Link>, on_open: impl Fn(&Path, u32) + 'static) {
    let buffer = text.buffer();
    let tag = gtk::TextTag::builder().foreground("#3584e4").underline(gtk::pango::Underline::Single).build();
    buffer.tag_table().add(&tag);
    for link in &links {
        let at = |column: usize| buffer.iter_at_line_offset(link.row as i32, column as i32);
        if let (Some(from), Some(to)) = (at(link.columns.start), at(link.columns.end)) {
            buffer.apply_tag(&tag, &from, &to);
        }
    }
    // Weak: the text owns what calls this.
    let view = text.downgrade();
    let links = Rc::new(links);
    let link_at = move |x: f64, y: f64| {
        let view = view.upgrade()?;
        let (x, y) = view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        let at = view.iter_at_location(x, y)?;
        let (row, column) = (at.line() as usize, at.line_offset() as usize);
        links.iter().find(|link| link.row == row && link.columns.contains(&column)).cloned()
    };
    let click = gtk::GestureClick::new();
    let (at, selected) = (link_at.clone(), buffer.downgrade());
    click.connect_released(move |_, clicks, x, y| {
        let selects = selected.upgrade().is_some_and(|buffer| buffer.has_selection());
        if clicks == 1
            && !selects
            && let Some(link) = at(x, y)
        {
            on_open(&link.file, link.line);
        }
    });
    text.add_controller(click);
    let motion = gtk::EventControllerMotion::new();
    let view = text.downgrade();
    motion.connect_motion(move |_, x, y| {
        if let Some(view) = view.upgrade() {
            view.set_cursor_from_name(Some(if link_at(x, y).is_some() { "pointer" } else { "text" }));
        }
    });
    text.add_controller(motion);
}

/// How many frames a report's text must stay as it is to be laid out.
const SETTLED_FRAMES: u32 = 10;

/// How long a report may take to lay out before it stays where it is.
const LAYOUT_TIMEOUT: Duration = Duration::from_secs(10);

/// Scrolls `text` to `mark`, again each frame until the text is laid out:
/// GTK does that bit by bit, and forgets or misplaces a scroll before then.
fn scroll_once_laid_out(text: &gtk::TextView, mark: gtk::TextMark) {
    let started = Instant::now();
    let (height, settled) = (Cell::new(0.0), Cell::new(0));
    text.add_tick_callback(move |text, _| {
        if started.elapsed() > LAYOUT_TIMEOUT {
            return glib::ControlFlow::Break;
        }
        let now = text.vadjustment().map_or(0.0, |a| a.upper());
        let same = text.height() > 0 && now == height.replace(now);
        settled.set(if same { settled.get() + 1 } else { 0 });
        text.scroll_to_mark(&mark, 0.0, true, 0.0, 0.0);
        if settled.get() < SETTLED_FRAMES { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
    });
}

/// Opens a window with `report`. It isn't modal, so the code can be fixed
/// with it in view. `on_open` is called with a file and its line when a link
/// to it is clicked, and `on_again` for Play Again (or Publish Again).
pub fn show_report(
    parent: &gtk::ApplicationWindow,
    report: Report,
    on_open: impl Fn(&Path, u32) + 'static,
    on_again: impl Fn() + 'static,
) -> gtk::Window {
    let window = gtk::Window::builder()
        .title("The game didn't build")
        .transient_for(parent)
        .destroy_with_parent(true)
        .default_width(900)
        .default_height(560)
        .build();

    let text = gtk::TextView::builder()
        .editable(false)
        .accepts_tab(false)
        .cursor_visible(false)
        .monospace(true)
        .left_margin(12)
        .right_margin(12)
        .top_margin(12)
        .bottom_margin(12)
        .build();
    let buffer = text.buffer();
    buffer.set_text(&report.output);
    add_links(&text, report.links(), on_open);
    let scroller = gtk::ScrolledWindow::builder().child(&text).vexpand(true).build();
    if let Some(at) = report.first_error().and_then(|line| buffer.iter_at_line(line as i32)) {
        let mark = buffer.create_mark(None, &at, true);
        scroll_once_laid_out(&text, mark);
    }

    let again = gtk::Button::with_label(match report.purpose {
        Purpose::Play => "Play Again",
        Purpose::Publish => "Publish Again",
    });
    again.connect_clicked(move |_| on_again());
    let copy = gtk::Button::with_label("Copy All");
    copy.set_tooltip_text(Some("Copy the errors and the project's folder, for a coding agent"));
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&report.to_copy());
        button.set_label("Copied");
    });
    let close = gtk::Button::with_label("Close");
    // Weak, here and below: the window owns what would keep it.
    let win = window.downgrade();
    close.connect_clicked(move |_| {
        if let Some(win) = win.upgrade() {
            win.close();
        }
    });

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_margin_top(10);
    buttons.set_margin_bottom(10);
    buttons.set_margin_start(12);
    buttons.set_margin_end(12);
    let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    buttons.append(&copy);
    buttons.append(&spacer);
    buttons.append(&close);
    buttons.append(&again);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&scroller);
    root.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
    root.append(&buttons);
    window.set_child(Some(&root));

    let keys = gtk::EventControllerKey::new();
    let win = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk::Key::Escape {
            if let Some(win) = win.upgrade() {
                win.close();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
    // Not a button: the window opens by itself, and a Space or Enter meant
    // for the editor would press it.
    gtk::prelude::GtkWindowExt::set_focus(&window, Some(&text));
    window.present();
    window
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_says_what_compiles_and_for_how_long() {
        assert_eq!(strip_text(None, Duration::from_millis(900)), "Building the game · 0:00");
        assert_eq!(strip_text(Some("wgpu"), Duration::from_secs(754)), "Building the game · wgpu · 12:34");
    }

    fn report(output: &str) -> Report {
        let failure = BuildFailure { output: output.into(), workspace: None };
        Report::new("/home/me/my game.bs2d".into(), Purpose::Play, failure)
    }

    #[test]
    fn the_first_error_is_found_after_progress_and_warnings() {
        let code =
            "   Compiling a v0.1.0\nwarning: unused\n  | error: quoted\nerror[E0425]: no\nerror: could not";
        assert_eq!(report(code).first_error(), Some(3));
        assert_eq!(report("error: no matching package").first_error(), Some(0));
        assert_eq!(report("cargo said nothing and stopped (signal: 9).").first_error(), None);
    }

    #[test]
    fn what_is_copied_names_the_folder_and_has_every_line() {
        let copied = report("error: one\nerror: two\n").to_copy();
        assert!(copied.contains("\n/home/me/my game.bs2d\n"), "{copied}");
        assert!(copied.ends_with("$ cargo build\nerror: one\nerror: two\n"), "{copied}");
        let published = Report { purpose: Purpose::Publish, ..report("error: one") }.to_copy();
        assert!(published.ends_with("$ cargo build --release\nerror: one\n"), "{published}");
    }

    #[test]
    fn places_in_the_code_are_found_on_their_lines() {
        assert_eq!(location("  --> src/game.rs:12:5"), Some(("src/game.rs", 12, 6..22)));
        assert_eq!(location("   ::: src/a b.rs:3:1"), Some(("src/a b.rs", 3, 7..21)));
        // Columns are characters, as the text's are.
        assert_eq!(location("--> src/é.rs:1:2"), Some(("src/é.rs", 1, 4..16)));
        assert_eq!(
            location(r"  --> C:\g\src\main.rs:7:9").map(|l| (l.0, l.1)),
            Some((r"C:\g\src\main.rs", 7))
        );
        for other in
            ["error: src/game.rs:12:5", "  --> src/game.rs", "  --> :1:2", "12 |     --> x", "--> a:b:c"]
        {
            assert_eq!(location(other), None, "{other:?}");
        }
    }

    #[test]
    fn only_the_projects_own_files_are_linked() {
        let root = std::env::temp_dir().join(format!("backstage-report-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("game.bs2d");
        std::fs::create_dir_all(folder.join("src")).unwrap();
        for file in ["game.bs2d/src/main.rs", "game.bs2d/build.rs", "engine.rs"] {
            std::fs::write(root.join(file), "").unwrap();
        }
        // The workspace's own package has a file by the same name.
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src/main.rs"), "").unwrap();
        let (main, build) = (folder.join("src/main.rs"), folder.join("build.rs"));
        let links = |workspace: &Path, output: String| {
            let failure = BuildFailure { output, workspace: Some(workspace.to_owned()) };
            let links = Report::new(folder.clone(), Purpose::Play, failure).links();
            links.into_iter().map(|l| (l.row, l.file, l.line)).collect::<Vec<_>>()
        };
        let own = links(
            &folder,
            format!(
                "error: one\n --> src/main.rs:2:5\n ::: {}:9:1\n --> ../engine.rs:1:1\n --> src/gone.rs:1:1\n \
                 --> build.rs:4:1",
                root.join("engine.rs").display()
            ),
        );
        let above = links(&root, " --> src/main.rs:3:14\n --> game.bs2d/src/main.rs:6:1".into());
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(own, [(1, main.clone(), 2), (5, build, 4)]);
        assert_eq!(above, [(1, main, 6)], "the first is the workspace's own");
    }

    #[test]
    fn a_report_has_the_lines_that_are_shown() {
        // Cargo's progress goes back to the start of its line.
        let shown = report("   Building 1/9\r   Building 2/9\r\nerror[E1]: no\u{2029}after");
        assert_eq!(shown.output.lines().count(), 4);
        assert_eq!(shown.first_error(), Some(2));
    }

    #[test]
    fn missing_rust_names_what_else_a_system_needs() {
        assert!(missing_rust("windows").contains("Visual Studio Build Tools"));
        assert!(missing_rust("macos").contains("xcode-select --install"));
        assert!(missing_rust("linux").ends_with("then try again."));
    }
}
