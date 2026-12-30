//! Scenes in the Library and Properties: a name, the composition each shows,
//! where the game starts, and what goes from one to another. The list of
//! transitions is in priority order: the first one that fires is taken.

use crate::properties::{
    ShownEntry, commit_on_leave, key_label, show_choices, show_number, spare_name, spin,
};
use backstage_core::graph::{Transition, Trigger};
use backstage_core::project::Scene;
use backstage_core::{CompId, NodeId, Project, StateId, Time};
use backstage_edit::{self as edit, Command, Entry};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Decimals the seconds of an "After" show.
const AFTER_DIGITS: u32 = 2;

/// What a new transition waits for until something else is chosen: an event
/// nothing raises unless game code does.
const NEW_EVENT: &str = "done";

/// What Properties shows of a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneView {
    pub id: StateId,
    pub name: String,
    pub comp: CompId,
    /// Whether the game starts here.
    pub starts: bool,
    /// The project's compositions, scenes, and actions, by name.
    pub comps: Vec<(CompId, String)>,
    pub scenes: Vec<(StateId, String)>,
    pub actions: Vec<String>,
    /// The transitions that leave it, or any scene, in priority order.
    pub ways: Vec<Way>,
    /// The other scenes with a transition to it, by name.
    pub from: Vec<String>,
}

/// A transition as the panel shows it, and where the project lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Way {
    pub at: usize,
    pub transition: Transition,
    /// How many there are just like it, itself included.
    pub copies: usize,
    /// How many there are in all.
    pub count: usize,
}

fn copies(all: &[Transition], of: &Transition) -> usize {
    all.iter().filter(|t| *t == of).count()
}

fn named<K: Copy + Ord>(all: impl Iterator<Item = (K, String)>) -> Vec<(K, String)> {
    let mut all: Vec<_> = all.collect();
    all.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
    all
}

/// The transitions Properties shows for scene `id`, by their places.
fn leaving(project: &Project, id: StateId) -> Vec<usize> {
    let all = project.director.transitions.iter().enumerate();
    all.filter(|(_, t)| t.from.is_none_or(|from| from == id)).map(|(i, _)| i).collect()
}

/// The names of the scenes whose own transitions go to `id`, itself left out.
fn sources(project: &Project, id: StateId) -> Vec<String> {
    let director = &project.director;
    let from = |s: StateId| director.transitions.iter().any(|t| t.to == id && t.from == Some(s));
    let scenes = director.states.iter().filter(|(s, _)| **s != id && from(**s));
    named(scenes.map(|(&s, scene)| (s, scene.name.clone()))).into_iter().map(|(_, name)| name).collect()
}

impl SceneView {
    pub fn build(project: &Project, id: StateId) -> Option<Self> {
        let director = &project.director;
        let scene = director.states.get(&id)?;
        let all = &director.transitions;
        let way = |at: usize| Way {
            at,
            transition: all[at].clone(),
            copies: copies(all, &all[at]),
            count: all.len(),
        };
        Some(Self {
            id,
            name: scene.name.clone(),
            comp: scene.comp,
            starts: director.start == id,
            comps: named(project.compositions.values().map(|c| (c.id, c.name.clone()))),
            scenes: named(director.states.iter().map(|(&id, s)| (id, s.name.clone()))),
            actions: project.actions.keys().cloned().collect(),
            ways: leaving(project, id).into_iter().map(way).collect(),
            from: sources(project, id),
        })
    }

    pub fn note(&self) -> String {
        let code = format!("Game code can go to it with cx.go_to({:?}).", self.name);
        let any = self.ways.iter().any(|w| w.transition.from.is_none() && w.transition.to == self.id);
        match (any, &self.from[..]) {
            (true, _) => format!("Any scene can go here. {code}"),
            (_, []) if self.starts => code,
            (_, []) => format!("No other scene goes here yet. {code}"),
            (_, from) => format!("Comes after {}. {code}", from.join(", ")),
        }
    }
}

/// The kinds of trigger, as a dropdown lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum On {
    Action,
    Event,
    After,
}

impl On {
    const ALL: [(On, &str); 3] =
        [(On::Action, "Input action"), (On::Event, "Event"), (On::After, "Seconds pass")];

    fn of(trigger: &Trigger) -> Self {
        match trigger {
            Trigger::Action(_) => On::Action,
            Trigger::Event(_) => On::Event,
            Trigger::After(_) => On::After,
        }
    }

    fn index(self) -> u32 {
        Self::ALL.iter().position(|(on, _)| *on == self).expect("all are listed") as u32
    }
}

/// A change to a scene.
#[derive(Debug, Clone, PartialEq)]
pub enum SceneEdit {
    Name(String),
    Shows(CompId),
    StartHere,
    /// Adds a transition from it.
    Add,
    /// Changes this transition, as the panel shows it.
    Way(Way, WayEdit),
}

/// A change to a transition.
#[derive(Debug, Clone, PartialEq)]
pub enum WayEdit {
    On(On),
    Action(String),
    Event(String),
    After(f64),
    To(StateId),
    /// From any scene (`true`), or from the one shown.
    FromAny(bool),
    /// Before the one shown above it.
    Up,
    Remove,
}

/// Adds scene `id`, showing a new empty composition `comp` of the same name.
/// The caller picks the IDs.
pub fn add_scene(project: &Project, id: StateId, comp: CompId, root: NodeId) -> Entry {
    let name = spare_name("Scene", |name| {
        project.director.states.values().any(|s| s.name == name)
            || project.compositions.values().any(|c| c.name == name)
    });
    let mut add = edit::add_composition(project, comp, root);
    if let Command::AddComposition(comp) = &mut add {
        comp.name.clone_from(&name);
    }
    Entry::Do(Command::Batch(vec![add, Command::SetScene { id, scene: Some(Scene::new(name, comp)) }]))
}

/// Changes scene `id`. `Ok(None)` if nothing would change, and an error to
/// show if it can't.
pub fn scene_edit(project: &Project, id: StateId, edit: SceneEdit) -> Result<Option<Entry>, String> {
    let director = &project.director;
    let Some(old) = director.states.get(&id) else { return Ok(None) };
    let set = |scene: Scene| Command::SetScene { id, scene: Some(scene) };
    let command = match edit {
        SceneEdit::Name(name) => {
            // Not even its spaces change unless it's edited.
            let trimmed = name.trim();
            if name == old.name || trimmed == old.name {
                return Ok(None);
            }
            let name = trimmed;
            if name.is_empty() {
                return Err("A scene needs a name".into());
            }
            if director.states.values().any(|s| s.name == name) {
                return Err(format!("There's already a scene named “{name}”"));
            }
            let renamed = set(Scene { name: name.to_owned(), ..old.clone() });
            match rename_its_composition(project, old, name) {
                Some(comp) => Command::Batch(vec![renamed, comp]),
                None => renamed,
            }
        }
        SceneEdit::Shows(comp) => {
            if comp == old.comp || !project.compositions.contains_key(&comp) {
                return Ok(None);
            }
            set(Scene { comp, ..old.clone() })
        }
        SceneEdit::StartHere if director.start == id => return Ok(None),
        SceneEdit::StartHere => Command::SetStartScene(id),
        SceneEdit::Add => {
            let others = named(director.states.iter().map(|(&id, s)| (id, s.name.clone())));
            let to = others.iter().map(|(other, _)| *other).find(|other| *other != id).unwrap_or(id);
            let on = match project.actions.keys().next() {
                Some(action) => Trigger::Action(action.clone()),
                None => Trigger::Event(NEW_EVENT.into()),
            };
            let new = Transition { from: Some(id), to, on };
            Command::SetTransitions(director.transitions.iter().cloned().chain([new]).collect())
        }
        SceneEdit::Way(way, edit) => {
            let mut all = director.transitions.clone();
            let Some(at) = place(&all, &way) else { return Ok(None) };
            way_edit(project, id, &mut all, at, edit)?;
            if all == director.transitions {
                return Ok(None);
            }
            Command::SetTransitions(all)
        }
    };
    Ok(Some(Entry::Do(command)))
}

/// Renames the composition of a scene to `name` too, if it had the scene's
/// name, no other scene shows it, and `name` is free.
fn rename_its_composition(project: &Project, scene: &Scene, name: &str) -> Option<Command> {
    let shown = project.director.states.values().filter(|s| s.comp == scene.comp).count();
    let same = project.compositions.get(&scene.comp)?.name == scene.name;
    (same && shown == 1).then(|| edit::rename_composition(project, scene.comp, name).ok()).flatten()
}

/// Where the transition shown as `way` is now: it, or one changed since at
/// its place. `None` once it's gone.
fn place(all: &[Transition], way: &Way) -> Option<usize> {
    if copies(all, &way.transition) == way.copies {
        let there = all.get(way.at) == Some(&way.transition);
        return if there { Some(way.at) } else { all.iter().position(|t| *t == way.transition) };
    }
    // One of them was removed, so another is at its place.
    if all.len() != way.count {
        return None;
    }
    // Changed since: still the one from the same scene.
    all.get(way.at).filter(|t| t.from == way.transition.from).map(|_| way.at)
}

/// Changes the transition at `at` of `all`, shown for scene `id`.
fn way_edit(
    project: &Project,
    id: StateId,
    all: &mut Vec<Transition>,
    at: usize,
    edit: WayEdit,
) -> Result<(), String> {
    let way = &mut all[at];
    match edit {
        WayEdit::On(on) if on == On::of(&way.on) => {}
        WayEdit::On(On::Action) => {
            let action = project.actions.keys().next();
            let action = action.ok_or("There are no input actions yet: add one with the Library's +")?;
            way.on = Trigger::Action(action.clone());
        }
        WayEdit::On(On::Event) => way.on = Trigger::Event(NEW_EVENT.into()),
        WayEdit::On(On::After) => way.on = Trigger::After(Time::from_secs(1)),
        WayEdit::Action(action) => way.on = Trigger::Action(action),
        WayEdit::Event(event) => {
            // As for a scene's name.
            if way.on != Trigger::Event(event.clone()) {
                let event = event.trim();
                if event.is_empty() {
                    return Err("An event needs a name".into());
                }
                way.on = Trigger::Event(event.to_owned());
            }
        }
        WayEdit::After(secs) => {
            let changed = match way.on {
                Trigger::After(old) => shown_secs(old.as_secs_f64()) != shown_secs(secs),
                _ => true,
            };
            if changed {
                way.on = Trigger::After(Time::from_ratio((secs * 100.0).round() as i64, 100));
            }
        }
        WayEdit::To(to) => way.to = to,
        WayEdit::FromAny(any) => way.from = (!any).then_some(id),
        WayEdit::Up => {
            let above = leaving(project, id).into_iter().rfind(|&i| i < at);
            if let Some(above) = above {
                // It goes up past the other, or the other down past it:
                // whichever changes the order for fewer other scenes.
                let moved = |from: usize, to: usize| {
                    let mut all = all.clone();
                    let way = all.remove(from);
                    all.insert(to, way);
                    all
                };
                let others = || project.director.states.keys().copied().filter(|&s| s != id);
                let changed = |new: &Vec<_>| others().filter(|&s| firing(new, s).ne(firing(all, s))).count();
                let (up, down) = (moved(at, above), moved(above, at));
                *all = if changed(&up) <= changed(&down) { up } else { down };
            }
        }
        WayEdit::Remove => {
            all.remove(at);
        }
    }
    Ok(())
}

/// The transitions of `all` that can fire in scene `id`, in order, as
/// `Graph::next` tries them.
fn firing(all: &[Transition], id: StateId) -> impl Iterator<Item = &Transition> {
    all.iter().filter(move |t| t.from.map_or(t.to != id, |from| from == id))
}

/// A wait as its field shows it.
fn shown_secs(secs: f64) -> String {
    format!("{secs:.*}", AFTER_DIGITS as usize)
}

/// Removes scene `id` and the transitions from it, or explains why it can't.
/// Its composition stays.
pub fn remove_scene(project: &Project, id: StateId) -> Result<Entry, String> {
    let director = &project.director;
    let name = &director.states.get(&id).ok_or("That scene is gone")?.name;
    if director.start == id {
        return Err(format!("The game starts with “{name}”: start with another scene first"));
    }
    let any = director.transitions.iter().any(|t| t.to == id && t.from.is_none());
    let mut from = sources(project, id);
    if any {
        from.push("any scene".into());
    }
    if !from.is_empty() {
        return Err(format!("“{name}” comes after {}: change that first", from.join(", ")));
    }
    let remove = Command::SetScene { id, scene: None };
    let kept: Vec<_> = director.transitions.iter().filter(|t| t.from != Some(id)).cloned().collect();
    Ok(Entry::Do(if kept.len() == director.transitions.len() {
        remove
    } else {
        Command::Batch(vec![Command::SetTransitions(kept), remove])
    }))
}

/// What the Library says of a scene: "Start scene · to Play", "To Over, Title".
pub fn detail(project: &Project, id: StateId) -> String {
    let director = &project.director;
    let to = |s: StateId| firing(&director.transitions, id).any(|t| t.to == s);
    let next =
        named(director.states.iter().filter(|(s, _)| to(**s)).map(|(&s, scene)| (s, scene.name.clone())));
    let next = next.into_iter().map(|(_, name)| name).collect::<Vec<_>>().join(", ");
    match (director.start == id, next.is_empty()) {
        (true, true) => "Start scene".into(),
        (true, false) => format!("Start scene · to {next}"),
        (false, true) => String::new(),
        (false, false) => format!("To {next}"),
    }
}

type Report = Rc<dyn Fn(SceneEdit)>;

/// Properties' page for a scene.
pub(crate) struct ScenePage {
    pub(crate) grid: gtk::Grid,
    name: ShownEntry,
    shows: Choices<CompId>,
    starts: gtk::CheckButton,
    /// The transitions, a row each.
    ways: gtk::Box,
    rows: RefCell<Vec<WayRow>>,
    none: gtk::Label,
    note: gtk::Label,
    quiet: Rc<Cell<bool>>,
    report: Report,
}

/// A dropdown of things by name.
struct Choices<K> {
    names: gtk::StringList,
    keys: Rc<RefCell<Vec<K>>>,
    pick: gtk::DropDown,
}

impl<K: Clone + PartialEq + 'static> Choices<K> {
    /// `picked` is called with what the user picks, not while `quiet`.
    fn new(quiet: &Rc<Cell<bool>>, picked: impl Fn(K) + 'static) -> Self {
        let names = gtk::StringList::new(&[]);
        let pick = gtk::DropDown::new(Some(names.clone()), None::<gtk::Expression>);
        pick.set_hexpand(true);
        let keys: Rc<RefCell<Vec<K>>> = Rc::default();
        let (q, of) = (quiet.clone(), keys.clone());
        pick.connect_selected_notify(move |d| {
            let key = of.borrow().get(d.selected() as usize).cloned();
            if let Some(key) = key.filter(|_| !q.get()) {
                picked(key);
            }
        });
        Self { names, keys, pick }
    }

    fn show(&self, all: impl Iterator<Item = (K, String)>, chosen: Option<&K>) {
        let (keys, names): (Vec<K>, Vec<String>) = all.unzip();
        show_choices(&self.names, &names);
        let at = chosen.and_then(|c| keys.iter().position(|k| k == c));
        self.pick.set_selected(at.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
        *self.keys.borrow_mut() = keys;
    }
}

impl ScenePage {
    /// Fills `grid`. `report` is called for each change asked for, none of
    /// them while `quiet`.
    pub(crate) fn new(grid: gtk::Grid, quiet: &Rc<Cell<bool>>, report: impl Fn(SceneEdit) + 'static) -> Self {
        let report: Report = Rc::new(report);
        let name = gtk::Entry::new();
        name.set_hexpand(true);
        let (e, f) = (name.clone(), report.clone());
        commit_on_leave(&name, move || f(SceneEdit::Name(e.text().to_string())));
        let f = report.clone();
        let shows = Choices::new(quiet, move |comp| f(SceneEdit::Shows(comp)));
        shows.pick.set_tooltip_text(Some("The composition this scene puts on the stage"));
        let starts = gtk::CheckButton::with_label("The game starts here");
        let (q, f) = (quiet.clone(), report.clone());
        starts.connect_toggled(move |b| {
            if !q.get() && b.is_active() {
                f(SceneEdit::StartHere);
            }
        });
        let ways = gtk::Box::new(gtk::Orientation::Vertical, 14);
        let none = dim("Nothing leaves this scene yet but game code");
        let add = gtk::Button::with_label("Add Transition");
        add.set_halign(gtk::Align::Start);
        add.set_tooltip_text(Some(
            "Another way out of this scene. The first one listed that can happen does",
        ));
        let f = report.clone();
        add.connect_clicked(move |_| f(SceneEdit::Add));
        let after = gtk::Box::new(gtk::Orientation::Vertical, 8);
        after.append(&none);
        after.append(&ways);
        after.append(&add);
        let note = dim("");
        let rows: [(&str, &gtk::Widget); 5] = [
            ("Scene", name.upcast_ref()),
            ("Shows", shows.pick.upcast_ref()),
            ("", starts.upcast_ref()),
            ("When", after.upcast_ref()),
            ("", note.upcast_ref()),
        ];
        for (row, (key, widget)) in rows.into_iter().enumerate() {
            let key = key_label(key);
            key.set_valign(gtk::Align::Start);
            key.set_margin_top(7);
            grid.attach(&key, 0, row as i32, 1, 1);
            grid.attach(widget, 1, row as i32, 1, 1);
        }
        Self {
            grid,
            name: name.into(),
            shows,
            starts,
            ways,
            rows: RefCell::default(),
            none,
            note,
            quiet: quiet.clone(),
            report,
        }
    }

    pub(crate) fn show(&self, view: &SceneView) {
        self.name.show(view.id, &view.name);
        self.shows.show(view.comps.iter().cloned(), Some(&view.comp));
        self.starts.set_active(view.starts);
        // It's another scene that takes this from it.
        self.starts.set_sensitive(!view.starts);
        self.note.set_label(&view.note());
        self.none.set_visible(view.ways.is_empty());
        let mut rows = self.rows.borrow_mut();
        while rows.len() > view.ways.len() {
            let row = rows.pop().expect("there are more");
            self.ways.remove(&row.widget);
        }
        while rows.len() < view.ways.len() {
            let row = WayRow::new(&self.quiet, &self.report);
            self.ways.append(&row.widget);
            rows.push(row);
        }
        for (i, (row, way)) in rows.iter().zip(&view.ways).enumerate() {
            row.show(view, way, i == 0);
        }
    }
}

fn dim(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.add_css_class("dim-label");
    label
}

/// A transition's fields: what it waits for, where it goes, and from where.
struct WayRow {
    widget: gtk::Box,
    /// The one shown.
    way: Rc<RefCell<Option<Way>>>,
    kind: gtk::DropDown,
    /// One of the next three, by kind.
    value: gtk::Stack,
    action: Choices<String>,
    event: ShownEntry,
    after: gtk::SpinButton,
    to: Choices<StateId>,
    any: gtk::CheckButton,
    up: gtk::Button,
}

impl WayRow {
    fn new(quiet: &Rc<Cell<bool>>, report: &Report) -> Self {
        let way: Rc<RefCell<Option<Way>>> = Rc::default();
        let (shown, report) = (way.clone(), report.clone());
        let send = move |edit: WayEdit| {
            let way = shown.borrow().clone();
            if let Some(way) = way {
                report(SceneEdit::Way(way, edit));
            }
        };
        let kinds: Vec<&str> = On::ALL.iter().map(|(_, name)| *name).collect();
        let kind = gtk::DropDown::from_strings(&kinds);
        kind.set_tooltip_text(Some(
            "Input action: when it's pressed. Event: when game code raises it with cx.raise. \
             Seconds pass: this long after the scene started",
        ));
        let (q, s) = (quiet.clone(), send.clone());
        kind.connect_selected_notify(move |d| {
            if let Some((on, _)) = On::ALL.get(d.selected() as usize).filter(|_| !q.get()) {
                s(WayEdit::On(*on));
            }
        });
        let s = send.clone();
        let action = Choices::new(quiet, move |name| s(WayEdit::Action(name)));
        let event = gtk::Entry::new();
        event.set_width_chars(6);
        event.set_hexpand(true);
        event.set_tooltip_text(Some("The event's name, as in cx.raise(\"done\")"));
        let (e, s) = (event.clone(), send.clone());
        commit_on_leave(&event, move || s(WayEdit::Event(e.text().to_string())));
        let after = spin(0.01, 3600.0, 0.5, AFTER_DIGITS);
        let (q, s) = (quiet.clone(), send.clone());
        after.connect_value_changed(move |w| {
            if !q.get() {
                s(WayEdit::After(w.value()));
            }
        });
        let value = gtk::Stack::new();
        value.set_hhomogeneous(false);
        value.add_named(&action.pick, Some("action"));
        value.add_named(&event, Some("event"));
        value.add_named(&after, Some("after"));

        let s = send.clone();
        let to = Choices::new(quiet, move |scene| s(WayEdit::To(scene)));
        let button = |icon: &str, tip: &str, edit: WayEdit| {
            let button = gtk::Button::from_icon_name(icon);
            button.add_css_class("flat");
            button.set_tooltip_text(Some(tip));
            let s = send.clone();
            button.connect_clicked(move |_| s(edit.clone()));
            button
        };
        let up = button("go-up-symbolic", "Check this one before the one above", WayEdit::Up);
        let remove = button("list-remove-symbolic", "Remove this transition", WayEdit::Remove);
        let any = gtk::CheckButton::with_label("From any scene");
        any.set_tooltip_text(Some("Not only from this scene: from every scene but the one it goes to"));
        let q = quiet.clone();
        any.connect_toggled(move |b| {
            if !q.get() {
                send(WayEdit::FromAny(b.is_active()));
            }
        });

        let widget = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let when = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        when.append(&kind);
        when.append(&value);
        let goes = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        goes.append(&gtk::Label::new(Some("Go to")));
        goes.append(&to.pick);
        goes.append(&up);
        goes.append(&remove);
        widget.append(&when);
        widget.append(&goes);
        widget.append(&any);
        Self { widget, way, kind, value, action, event: event.into(), after, to, any, up }
    }

    fn show(&self, view: &SceneView, way: &Way, first: bool) {
        *self.way.borrow_mut() = Some(way.clone());
        let t = &way.transition;
        self.kind.set_selected(On::of(&t.on).index());
        let actions = view.actions.iter().map(|name| (name.clone(), name.clone()));
        let page = match &t.on {
            Trigger::Action(action) => {
                self.action.show(actions, Some(action));
                "action"
            }
            Trigger::Event(event) => {
                self.event.show(way.at, event);
                "event"
            }
            Trigger::After(time) => {
                show_number(&self.after, time.as_secs_f64());
                "after"
            }
        };
        self.value.set_visible_child_name(page);
        self.to.show(view.scenes.iter().cloned(), Some(&t.to));
        self.any.set_active(t.from.is_none());
        self.up.set_sensitive(!first);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};

    const OVER: StateId = StateId::from_raw(0x05ce);

    fn apply(project: &Project, entry: Entry) -> Project {
        let Entry::Do(command) = entry else { panic!("{entry:?}") };
        let mut edited = project.clone();
        let undo = command.apply(&mut edited).unwrap();
        let mut back = edited.clone();
        undo.apply(&mut back).unwrap();
        assert_eq!(back, *project, "undone exactly");
        edited
    }

    fn edited(project: &Project, id: StateId, edit: SceneEdit) -> Project {
        apply(project, scene_edit(project, id, edit).unwrap().unwrap())
    }

    /// Title and Play, going to each other, and Over, with nothing yet.
    fn three() -> Project {
        let p = sample::scenes();
        let p = apply(&p, add_scene(&p, OVER, CompId::from_raw(0xc0), NodeId::from_raw(0xc1)));
        edited(&p, OVER, SceneEdit::Name(" Over ".into()))
    }

    /// Changes the `i`th transition shown for `id`.
    fn change(p: &Project, id: StateId, i: usize, edit: WayEdit) -> Project {
        let way = SceneView::build(p, id).unwrap().ways[i].clone();
        edited(p, id, SceneEdit::Way(way, edit))
    }

    fn ways(p: &Project, id: StateId) -> Vec<Transition> {
        SceneView::build(p, id).unwrap().ways.into_iter().map(|w| w.transition).collect()
    }

    #[test]
    fn a_new_scene_shows_a_composition_that_goes_by_its_name() {
        let p = three();
        let scene = &p.director.states[&OVER];
        assert_eq!((scene.name.as_str(), scene.comp), ("Over", CompId::from_raw(0xc0)));
        assert_eq!(p.compositions[&scene.comp].name, "Over", "renamed with it");
        // Not one that has another name, or that another scene shows.
        let q = edited(&p, PLAY_SCENE, SceneEdit::Name("Level".into()));
        assert_eq!(q.compositions[&STAGE].name, "Stage");
        let q = edited(&p, PLAY_SCENE, SceneEdit::Shows(scene.comp));
        assert_eq!(q.director.states[&PLAY_SCENE].comp, scene.comp);
        let q = edited(&q, OVER, SceneEdit::Name("End".into()));
        assert_eq!(q.compositions[&scene.comp].name, "Over");

        let name = |name: &str| scene_edit(&p, OVER, SceneEdit::Name(name.into()));
        assert_eq!(name("Title"), Err("There's already a scene named “Title”".into()));
        assert_eq!(name("Over"), Ok(None));
        assert_eq!(scene_edit(&p, OVER, SceneEdit::Shows(scene.comp)), Ok(None));
    }

    #[test]
    fn another_scene_can_be_the_start() {
        let p = three();
        assert_eq!(scene_edit(&p, TITLE_SCENE, SceneEdit::StartHere), Ok(None));
        let q = edited(&p, OVER, SceneEdit::StartHere);
        assert_eq!(q.director.start, OVER);
        assert_eq!(detail(&p, TITLE_SCENE), "Start scene · to Play");
        assert_eq!(detail(&q, TITLE_SCENE), "To Play");
        assert_eq!((detail(&p, OVER), detail(&q, OVER)), ("".into(), "Start scene".into()));
    }

    #[test]
    fn transitions_are_added_and_changed_field_by_field() {
        let p = edited(&three(), OVER, SceneEdit::Add);
        let start = Trigger::Action("start".into());
        assert_eq!(ways(&p, OVER), [Transition { from: Some(OVER), to: PLAY_SCENE, on: start.clone() }]);
        let p = change(&p, OVER, 0, WayEdit::To(TITLE_SCENE));
        let p = change(&p, OVER, 0, WayEdit::On(On::After));
        let p = change(&p, OVER, 0, WayEdit::After(6.5));
        let after = Trigger::After(Time::from_ratio(13, 2));
        assert_eq!(ways(&p, OVER), [Transition { from: Some(OVER), to: TITLE_SCENE, on: after }]);
        let p = change(&p, OVER, 0, WayEdit::On(On::Event));
        let p = change(&p, OVER, 0, WayEdit::Event(" won ".into()));
        assert_eq!(ways(&p, OVER)[0].on, Trigger::Event("won".into()));
        let way = SceneView::build(&p, OVER).unwrap().ways[0].clone();
        for same in [WayEdit::On(On::Event), WayEdit::Up, WayEdit::FromAny(false)] {
            assert_eq!(scene_edit(&p, OVER, SceneEdit::Way(way.clone(), same)), Ok(None));
        }
        let p = change(&p, OVER, 0, WayEdit::On(On::Action));
        assert_eq!(ways(&p, OVER)[0].on, start);
        let p = change(&p, OVER, 0, WayEdit::Remove);
        assert_eq!(p, three());

        let mut p = sample::bounce();
        let only = p.director.start;
        p = edited(&p, only, SceneEdit::Add);
        let on = Trigger::Event(NEW_EVENT.into());
        assert_eq!(ways(&p, only), [Transition { from: Some(only), to: only, on }], "no action, no other");
        let way = SceneView::build(&p, only).unwrap().ways[0].clone();
        assert!(scene_edit(&p, only, SceneEdit::Way(way, WayEdit::On(On::Action))).is_err());
    }

    #[test]
    fn a_wait_the_field_cant_show_exactly_stays_until_its_changed() {
        let mut p = sample::scenes();
        p.director.transitions[1].on = Trigger::After(Time::from_ratio(1, 3));
        let way = SceneView::build(&p, PLAY_SCENE).unwrap().ways[0].clone();
        let after = |secs| scene_edit(&p, PLAY_SCENE, SceneEdit::Way(way.clone(), WayEdit::After(secs)));
        assert_eq!(after(0.33), Ok(None));
        assert!(after(0.34).unwrap().is_some());
        // The field rounds this one up, and as an `f32` it would go down.
        p.director.transitions[1].on = Trigger::After(Time::from_ratio(1, 200));
        let way = SceneView::build(&p, PLAY_SCENE).unwrap().ways[0].clone();
        assert_eq!(scene_edit(&p, PLAY_SCENE, SceneEdit::Way(way, WayEdit::After(0.01))), Ok(None));
    }

    #[test]
    fn a_name_left_alone_keeps_its_spaces_and_isnt_emptied() {
        let mut p = three();
        p.director.states.get_mut(&OVER).unwrap().name = " Over \"2\" ".into();
        let ready = Trigger::Event(" ready ".into());
        p.director.transitions = vec![Transition { from: Some(OVER), to: TITLE_SCENE, on: ready }];
        let view = SceneView::build(&p, OVER).unwrap();
        assert!(view.note().contains(r#"cx.go_to(" Over \"2\" ")"#), "{}", view.note());
        let event =
            |to: &str| scene_edit(&p, OVER, SceneEdit::Way(view.ways[0].clone(), WayEdit::Event(to.into())));
        assert_eq!(scene_edit(&p, OVER, SceneEdit::Name(view.name.clone())), Ok(None));
        assert_eq!(event(" ready "), Ok(None));
        assert!(scene_edit(&p, OVER, SceneEdit::Name(" ".into())).is_err());
        assert!(event(" ").is_err());
        assert!(event("set ").unwrap().is_some());
    }

    #[test]
    fn moving_a_transition_up_changes_only_its_own_scenes_order() {
        let mut p = three();
        let t = |from, to, on: &str| Transition { from, to, on: Trigger::Event(on.into()) };
        let (title, play) = (Some(TITLE_SCENE), Some(PLAY_SCENE));
        p.director.transitions =
            vec![t(title, OVER, "a"), t(play, OVER, "b"), t(None, OVER, "c"), t(title, PLAY_SCENE, "d")];
        let order = |p: &Project, id| {
            let name = |t: Transition| match t.on {
                Trigger::Event(e) => e,
                _ => panic!(),
            };
            ways(p, id).into_iter().map(name).collect::<String>()
        };
        assert_eq!((order(&p, TITLE_SCENE), order(&p, PLAY_SCENE)), ("acd".into(), "bc".into()));
        let q = change(&p, TITLE_SCENE, 2, WayEdit::Up);
        assert_eq!((order(&q, TITLE_SCENE), order(&q, PLAY_SCENE)), ("adc".into(), "bc".into()));
        let q = change(&p, TITLE_SCENE, 1, WayEdit::Up);
        assert_eq!((order(&q, TITLE_SCENE), order(&q, PLAY_SCENE)), ("cad".into(), "bc".into()));
        let q = change(&p, PLAY_SCENE, 0, WayEdit::FromAny(true));
        assert_eq!(order(&q, TITLE_SCENE), "abcd");
        // Both from any scene, but one of them can't fire in Play.
        p.director.transitions =
            vec![t(None, OVER, "a"), t(play, TITLE_SCENE, "b"), t(None, PLAY_SCENE, "c")];
        let q = change(&p, TITLE_SCENE, 1, WayEdit::Up);
        assert_eq!(order(&q, TITLE_SCENE), "ca");
        assert!(firing(&q.director.transitions, PLAY_SCENE).eq(firing(&p.director.transitions, PLAY_SCENE)));
    }

    #[test]
    fn a_change_reaches_the_transition_it_was_made_for() {
        let p = edited(&three(), OVER, SceneEdit::Add);
        let p = edited(&p, OVER, SceneEdit::Add);
        let [first, second] = &SceneView::build(&p, OVER).unwrap().ways[..] else { panic!() };
        // Another field of it was just changed.
        let q = edited(&p, OVER, SceneEdit::Way(second.clone(), WayEdit::To(TITLE_SCENE)));
        let q = edited(&q, OVER, SceneEdit::Way(second.clone(), WayEdit::On(On::Event)));
        assert_eq!(ways(&q, OVER)[1].to, TITLE_SCENE);
        assert_eq!(ways(&q, OVER)[0], first.transition);
        // It's gone already.
        let mut gone = p.clone();
        gone.director.transitions.truncate(2);
        assert_eq!(scene_edit(&gone, OVER, SceneEdit::Way(second.clone(), WayEdit::Remove)), Ok(None));
    }

    #[test]
    fn a_transition_removed_twice_takes_no_other_with_it() {
        let p = edited(&three(), OVER, SceneEdit::Add);
        let alike = edited(&p, OVER, SceneEdit::Add);
        let last = SceneView::build(&alike, OVER).unwrap().ways[1].clone();
        let other = edited(&alike, OVER, SceneEdit::Way(last, WayEdit::On(On::Event)));
        for p in [alike, other] {
            let [first, second] = &SceneView::build(&p, OVER).unwrap().ways[..] else { panic!() };
            let remove = SceneEdit::Way(first.clone(), WayEdit::Remove);
            let q = edited(&p, OVER, remove.clone());
            assert_eq!(ways(&q, OVER), std::slice::from_ref(&second.transition));
            assert_eq!(scene_edit(&q, OVER, remove), Ok(None));
        }
    }

    #[test]
    fn only_a_scene_nothing_goes_to_is_removed() {
        let p = edited(&three(), OVER, SceneEdit::Add);
        assert_eq!(
            remove_scene(&p, TITLE_SCENE),
            Err("The game starts with “Title”: start with another scene first".into())
        );
        assert_eq!(
            remove_scene(&p, PLAY_SCENE),
            Err("“Play” comes after Over, Title: change that first".into())
        );
        let q = apply(&p, remove_scene(&p, OVER).unwrap());
        assert_eq!(q.director, sample::scenes().director, "what left it went with it");
        assert!(q.compositions.contains_key(&CompId::from_raw(0xc0)), "its composition stays");
        let any = change(&p, OVER, 0, WayEdit::FromAny(true));
        let any = change(&any, OVER, 0, WayEdit::To(OVER));
        assert_eq!(remove_scene(&any, OVER), Err("“Over” comes after any scene: change that first".into()));
        assert!(remove_scene(&q, OVER).is_err());
    }

    #[test]
    fn the_note_says_what_leads_to_a_scene() {
        let p = three();
        let note = |p: &Project, id| SceneView::build(p, id).unwrap().note();
        assert!(note(&p, OVER).starts_with("No other scene goes here yet."));
        assert!(note(&p, OVER).ends_with("cx.go_to(\"Over\")."));
        assert!(note(&p, PLAY_SCENE).starts_with("Comes after Title."));
        assert_eq!(SceneView::build(&p, StateId::from_raw(9)), None);
    }
}
