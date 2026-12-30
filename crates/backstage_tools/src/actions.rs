//! Input actions in the Library and Properties: each is a name that game code
//! and scene transitions listen for, and the keys and pointer buttons that
//! set it off. A key is picked by pressing it, or from a list.

use crate::properties::{ShownEntry, commit_on_leave, key_label, spare_name};
use backstage_core::graph::Trigger;
use backstage_core::input::{Binding, Key, PointerButton};
use backstage_core::{Project, StateId};
use backstage_edit::{Command, Entry};
use gtk::prelude::*;
use gtk::{gdk, glib};
use std::cell::RefCell;
use std::rc::Rc;

/// What Properties shows of an action.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionView {
    pub name: String,
    pub bindings: Vec<Binding>,
    /// The scene transitions that listen to it, as "Title to Play".
    pub transitions: Vec<String>,
}

impl ActionView {
    pub fn build(project: &Project, name: &str) -> Option<Self> {
        let bindings = project.actions.get(name)?.clone();
        Some(Self { name: name.to_owned(), bindings, transitions: transitions(project, name) })
    }

    pub fn note(&self) -> String {
        let code = format!("Game code finds it by its name, as in cx.pressed({:?}).", self.name);
        match &self.transitions[..] {
            [] => code,
            [one] => format!("Starts the transition from {one}. {code}"),
            many => format!("Starts {} scene transitions. {code}", many.len()),
        }
    }
}

/// The scene transitions that listen to action `name`, as "Title to Play".
fn transitions(project: &Project, name: &str) -> Vec<String> {
    let director = &project.director;
    let scene = |id: StateId| director.states.get(&id).map_or("?", |s| s.name.as_str());
    let listens = director.transitions.iter().filter(|t| matches!(&t.on, Trigger::Action(a) if a == name));
    listens.map(|t| format!("{} to {}", t.from.map_or("any scene", scene), scene(t.to))).collect()
}

/// A change to an action.
#[derive(Debug, Clone, PartialEq)]
pub enum ActionEdit {
    Name(String),
    Add(Binding),
    Remove(Binding),
}

/// Adds an action that nothing sets off yet, and gives its name.
pub fn add_action(project: &Project) -> (String, Entry) {
    let name = spare_name("action", |name| project.actions.contains_key(name));
    let entry = Entry::Do(Command::SetAction { name: name.clone(), bindings: Some(vec![]) });
    (name, entry)
}

/// Changes action `name`. `Ok(None)` if nothing would change, and an error to
/// show if it can't.
pub fn action_edit(project: &Project, name: &str, edit: ActionEdit) -> Result<Option<Entry>, String> {
    let Some(old) = project.actions.get(name) else { return Ok(None) };
    let mut bindings = old.clone();
    match edit {
        ActionEdit::Name(to) => {
            // Not even its spaces change unless it's edited.
            if to == name || to.trim() == name {
                return Ok(None);
            }
            let to = to.trim();
            if to.is_empty() {
                return Err("An action needs a name".into());
            }
            if project.actions.contains_key(to) {
                return Err(format!("There's already an action named “{to}”"));
            }
            return Ok(Some(Entry::Do(Command::RenameAction { name: name.to_owned(), to: to.to_owned() })));
        }
        ActionEdit::Add(binding) if bindings.contains(&binding) => return Ok(None),
        ActionEdit::Add(binding) => bindings.push(binding),
        ActionEdit::Remove(binding) => bindings.retain(|b| *b != binding),
    }
    let changed = bindings != *old;
    Ok(changed.then(|| Entry::Do(Command::SetAction { name: name.to_owned(), bindings: Some(bindings) })))
}

/// Removes action `name`, or explains why it can't.
pub fn remove_action(project: &Project, name: &str) -> Result<Entry, String> {
    if !project.actions.contains_key(name) {
        return Err("That action is gone".into());
    }
    match &transitions(project, name)[..] {
        [] => Ok(Entry::Do(Command::SetAction { name: name.to_owned(), bindings: None })),
        [one] => Err(format!("“{name}” starts the scene transition from {one}")),
        many => Err(format!("“{name}” starts {} scene transitions", many.len())),
    }
}

/// What the Library says of an action: what sets it off.
pub fn detail(bindings: &[Binding]) -> String {
    match bindings {
        [] => "No keys".to_owned(),
        _ => bindings.iter().map(|b| binding_name(*b)).collect::<Vec<_>>().join(", "),
    }
}

/// A binding as the editor shows it. Letters and digits are where they are on
/// a US keyboard, whatever they type on another.
pub fn binding_name(binding: Binding) -> String {
    let key = match binding {
        Binding::Pointer(PointerButton::Primary) => return "Click or touch".into(),
        Binding::Pointer(PointerButton::Secondary) => return "Right click".into(),
        Binding::Pointer(PointerButton::Middle) => return "Middle click".into(),
        Binding::Key(key) => key,
    };
    match key {
        Key::ShiftLeft => "Left Shift",
        Key::ShiftRight => "Right Shift",
        Key::ControlLeft => "Left Ctrl",
        Key::ControlRight => "Right Ctrl",
        Key::AltLeft => "Left Alt",
        Key::AltRight => "Right Alt",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::ArrowLeft => "Left",
        Key::ArrowRight => "Right",
        other => other.name().trim_start_matches("Key").trim_start_matches("Digit"),
    }
    .into()
}

/// Everything an action can listen to, the pointer first.
fn all_bindings() -> impl Iterator<Item = Binding> {
    let buttons = [PointerButton::Primary, PointerButton::Secondary, PointerButton::Middle];
    buttons.into_iter().map(Binding::Pointer).chain(Key::ALL.iter().copied().map(Binding::Key))
}

/// The key at `code`, GTK's number for a physical key on this system.
fn pressed_key(code: u32) -> Option<Key> {
    let of = |keys: &[(Key, u32)]| keys.iter().find(|(_, c)| *c == code).map(|(key, _)| *key);
    if cfg!(target_os = "macos") {
        of(&MAC_CODES)
    } else if cfg!(target_os = "windows") {
        // Which of a pair it is isn't always told apart.
        of(&WINDOWS_CODES).or(match code {
            0x10 => Some(Key::ShiftLeft),
            0x11 => Some(Key::ControlLeft),
            0x12 => Some(Key::AltLeft),
            _ => None,
        })
    } else {
        // Wayland's are the kernel's, moved by 8.
        code.checked_sub(8).and_then(|code| LINUX_CODES.iter().find(|(_, c)| *c == code)).map(|(key, _)| *key)
    }
}

/// `linux/input-event-codes.h`.
#[rustfmt::skip]
const LINUX_CODES: [(Key, u32); 63] = {
    use Key::*;
    [
        (KeyA, 30), (KeyB, 48), (KeyC, 46), (KeyD, 32), (KeyE, 18), (KeyF, 33), (KeyG, 34), (KeyH, 35),
        (KeyI, 23), (KeyJ, 36), (KeyK, 37), (KeyL, 38), (KeyM, 50), (KeyN, 49), (KeyO, 24), (KeyP, 25),
        (KeyQ, 16), (KeyR, 19), (KeyS, 31), (KeyT, 20), (KeyU, 22), (KeyV, 47), (KeyW, 17), (KeyX, 45),
        (KeyY, 21), (KeyZ, 44),
        (Digit0, 11), (Digit1, 2), (Digit2, 3), (Digit3, 4), (Digit4, 5), (Digit5, 6), (Digit6, 7),
        (Digit7, 8), (Digit8, 9), (Digit9, 10),
        (ArrowUp, 103), (ArrowDown, 108), (ArrowLeft, 105), (ArrowRight, 106),
        (Space, 57), (Enter, 28), (Escape, 1), (Tab, 15), (Backspace, 14),
        (ShiftLeft, 42), (ShiftRight, 54), (ControlLeft, 29), (ControlRight, 97), (AltLeft, 56),
        (AltRight, 100),
        (F1, 59), (F2, 60), (F3, 61), (F4, 62), (F5, 63), (F6, 64), (F7, 65), (F8, 66), (F9, 67), (F10, 68),
        (F11, 87), (F12, 88),
    ]
};

/// The `kVK_` codes of Carbon's `Events.h`.
#[rustfmt::skip]
const MAC_CODES: [(Key, u32); 63] = {
    use Key::*;
    [
        (KeyA, 0x00), (KeyB, 0x0b), (KeyC, 0x08), (KeyD, 0x02), (KeyE, 0x0e), (KeyF, 0x03), (KeyG, 0x05),
        (KeyH, 0x04), (KeyI, 0x22), (KeyJ, 0x26), (KeyK, 0x28), (KeyL, 0x25), (KeyM, 0x2e), (KeyN, 0x2d),
        (KeyO, 0x1f), (KeyP, 0x23), (KeyQ, 0x0c), (KeyR, 0x0f), (KeyS, 0x01), (KeyT, 0x11), (KeyU, 0x20),
        (KeyV, 0x09), (KeyW, 0x0d), (KeyX, 0x07), (KeyY, 0x10), (KeyZ, 0x06),
        (Digit0, 0x1d), (Digit1, 0x12), (Digit2, 0x13), (Digit3, 0x14), (Digit4, 0x15), (Digit5, 0x17),
        (Digit6, 0x16), (Digit7, 0x1a), (Digit8, 0x1c), (Digit9, 0x19),
        (ArrowUp, 0x7e), (ArrowDown, 0x7d), (ArrowLeft, 0x7b), (ArrowRight, 0x7c),
        (Space, 0x31), (Enter, 0x24), (Escape, 0x35), (Tab, 0x30), (Backspace, 0x33),
        (ShiftLeft, 0x38), (ShiftRight, 0x3c), (ControlLeft, 0x3b), (ControlRight, 0x3e), (AltLeft, 0x3a),
        (AltRight, 0x3d),
        (F1, 0x7a), (F2, 0x78), (F3, 0x63), (F4, 0x76), (F5, 0x60), (F6, 0x61), (F7, 0x62), (F8, 0x64),
        (F9, 0x65), (F10, 0x6d), (F11, 0x67), (F12, 0x6f),
    ]
};

/// Windows' virtual-key codes, which is what GTK reports there. They follow
/// the layout, so a letter is where it is on a US keyboard only with one.
#[rustfmt::skip]
const WINDOWS_CODES: [(Key, u32); 63] = {
    use Key::*;
    [
        (KeyA, 0x41), (KeyB, 0x42), (KeyC, 0x43), (KeyD, 0x44), (KeyE, 0x45), (KeyF, 0x46), (KeyG, 0x47),
        (KeyH, 0x48), (KeyI, 0x49), (KeyJ, 0x4a), (KeyK, 0x4b), (KeyL, 0x4c), (KeyM, 0x4d), (KeyN, 0x4e),
        (KeyO, 0x4f), (KeyP, 0x50), (KeyQ, 0x51), (KeyR, 0x52), (KeyS, 0x53), (KeyT, 0x54), (KeyU, 0x55),
        (KeyV, 0x56), (KeyW, 0x57), (KeyX, 0x58), (KeyY, 0x59), (KeyZ, 0x5a),
        (Digit0, 0x30), (Digit1, 0x31), (Digit2, 0x32), (Digit3, 0x33), (Digit4, 0x34), (Digit5, 0x35),
        (Digit6, 0x36), (Digit7, 0x37), (Digit8, 0x38), (Digit9, 0x39),
        (ArrowUp, 0x26), (ArrowDown, 0x28), (ArrowLeft, 0x25), (ArrowRight, 0x27),
        (Space, 0x20), (Enter, 0x0d), (Escape, 0x1b), (Tab, 0x09), (Backspace, 0x08),
        (ShiftLeft, 0xa0), (ShiftRight, 0xa1), (ControlLeft, 0xa2), (ControlRight, 0xa3), (AltLeft, 0xa4),
        (AltRight, 0xa5),
        (F1, 0x70), (F2, 0x71), (F3, 0x72), (F4, 0x73), (F5, 0x74), (F6, 0x75), (F7, 0x76), (F8, 0x77),
        (F9, 0x78), (F10, 0x79), (F11, 0x7a), (F12, 0x7b),
    ]
};

/// Properties' page for an action.
pub(crate) struct ActionPage {
    pub(crate) grid: gtk::Grid,
    name: ShownEntry,
    bindings: gtk::Box,
    /// What `bindings` lists.
    listed: RefCell<Option<Vec<Binding>>>,
    note: gtk::Label,
    edit: Rc<dyn Fn(ActionEdit)>,
}

impl ActionPage {
    /// Fills `grid`. `edit` is called for each change asked for.
    pub(crate) fn new(grid: gtk::Grid, edit: impl Fn(ActionEdit) + 'static) -> Self {
        let edit: Rc<dyn Fn(ActionEdit)> = Rc::new(edit);
        let name = gtk::Entry::new();
        name.set_hexpand(true);
        let (e, f) = (name.clone(), edit.clone());
        commit_on_leave(&name, move || f(ActionEdit::Name(e.text().to_string())));

        let bindings = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let press = gtk::MenuButton::builder().label("Press a Key…").build();
        press.set_tooltip_text(Some("Then press the key this action listens to"));
        press.set_popover(Some(&key_catcher(edit.clone())));
        let pick = gtk::MenuButton::builder().label("Choose…").build();
        pick.set_tooltip_text(Some("Choose a key, a mouse button, or touch from a list"));
        pick.set_popover(Some(&binding_list(edit.clone())));
        let add = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        add.append(&press);
        add.append(&pick);
        let note = gtk::Label::new(None);
        note.set_xalign(0.0);
        note.set_wrap(true);
        note.add_css_class("dim-label");
        let rows: [(&str, &gtk::Widget); 4] = [
            ("Action", name.upcast_ref()),
            ("Keys", bindings.upcast_ref()),
            ("Add", add.upcast_ref()),
            ("", note.upcast_ref()),
        ];
        for (row, (key, widget)) in rows.into_iter().enumerate() {
            grid.attach(&key_label(key), 0, row as i32, 1, 1);
            grid.attach(widget, 1, row as i32, 1, 1);
        }
        Self { grid, name: name.into(), bindings, listed: RefCell::default(), note, edit }
    }

    pub(crate) fn show(&self, view: &ActionView) {
        self.name.show(&view.name, &view.name);
        self.note.set_label(&view.note());
        if self.listed.borrow().as_ref() == Some(&view.bindings) {
            return;
        }
        *self.listed.borrow_mut() = Some(view.bindings.clone());
        while let Some(child) = self.bindings.first_child() {
            self.bindings.remove(&child);
        }
        if view.bindings.is_empty() {
            let none = gtk::Label::new(Some("None yet"));
            none.set_xalign(0.0);
            none.add_css_class("dim-label");
            self.bindings.append(&none);
        }
        for &binding in &view.bindings {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let label = gtk::Label::new(Some(&binding_name(binding)));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            let remove = gtk::Button::from_icon_name("list-remove-symbolic");
            remove.add_css_class("flat");
            remove.set_tooltip_text(Some(&format!("Stop listening to {}", binding_name(binding))));
            let edit = self.edit.clone();
            remove.connect_clicked(move |_| edit(ActionEdit::Remove(binding)));
            row.append(&label);
            row.append(&remove);
            self.bindings.append(&row);
        }
    }
}

/// A popover that adds the next key pressed. While it's open the window's
/// shortcuts leave the keys to it.
fn key_catcher(edit: Rc<dyn Fn(ActionEdit)>) -> gtk::Popover {
    let says = gtk::Label::new(None);
    // What has the focus gets the keys.
    says.set_focusable(true);
    let popover = gtk::Popover::new();
    popover.set_child(Some(&says));
    let label = says.clone();
    popover.connect_show(move |_| {
        label.set_label("Press a key, or click elsewhere to cancel");
        label.grab_focus();
    });
    let keys = gtk::EventControllerKey::new();
    // Before the popover itself, which closes on Escape: that's a key too.
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let shown = popover.downgrade();
    keys.connect_key_pressed(move |_, _: gdk::Key, code, _| {
        match pressed_key(code) {
            Some(key) => {
                if let Some(popover) = shown.upgrade() {
                    popover.popdown();
                }
                edit(ActionEdit::Add(Binding::Key(key)));
            }
            None => says.set_label("Games can't use that key. Press another"),
        }
        glib::Propagation::Stop
    });
    popover.add_controller(keys);
    popover
}

/// A popover listing everything an action can listen to.
fn binding_list(edit: Rc<dyn Fn(ActionEdit)>) -> gtk::Popover {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let popover = gtk::Popover::new();
    for binding in all_bindings() {
        let label = gtk::Label::new(Some(&binding_name(binding)));
        label.set_xalign(0.0);
        let button = gtk::Button::builder().child(&label).build();
        button.add_css_class("flat");
        let (edit, shown) = (edit.clone(), popover.downgrade());
        button.connect_clicked(move |_| {
            if let Some(popover) = shown.upgrade() {
                popover.popdown();
            }
            edit(ActionEdit::Add(binding));
        });
        list.append(&button);
    }
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
    scroller.set_propagate_natural_width(true);
    scroller.set_propagate_natural_height(true);
    scroller.set_max_content_height(320);
    scroller.set_child(Some(&list));
    popover.set_child(Some(&scroller));
    popover
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::graph::Transition;
    use backstage_core::sample;
    use std::collections::BTreeSet;

    const SPACE: Binding = Binding::Key(Key::Space);

    fn apply(project: &Project, entry: Entry) -> Project {
        let Entry::Do(command) = entry else { panic!("{entry:?}") };
        let mut edited = project.clone();
        let undo = command.apply(&mut edited).unwrap();
        let mut back = edited.clone();
        undo.apply(&mut back).unwrap();
        assert_eq!(back, *project, "undone exactly");
        edited
    }

    fn edited(project: &Project, name: &str, edit: ActionEdit) -> Project {
        apply(project, action_edit(project, name, edit).unwrap().unwrap())
    }

    #[test]
    fn an_action_is_made_named_and_given_keys() {
        let p = sample::bounce();
        let (name, entry) = add_action(&p);
        let p = apply(&p, entry);
        assert_eq!(name, "action");
        assert_eq!(add_action(&p).0, "action 2");
        let p = edited(&p, "action", ActionEdit::Name(" launch ".into()));
        let p = edited(&p, "launch", ActionEdit::Add(SPACE));
        let click = Binding::Pointer(PointerButton::Primary);
        let p = edited(&p, "launch", ActionEdit::Add(click));
        assert_eq!(p.actions["launch"], [SPACE, click]);
        assert_eq!(detail(&p.actions["launch"]), "Space, Click or touch");
        assert_eq!(action_edit(&p, "launch", ActionEdit::Add(SPACE)), Ok(None), "it has it");
        let p = edited(&p, "launch", ActionEdit::Remove(SPACE));
        assert_eq!(p.actions["launch"], [click]);
        assert_eq!(action_edit(&p, "launch", ActionEdit::Remove(SPACE)), Ok(None));
        assert_eq!(action_edit(&p, "gone", ActionEdit::Add(SPACE)), Ok(None));
    }

    #[test]
    fn names_that_change_nothing_or_are_taken() {
        let mut p = sample::bounce();
        p.actions.insert("left".into(), vec![]);
        p.actions.insert("right".into(), vec![]);
        for name in ["left", " left "] {
            assert_eq!(action_edit(&p, "left", ActionEdit::Name(name.into())), Ok(None), "{name:?}");
        }
        for blank in ["", "  "] {
            assert!(action_edit(&p, "left", ActionEdit::Name(blank.into())).is_err());
        }
        let taken = action_edit(&p, "left", ActionEdit::Name("right".into()));
        assert_eq!(taken, Err("There's already an action named “right”".into()));
    }

    #[test]
    fn an_action_a_transition_listens_to_stays() {
        let mut p = sample::bounce();
        p.actions.insert("start".into(), vec![SPACE]);
        assert!(remove_action(&p, "start").is_ok());
        let home = p.director.start;
        p.director.transitions =
            vec![Transition { from: None, to: home, on: Trigger::Action("start".into()) }];
        let why = remove_action(&p, "start").unwrap_err();
        let scene = &p.director.states[&home].name;
        assert_eq!(why, format!("“start” starts the scene transition from any scene to {scene}"));
        let view = ActionView::build(&p, "start").unwrap();
        assert!(view.note().contains(scene.as_str()) && view.note().contains("cx.pressed(\"start\")"));
        assert_eq!(ActionView::build(&p, "stop"), None);
        assert!(remove_action(&p, "stop").is_err());
    }

    #[test]
    fn every_key_can_be_pressed_and_chosen() {
        for codes in [LINUX_CODES, MAC_CODES, WINDOWS_CODES] {
            let keys: BTreeSet<Key> = codes.iter().map(|(key, _)| *key).collect();
            assert_eq!(keys, Key::ALL.iter().copied().collect(), "each key once");
            let numbers: BTreeSet<u32> = codes.iter().map(|(_, code)| *code).collect();
            assert_eq!(numbers.len(), codes.len(), "and each number");
        }
        let names: BTreeSet<String> = all_bindings().map(binding_name).collect();
        assert_eq!(names.len(), Key::ALL.len() + 3, "names tell them apart");
        assert_eq!(binding_name(Binding::Key(Key::KeyA)), "A");
        assert_eq!(binding_name(Binding::Key(Key::Digit7)), "7");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn gtks_numbers_are_the_kernels_moved_by_8() {
        assert_eq!(pressed_key(38), Some(Key::KeyA));
        assert_eq!(pressed_key(65), Some(Key::Space));
        assert_eq!(pressed_key(9), Some(Key::Escape));
        assert_eq!(pressed_key(3), None);
        assert_eq!(pressed_key(118), None, "Insert");
    }
}
