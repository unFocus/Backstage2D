//! Clocks in the Library and Properties: a name, a speed, and the clock it
//! runs on. Instances and sounds run on one, so that game code can slow or
//! stop some things and not others.

use crate::properties::{
    ShownEntry, commit_on_leave, key_label, moved, show_choices, show_number, spare_name, spin,
};
use backstage_core::project::ClockDef;
use backstage_core::{ClockId, NodeKind, Project, Rate};
use backstage_edit::{Command, Entry};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Decimals the speed shows.
const SPEED_DIGITS: u32 = 3;

/// What Properties shows of a clock.
#[derive(Debug, Clone, PartialEq)]
pub struct ClockView {
    pub id: ClockId,
    pub clock: ClockDef,
    /// The clocks it can run on, by name: not itself, nor one that runs on it.
    pub parents: Vec<(ClockId, String)>,
    pub users: Users,
}

/// How much runs on a clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Users {
    pub instances: usize,
    pub sounds: usize,
    pub clocks: usize,
}

impl Users {
    fn of(project: &Project, id: ClockId) -> Self {
        let nodes = project.compositions.values().flat_map(|c| c.nodes.values());
        Self {
            instances: nodes
                .filter(|n| matches!(&n.kind, NodeKind::Instance(i) if i.clock == Some(id)))
                .count(),
            sounds: project.sounds.values().filter(|s| s.clock == Some(id)).count(),
            clocks: project.clocks.values().filter(|c| c.parent == Some(id)).count(),
        }
    }

    /// "2 instances and 1 sound"; `None` for nothing.
    pub fn text(self) -> Option<String> {
        let count = |n: usize, what: &str| match n {
            0 => None,
            1 => Some(format!("1 {what}")),
            n => Some(format!("{n} {what}s")),
        };
        let mut parts: Vec<String> =
            [count(self.instances, "instance"), count(self.sounds, "sound"), count(self.clocks, "clock")]
                .into_iter()
                .flatten()
                .collect();
        let last = parts.pop()?;
        Some(if parts.is_empty() { last } else { format!("{} and {last}", parts.join(", ")) })
    }

    fn is_one(self) -> bool {
        self.instances + self.sounds + self.clocks == 1
    }
}

/// The project's clocks by name.
pub fn by_name(project: &Project) -> Vec<(ClockId, String)> {
    let mut clocks: Vec<_> = project.clocks.iter().map(|(&id, c)| (id, c.name.clone())).collect();
    clocks.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
    clocks
}

/// Whether `clock` is `other` or runs on it, however far down.
fn runs_on(project: &Project, clock: ClockId, other: ClockId) -> bool {
    std::iter::successors(Some(clock), |c| project.clocks.get(c)?.parent)
        .take(project.clocks.len() + 1)
        .any(|c| c == other)
}

impl ClockView {
    pub fn build(project: &Project, id: ClockId) -> Option<Self> {
        let clock = project.clocks.get(&id)?.clone();
        let mut parents = by_name(project);
        parents.retain(|&(other, _)| !runs_on(project, other, id));
        Some(Self { id, clock, parents, users: Users::of(project, id) })
    }

    /// The entries of the "Runs on" dropdown.
    fn choices(&self) -> Vec<String> {
        let clocks = self.parents.iter().map(|(_, name)| name.clone());
        std::iter::once("Real time".to_owned()).chain(clocks).collect()
    }

    fn choice(&self) -> u32 {
        let parent = self.clock.parent;
        let at = parent.and_then(|id| self.parents.iter().position(|(other, _)| *other == id));
        at.map_or(0, |i| i as u32 + 1)
    }

    pub fn note(&self) -> String {
        let used = match self.users.text() {
            Some(users) => format!("{users} {} on it.", if self.users.is_one() { "runs" } else { "run" }),
            None => "Nothing runs on it yet: choose it as an instance's clock.".to_owned(),
        };
        format!("{used} Game code finds it by its name, as in cx.pause_clock({:?}).", self.clock.name)
    }
}

/// One of a clock's fields, as its widget shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum ClockField {
    Name(String),
    Speed(f64),
    RunsOn(Option<ClockId>),
}

/// Adds a clock with ID `id` (the caller picks it) that runs as real time
/// does.
pub fn add_clock(project: &Project, id: ClockId) -> Entry {
    let name = spare_name("clock", |name| project.clocks.values().any(|c| c.name == name));
    Entry::Do(Command::SetClock { id, clock: Some(ClockDef::new(name)) })
}

/// Changes one of clock `id`'s fields. `Ok(None)` if nothing would change,
/// and an error to show if it can't.
pub fn clock_edit(project: &Project, id: ClockId, field: ClockField) -> Result<Option<Entry>, String> {
    let Some(old) = project.clocks.get(&id) else { return Ok(None) };
    let mut clock = old.clone();
    match field {
        ClockField::Name(name) => {
            // Not even its spaces change unless it's edited.
            if name == clock.name {
                return Ok(None);
            }
            let name = name.trim();
            if name.is_empty() {
                return Err("A clock needs a name".into());
            }
            if project.clocks.iter().any(|(&other, c)| other != id && c.name == name) {
                return Err(format!("There's already a clock named “{name}”"));
            }
            clock.name = name.to_owned();
        }
        // A third stays exactly that until another number is typed.
        ClockField::Speed(speed) if !moved(old.rate.as_f64() as f32, speed, SPEED_DIGITS) => {}
        ClockField::Speed(speed) => {
            let thousandths = (speed * 1000.0).round() as i64;
            clock.rate = Rate::new(thousandths, 1000).ok_or("A clock can't run at that speed")?;
        }
        ClockField::RunsOn(parent) => {
            if parent.is_some_and(|p| runs_on(project, p, id)) {
                return Err("A clock can't run on itself".into());
            }
            clock.parent = parent.filter(|p| project.clocks.contains_key(p));
        }
    }
    Ok((clock != *old).then_some(Entry::Do(Command::SetClock { id, clock: Some(clock) })))
}

/// Removes clock `id`, or explains why it can't.
pub fn remove_clock(project: &Project, id: ClockId) -> Result<Entry, String> {
    let clock = project.clocks.get(&id).ok_or("That clock is gone")?;
    let users = Users::of(project, id);
    match users.text() {
        None => Ok(Entry::Do(Command::SetClock { id, clock: None })),
        Some(what) => Err(format!(
            "{what} {} on “{}”: choose another clock first",
            if users.is_one() { "runs" } else { "run" },
            clock.name
        )),
    }
}

/// What the Library says of a clock: "Real time", "×0.5", "×0.5 of play".
pub fn detail(project: &Project, clock: &ClockDef) -> String {
    let speed = format!("×{}", (clock.rate.as_f64() * 1000.0).round() / 1000.0);
    let parent = clock.parent.and_then(|id| project.clocks.get(&id)).map(|c| c.name.as_str());
    match (clock.rate == Rate::ONE, parent) {
        (true, None) => "Real time".into(),
        (true, Some(parent)) => format!("On {parent}"),
        (false, None) => speed,
        (false, Some(parent)) => format!("{speed} of {parent}"),
    }
}

/// Properties' page for a clock.
pub(crate) struct ClockPage {
    pub(crate) grid: gtk::Grid,
    name: ShownEntry,
    speed: gtk::SpinButton,
    choices: gtk::StringList,
    runs_on: gtk::DropDown,
    /// The clocks `runs_on` lists after real time.
    parents: Rc<RefCell<Vec<ClockId>>>,
    note: gtk::Label,
}

impl ClockPage {
    /// Fills `grid`. `edit` is called for each change asked for, none of them
    /// while `quiet`.
    pub(crate) fn new(
        grid: gtk::Grid,
        quiet: &Rc<Cell<bool>>,
        edit: impl Fn(ClockField) + Clone + 'static,
    ) -> Self {
        let name = gtk::Entry::new();
        name.set_hexpand(true);
        let (e, f) = (name.clone(), edit.clone());
        commit_on_leave(&name, move || f(ClockField::Name(e.text().to_string())));
        let speed = spin(0.0, 100.0, 0.1, SPEED_DIGITS);
        speed.set_tooltip_text(Some("1 is as fast as the clock it runs on, 0.5 half as fast, 0 stopped"));
        let (q, f) = (quiet.clone(), edit.clone());
        speed.connect_value_changed(move |w| {
            if !q.get() {
                f(ClockField::Speed(w.value()));
            }
        });
        let choices = gtk::StringList::new(&[]);
        let runs_on = gtk::DropDown::new(Some(choices.clone()), None::<gtk::Expression>);
        runs_on.set_tooltip_text(Some("Slowing or stopping that clock slows or stops this one too"));
        let parents: Rc<RefCell<Vec<ClockId>>> = Rc::default();
        let (q, of) = (quiet.clone(), parents.clone());
        runs_on.connect_selected_notify(move |d| {
            if q.get() || d.selected() == gtk::INVALID_LIST_POSITION {
                return;
            }
            let parent = d.selected().checked_sub(1).and_then(|i| of.borrow().get(i as usize).copied());
            edit(ClockField::RunsOn(parent));
        });
        let note = gtk::Label::new(None);
        note.set_xalign(0.0);
        note.set_wrap(true);
        note.add_css_class("dim-label");
        let rows: [(&str, &gtk::Widget); 4] = [
            ("Clock", name.upcast_ref()),
            ("Speed", speed.upcast_ref()),
            ("Runs on", runs_on.upcast_ref()),
            ("", note.upcast_ref()),
        ];
        for (row, (key, widget)) in rows.into_iter().enumerate() {
            grid.attach(&key_label(key), 0, row as i32, 1, 1);
            grid.attach(widget, 1, row as i32, 1, 1);
        }
        Self { grid, name: name.into(), speed, choices, runs_on, parents, note }
    }

    pub(crate) fn show(&self, view: &ClockView) {
        self.name.show(view.id, &view.clock.name);
        show_number(&self.speed, view.clock.rate.as_f64());
        *self.parents.borrow_mut() = view.parents.iter().map(|(id, _)| *id).collect();
        show_choices(&self.choices, &view.choices());
        self.runs_on.set_selected(view.choice());
        self.note.set_label(&view.note());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};

    const PLAY: ClockId = ClockId::from_raw(1);
    const SLOW: ClockId = ClockId::from_raw(2);

    fn apply(project: &Project, entry: Entry) -> Project {
        let Entry::Do(command) = entry else { panic!("{entry:?}") };
        let mut edited = project.clone();
        let undo = command.apply(&mut edited).unwrap();
        let mut back = edited.clone();
        undo.apply(&mut back).unwrap();
        assert_eq!(back, *project, "undone exactly");
        edited
    }

    fn edited(project: &Project, id: ClockId, field: ClockField) -> Project {
        apply(project, clock_edit(project, id, field).unwrap().unwrap())
    }

    /// `play`, and `slow` that runs on it.
    fn two_clocks() -> Project {
        let p = sample::bounce();
        let p = apply(&p, add_clock(&p, PLAY));
        let p = edited(&p, PLAY, ClockField::Name("play".into()));
        let p = apply(&p, add_clock(&p, SLOW));
        let p = edited(&p, SLOW, ClockField::Name(" slow ".into()));
        let p = edited(&p, SLOW, ClockField::Speed(0.5));
        edited(&p, SLOW, ClockField::RunsOn(Some(PLAY)))
    }

    #[test]
    fn a_clock_is_made_and_set_field_by_field() {
        let p = two_clocks();
        assert_eq!(p.clocks[&PLAY], ClockDef::new("play"));
        assert_eq!(p.clocks[&SLOW], ClockDef::new("slow").with_rate(Rate::new(1, 2).unwrap()).under(PLAY));
        assert_eq!(detail(&p, &p.clocks[&PLAY]), "Real time");
        assert_eq!(detail(&p, &p.clocks[&SLOW]), "×0.5 of play");
        let none = |field| assert_eq!(clock_edit(&p, SLOW, field), Ok(None));
        none(ClockField::Name("slow".into()));
        assert!(clock_edit(&p, SLOW, ClockField::Name(" ".into())).is_err());
        none(ClockField::Speed(0.5));
        none(ClockField::RunsOn(Some(PLAY)));
        let p = edited(&p, SLOW, ClockField::RunsOn(None));
        assert_eq!(p.clocks[&SLOW].parent, None);
    }

    #[test]
    fn a_speed_the_field_cant_show_exactly_stays_until_its_changed() {
        let mut p = two_clocks();
        p.clocks.get_mut(&PLAY).unwrap().rate = Rate::new(1, 3).unwrap();
        assert_eq!(clock_edit(&p, PLAY, ClockField::Speed(0.333)), Ok(None));
        let p = edited(&p, PLAY, ClockField::Speed(0.334));
        assert_eq!(p.clocks[&PLAY].rate, Rate::new(334, 1000).unwrap());
    }

    #[test]
    fn clocks_never_share_a_name_or_run_in_a_circle() {
        let p = two_clocks();
        let taken = clock_edit(&p, PLAY, ClockField::Name("slow".into()));
        assert_eq!(taken, Err("There's already a clock named “slow”".into()));
        assert!(clock_edit(&p, PLAY, ClockField::RunsOn(Some(SLOW))).is_err());
        assert!(clock_edit(&p, PLAY, ClockField::RunsOn(Some(PLAY))).is_err());
        assert!(ClockView::build(&p, PLAY).unwrap().parents.is_empty(), "so they aren't offered");
        let slow = ClockView::build(&p, SLOW).unwrap();
        assert_eq!(slow.choices(), ["Real time", "play"]);
        assert_eq!(slow.choice(), 1);
    }

    #[test]
    fn a_clock_in_use_stays() {
        let mut p = two_clocks();
        assert_eq!(remove_clock(&p, PLAY), Err("1 clock runs on “play”: choose another clock first".into()));
        p = apply(&p, remove_clock(&p, SLOW).unwrap());
        p = apply(&p, remove_clock(&p, PLAY).unwrap());
        assert!(p.clocks.is_empty());

        let mut p = two_clocks();
        for node in [FREE_BALL, SYNCED_BALL] {
            let node = p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&node).unwrap();
            let NodeKind::Instance(instance) = &mut node.kind else { panic!() };
            instance.clock = Some(PLAY);
        }
        let users = ClockView::build(&p, PLAY).unwrap().users;
        assert_eq!(users.text().unwrap(), "2 instances and 1 clock");
        assert!(remove_clock(&p, PLAY).unwrap_err().starts_with("2 instances and 1 clock run on"));
        assert!(remove_clock(&p, ClockId::from_raw(9)).is_err());
    }
}
