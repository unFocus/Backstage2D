//! What Play shows of a build of game code (PB-14, EP-34): a strip over the
//! stage while it runs, a window with everything cargo said when it fails,
//! and what to do when there's no Rust to build with.

use relm4::gtk;
use relm4::gtk::prelude::*;
use relm4::gtk::{gdk, glib};
use std::cell::Cell;
use std::path::PathBuf;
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
}

impl Report {
    /// The line of the first error, from 0: the later ones, and cargo's
    /// summary, often follow from it.
    fn first_error(&self) -> Option<usize> {
        self.output.lines().position(|line| line.starts_with("error:") || line.starts_with("error["))
    }

    /// What Copy All copies: enough for a coding agent to start from.
    fn to_copy(&self) -> String {
        format!(
            "The game code of the Backstage2D project in this folder doesn't build:\n{}\n\n$ cargo build\n{}\n",
            self.folder.display(),
            self.output.trim_end()
        )
    }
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
/// with it in view. `on_again` is called for Play Again.
pub fn show_report(
    parent: &gtk::ApplicationWindow,
    report: Report,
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
    let scroller = gtk::ScrolledWindow::builder().child(&text).vexpand(true).build();
    if let Some(at) = report.first_error().and_then(|line| buffer.iter_at_line(line as i32)) {
        let mark = buffer.create_mark(None, &at, true);
        scroll_once_laid_out(&text, mark);
    }

    let copy = gtk::Button::with_label("Copy All");
    copy.set_tooltip_text(Some("Copy the errors and the project's folder, for a coding agent"));
    copy.connect_clicked(move |button| {
        button.clipboard().set_text(&report.to_copy());
        button.set_label("Copied");
    });
    let again = gtk::Button::with_label("Play Again");
    again.connect_clicked(move |_| on_again());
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
        Report { folder: "/home/me/my game.bs2d".into(), output: output.into() }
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
    }

    #[test]
    fn missing_rust_names_what_else_a_system_needs() {
        assert!(missing_rust("windows").contains("Visual Studio Build Tools"));
        assert!(missing_rust("macos").contains("xcode-select --install"));
        assert!(missing_rust("linux").ends_with("then try again."));
    }
}
