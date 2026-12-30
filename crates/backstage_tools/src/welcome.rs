//! What the stage section shows while no project is open (EP-36): ways to
//! start, and why the startup project didn't open.

use relm4::gtk;
use relm4::gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

/// What was clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    New,
    Open,
    /// The sample that's built into the editor.
    Sample,
}

/// What the welcome screen asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    Start(Start),
    /// Open the newer build's page.
    GetNewBuild,
    /// Look for new builds, or stop.
    LookForBuilds(bool),
}

/// What it shows.
pub struct WelcomeModel {
    /// A project is open, so nothing is shown.
    pub open: bool,
    /// Why the startup project didn't open.
    pub problem: Option<String>,
    /// Says that a newer build is out.
    pub new_build: Option<String>,
    /// Whether the editor looks for new builds; `None` if it can't.
    pub looks_for_builds: Option<bool>,
}

/// The buttons, top to bottom: what each says, what it's for, and its
/// shortcut's key, if it has one.
const BUTTONS: [(Start, &str, &str, Option<&str>); 3] = [
    (Start::New, "New", "An empty project", Some("N")),
    (Start::Open, "Open…", "A project folder on this computer", Some("O")),
    (Start::Sample, "Open Sample", "A bouncing ball to look around in and change", None),
];

const CLASS: &str = "backstage-welcome";

/// Whether `widget` is in the welcome screen, whose buttons need Enter and
/// the arrow keys themselves.
pub fn holds(widget: &gtk::Widget) -> bool {
    std::iter::successors(Some(widget.clone()), |w| w.parent()).any(|w| w.has_css_class(CLASS))
}

/// Covers the stage section.
pub struct Welcome {
    root: gtk::Box,
    problem: gtk::Label,
    new_build: gtk::Button,
    looks: gtk::CheckButton,
    /// The box is being set, not clicked.
    syncing: Rc<Cell<bool>>,
    buttons: Vec<(Start, gtk::Button)>,
}

impl Welcome {
    /// `on_ask` is called for what's clicked. `shortcut` spells out
    /// a key's shortcut.
    pub fn new(on_ask: impl Fn(Ask) + Clone + 'static, shortcut: impl Fn(&str) -> String) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class(CLASS);

        let middle = gtk::Box::new(gtk::Orientation::Vertical, 8);
        middle.set_halign(gtk::Align::Center);
        middle.set_valign(gtk::Align::Center);
        middle.set_vexpand(true);

        let title = gtk::Label::new(Some("Backstage2D"));
        title.add_css_class("title-1");
        middle.append(&title);
        let version = gtk::Label::new(Some(concat!("Version ", env!("CARGO_PKG_VERSION"))));
        version.add_css_class("dim-label");
        version.set_margin_bottom(8);
        middle.append(&version);

        let problem = gtk::Label::new(None);
        problem.add_css_class("error");
        problem.set_justify(gtk::Justification::Center);
        problem.set_wrap(true);
        problem.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        problem.set_max_width_chars(56);
        problem.set_selectable(true);
        // Selectable text takes the focus otherwise, and selects itself.
        problem.set_focusable(false);
        problem.set_margin_bottom(8);
        problem.set_visible(false);
        middle.append(&problem);

        let mut buttons = Vec::new();
        for (start, name, about, key) in BUTTONS {
            let button = gtk::Button::new();
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 24);
            let words = gtk::Box::new(gtk::Orientation::Vertical, 2);
            words.set_hexpand(true);
            for (text, class) in [(name, "heading"), (about, "dim-label")] {
                let label = gtk::Label::new(Some(text));
                label.add_css_class(class);
                label.set_halign(gtk::Align::Start);
                words.append(&label);
            }
            row.append(&words);
            if let Some(key) = key {
                let label = gtk::Label::new(Some(&shortcut(key)));
                label.add_css_class("dim-label");
                row.append(&label);
            }
            button.set_child(Some(&row));
            button.update_property(&[gtk::accessible::Property::Label(name)]);
            let ask = on_ask.clone();
            button.connect_clicked(move |_| ask(Ask::Start(start)));
            middle.append(&button);
            buttons.push((start, button));
        }
        let new_build = gtk::Button::new();
        new_build.add_css_class("suggested-action");
        new_build.set_tooltip_text(Some("Open its page in your browser"));
        new_build.set_margin_top(8);
        let ask = on_ask.clone();
        new_build.connect_clicked(move |_| ask(Ask::GetNewBuild));
        middle.append(&new_build);

        let looks = gtk::CheckButton::with_label("Look for new builds once a day");
        looks.set_tooltip_text(Some(
            "Asks backstage2d.org for the newest version. Sends nothing about you or your projects, \
             and installs nothing.",
        ));
        looks.set_halign(gtk::Align::Center);
        looks.set_margin_top(8);
        let syncing = Rc::new(Cell::new(false));
        let quiet = syncing.clone();
        looks.connect_toggled(move |looks| {
            if !quiet.get() {
                on_ask(Ask::LookForBuilds(looks.is_active()));
            }
        });
        middle.append(&looks);

        root.append(&middle);
        Self { root, problem, new_build, looks, syncing, buttons }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// The button that asks for `start`.
    pub fn button(&self, start: Start) -> Option<&gtk::Button> {
        self.buttons.iter().find(|(s, _)| *s == start).map(|(_, button)| button)
    }

    /// Shows what `model` says. When it appears, New is first in line for
    /// the keys.
    pub fn show(&self, model: &WelcomeModel) {
        let appears = !model.open && !self.root.is_mapped();
        self.root.set_visible(!model.open);
        if appears && let Some(new) = self.button(Start::New) {
            new.grab_focus();
        }
        self.problem.set_label(model.problem.as_deref().unwrap_or_default());
        self.problem.set_visible(model.problem.is_some());
        self.new_build.set_label(model.new_build.as_deref().unwrap_or_default());
        self.new_build.set_visible(model.new_build.is_some());
        self.syncing.set(true);
        self.looks.set_active(model.looks_for_builds == Some(true));
        self.syncing.set(false);
        self.looks.set_visible(model.looks_for_builds.is_some());
    }
}
