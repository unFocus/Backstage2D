//! What the stage section shows while no project is open (EP-36): ways to
//! start, and why the startup project didn't open.

use relm4::gtk;
use relm4::gtk::prelude::*;

/// What was clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Start {
    New,
    Open,
    /// The sample that's built into the editor.
    Sample,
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
    buttons: Vec<(Start, gtk::Button)>,
}

impl Welcome {
    /// `on_start` is called when a button is clicked. `shortcut` spells out
    /// a key's shortcut.
    pub fn new(on_start: impl Fn(Start) + Clone + 'static, shortcut: impl Fn(&str) -> String) -> Self {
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
            let on_start = on_start.clone();
            button.connect_clicked(move |_| on_start(start));
            middle.append(&button);
            buttons.push((start, button));
        }
        root.append(&middle);
        Self { root, problem, buttons }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    /// The button that asks for `start`.
    pub fn button(&self, start: Start) -> Option<&gtk::Button> {
        self.buttons.iter().find(|(s, _)| *s == start).map(|(_, button)| button)
    }

    /// Shows it unless a project is `open`, New first in line for the keys, with `problem`, if there is one.
    pub fn show(&self, open: bool, problem: Option<&str>) {
        let appears = !open && !self.root.is_mapped();
        self.root.set_visible(!open);
        if appears && let Some(new) = self.button(Start::New) {
            new.grab_focus();
        }
        self.problem.set_label(problem.unwrap_or_default());
        self.problem.set_visible(problem.is_some());
    }
}
