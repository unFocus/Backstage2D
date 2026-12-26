//! The menu beside the timeline's animation picker (EP-30): the shown
//! animation's name, length, and how it plays, and commands that add, copy,
//! and delete one. What it shows and the edits it asks for are plain data,
//! tested without GTK; the app submits the edits.

use crate::properties::{commit_on_leave, show_number, show_switch, spin, switch};
use backstage_core::{AnimId, Animation, CompId, Composition, LoopMode, Project, Time};
use backstage_edit::{self as edit, AnimationError, Command, MIN_DURATION, Timing};
use gtk::prelude::*;
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Decimals the duration shows.
const DURATION_DIGITS: u32 = 3;
const LOOPS: [(LoopMode, &str); 3] =
    [(LoopMode::Once, "Once"), (LoopMode::Loop, "Loop"), (LoopMode::PingPong, "Ping-pong")];
/// Poses a second offered for a stepped animation: 12 is "on twos" at 24.
const STEP_RATES: [i64; 4] = [24, 12, 8, 6];

/// The shown animation, as the menu edits it.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationMenuModel {
    pub id: AnimId,
    pub name: String,
    pub timing: Timing,
    /// It plays on instances that name no animation.
    pub default: bool,
}

impl AnimationMenuModel {
    pub fn build(comp: &Composition, id: AnimId, animation: &Animation) -> Self {
        Self {
            id,
            name: animation.name.clone(),
            timing: Timing::of(animation),
            default: comp.default_animation == Some(id),
        }
    }

    /// The steps to choose from, with their labels: an animation may have
    /// one of its own.
    fn steps(&self) -> Vec<(Option<Time>, String)> {
        let rates =
            STEP_RATES.map(|rate| (Some(Time::from_ratio(1, rate)), format!("{rate} poses a second")));
        let mut steps = vec![(None, "Smooth".to_owned())];
        steps.extend(rates);
        if let Some(step) = self.timing.step
            && !steps.iter().any(|(s, _)| *s == Some(step))
        {
            steps.push((Some(step), format!("{:.3} s a pose", step.as_secs_f64())));
        }
        steps
    }
}

/// What the menu asks for, of the animation it showed then.
#[derive(Debug, Clone, PartialEq)]
pub enum AnimationAsk {
    New,
    Duplicate(AnimId),
    Delete(AnimId),
    Rename(AnimId, String),
    Duration(AnimId, Time),
    Looping(AnimId, LoopMode),
    Step(AnimId, Option<Time>),
    Default(AnimId, bool),
}

impl AnimationAsk {
    /// It adds an animation, to be shown once it's there.
    pub fn adds(&self) -> bool {
        matches!(self, Self::New | Self::Duplicate(_))
    }

    /// The edit to animations of `comp`. One it adds gets the ID `new`.
    pub fn command(&self, project: &Project, comp: CompId, new: AnimId) -> Result<Command, AnimationError> {
        let timed = |anim: AnimId, change: &dyn Fn(&mut Timing)| {
            let animation = find(project, comp, anim).ok_or(AnimationError::Unchanged)?;
            let mut timing = Timing::of(animation);
            change(&mut timing);
            edit::time_animation(project, comp, anim, timing)
        };
        match *self {
            Self::New => edit::add_animation(project, comp, new),
            Self::Duplicate(anim) => edit::duplicate_animation(project, comp, anim, new),
            Self::Delete(anim) => edit::remove_animation(project, comp, anim),
            Self::Rename(anim, ref name) => edit::rename_animation(project, comp, anim, name),
            Self::Duration(anim, duration) => timed(anim, &|t| t.duration = duration),
            Self::Looping(anim, looping) => timed(anim, &|t| t.looping = looping),
            Self::Step(anim, step) => timed(anim, &|t| t.step = step),
            Self::Default(anim, true) => edit::set_default_animation(project, comp, Some(anim)),
            // Another may have become the default since.
            Self::Default(anim, false) => {
                match project.compositions.get(&comp).and_then(|c| c.default_animation) {
                    Some(default) if default == anim => edit::set_default_animation(project, comp, None),
                    _ => Err(AnimationError::Unchanged),
                }
            }
        }
    }

    /// Why the animation ends later than was asked, if it does.
    pub fn held(&self, project: &Project, comp: CompId) -> Option<String> {
        let Self::Duration(anim, duration) = *self else { return None };
        let shortest = edit::shortest_duration(find(project, comp, anim)?);
        (duration < shortest).then(|| {
            format!(
                "An animation can't end before its last key or marker, at {:.2} s",
                shortest.as_secs_f64()
            )
        })
    }
}

fn find(project: &Project, comp: CompId, anim: AnimId) -> Option<&Animation> {
    project.compositions.get(&comp)?.animations.get(&anim)
}

/// The time a duration field showing `value` stands for, exactly.
fn typed_time(value: f64) -> Time {
    let scale = 10_i64.pow(DURATION_DIGITS);
    Time::from_ratio((value * scale as f64).round() as i64, scale)
}

/// Makes what to ask of what the menu shows, if anything.
type Ask<'a> = &'a dyn Fn(&AnimationMenuModel) -> Option<AnimationAsk>;

#[derive(Debug)]
pub enum AnimationMenuMsg {
    /// `None` without an animation to show.
    Show(Option<AnimationMenuModel>),
    /// Why it didn't do all that was asked: the menu covers the status line.
    Say(String),
}

pub struct AnimationMenu {
    /// What the fields show, for their signals.
    shown: Rc<RefCell<Option<AnimationMenuModel>>>,
    next: Option<AnimationMenuModel>,
    /// Hidden until there's something to say, and again at the next edit.
    note: gtk::Label,
    /// Set while the fields are given values, so that isn't an edit.
    quiet: Rc<Cell<bool>>,
}

pub struct AnimationMenuWidgets {
    /// What needs an animation.
    fields: gtk::Grid,
    duplicate: gtk::Button,
    delete: gtk::Button,
    name: gtk::Entry,
    duration: gtk::SpinButton,
    looping: gtk::DropDown,
    step: gtk::DropDown,
    default: gtk::Switch,
}

impl SimpleComponent for AnimationMenu {
    type Init = ();
    type Input = AnimationMenuMsg;
    type Output = AnimationAsk;
    type Root = gtk::MenuButton;
    type Widgets = AnimationMenuWidgets;

    fn init_root() -> Self::Root {
        let button = gtk::MenuButton::new();
        button.set_icon_name("view-more-symbolic");
        button.add_css_class("flat");
        button.set_tooltip_text(Some("Add, name, time, or delete animations"));
        button.update_property(&[gtk::accessible::Property::Label("Animation settings")]);
        button
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let model = AnimationMenu {
            shown: Rc::default(),
            next: None,
            note: gtk::Label::new(None),
            quiet: Rc::default(),
        };
        // Asks something of the animation shown, unless the menu itself set
        // the field.
        let (shown, quiet, s) = (model.shown.clone(), model.quiet.clone(), sender.clone());
        let note = model.note.clone();
        let ask: Rc<dyn Fn(Ask)> = Rc::new(move |what| {
            if quiet.get() {
                return;
            }
            let asked = shown.borrow().as_ref().and_then(what);
            if let Some(asked) = asked {
                note.set_visible(false);
                let _ = s.output(asked);
            }
        });

        let fields = gtk::Grid::new();
        fields.set_row_spacing(6);
        fields.set_column_spacing(12);
        let mut row = 0;
        let mut attach = |label: &str, widget: &gtk::Widget| {
            let label = gtk::Label::new(Some(label));
            label.set_xalign(0.0);
            label.add_css_class("dim-label");
            label.set_mnemonic_widget(Some(widget));
            fields.attach(&label, 0, row, 1, 1);
            fields.attach(widget, 1, row, 1, 1);
            row += 1;
        };

        let name = gtk::Entry::new();
        let (a, entry) = (ask.clone(), name.clone());
        commit_on_leave(&name, move || {
            let text = entry.text().to_string();
            a(&|m| (text != m.name).then(|| AnimationAsk::Rename(m.id, text.clone())));
        });
        attach("Name", name.upcast_ref());

        let duration = spin(MIN_DURATION.as_secs_f64(), 3600.0, 0.1, DURATION_DIGITS);
        duration.set_tooltip_text(Some("Seconds"));
        let a = ask.clone();
        duration.connect_value_changed(move |w| {
            let to = typed_time(w.value());
            // Showing one it can't show exactly isn't an edit.
            a(&|m| {
                let same = to == typed_time(m.timing.duration.as_secs_f64());
                (!same).then_some(AnimationAsk::Duration(m.id, to))
            });
        });
        attach("Duration", duration.upcast_ref());

        let looping = gtk::DropDown::from_strings(&LOOPS.map(|(_, name)| name));
        let a = ask.clone();
        looping.connect_selected_notify(move |d| {
            let to = LOOPS.get(d.selected() as usize).map(|(mode, _)| *mode);
            a(&|m| to.filter(|to| *to != m.timing.looping).map(|to| AnimationAsk::Looping(m.id, to)));
        });
        attach("Plays", looping.upcast_ref());

        let step = gtk::DropDown::from_strings(&[]);
        step.set_tooltip_text(Some("Hold each pose, as in animation drawn on twos"));
        let a = ask.clone();
        step.connect_selected_notify(move |d| {
            let i = d.selected() as usize;
            a(&|m| {
                let (to, _) = m.steps().into_iter().nth(i)?;
                (to != m.timing.step).then_some(AnimationAsk::Step(m.id, to))
            });
        });
        attach("Motion", step.upcast_ref());

        let default = switch();
        default.set_halign(gtk::Align::Start);
        default.set_tooltip_text(Some("Play on instances that don't choose an animation"));
        let a = ask.clone();
        default.connect_active_notify(move |w| {
            let on = w.is_active();
            a(&|m| (on != m.default).then_some(AnimationAsk::Default(m.id, on)));
        });
        attach("Plays by default", default.upcast_ref());

        let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
        for margin in [
            gtk::Widget::set_margin_top,
            gtk::Widget::set_margin_bottom,
            gtk::Widget::set_margin_start,
            gtk::Widget::set_margin_end,
        ] {
            margin(content.upcast_ref(), 6);
        }
        model.note.set_visible(false);
        model.note.set_wrap(true);
        model.note.set_xalign(0.0);
        model.note.set_max_width_chars(30);
        model.note.add_css_class("warning");
        // On top: the menu grows upward, so the fields stay where they are.
        content.append(&model.note);
        content.append(&fields);
        content.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let popover = gtk::Popover::new();
        popover.set_child(Some(&content));
        // Enter in a field leaves the focus here, not on the stage behind.
        popover.set_focusable(true);
        let note = model.note.clone();
        popover.connect_closed(move |popover| {
            note.set_visible(false);
            // GTK gives it to the button first, where Enter would open the
            // menu again and not play.
            let popover = popover.clone();
            gtk::glib::idle_add_local_once(move || {
                let _ = popover.activate_action(crate::app::FOCUS_STAGE, None);
            });
        });
        root.set_popover(Some(&popover));

        let command = |label: &str| {
            let button = gtk::Button::with_label(label);
            button.add_css_class("flat");
            if let Some(label) = button.child().and_downcast::<gtk::Label>() {
                label.set_xalign(0.0);
            }
            content.append(&button);
            button
        };
        // The menu stays open: for the new one's name and duration, and for
        // why one can't be deleted.
        let new = command("New Animation");
        let (s, note) = (sender.clone(), model.note.clone());
        new.connect_clicked(move |_| {
            note.set_visible(false);
            let _ = s.output(AnimationAsk::New);
        });
        let duplicate = command("Duplicate");
        let a = ask.clone();
        duplicate.connect_clicked(move |_| a(&|m| Some(AnimationAsk::Duplicate(m.id))));
        let delete = command("Delete");
        delete.connect_clicked(move |_| ask(&|m| Some(AnimationAsk::Delete(m.id))));

        let widgets =
            AnimationMenuWidgets { fields, duplicate, delete, name, duration, looping, step, default };
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: AnimationMenuMsg, _sender: ComponentSender<Self>) {
        match msg {
            AnimationMenuMsg::Show(model) => self.next = model,
            AnimationMenuMsg::Say(why) => {
                self.note.set_label(&why);
                self.note.set_visible(true);
            }
        }
    }

    fn update_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        let w = widgets;
        let another = self.shown.borrow().as_ref().map(|m| m.id) != self.next.as_ref().map(|m| m.id);
        for widget in [w.fields.upcast_ref::<gtk::Widget>(), w.duplicate.upcast_ref(), w.delete.upcast_ref()]
        {
            widget.set_sensitive(self.next.is_some());
        }
        self.quiet.set(true);
        // A name still being typed stays, unless it was for another one.
        let typing = w.name.focus_child().is_some_and(|text| text.has_focus());
        let name = self.next.as_ref().map_or("", |m| &m.name);
        if w.name.text() != name && (another || !typing) {
            w.name.set_text(name);
        }
        if let Some(m) = &self.next {
            show_number(&w.duration, m.timing.duration.as_secs_f64());
            if let Some(i) = LOOPS.iter().position(|(mode, _)| *mode == m.timing.looping) {
                w.looping.set_selected(i as u32);
            }
            let steps = m.steps();
            let labels: Vec<&str> = steps.iter().map(|(_, label)| label.as_str()).collect();
            if crate::timeline::list_strings(&w.step) != labels {
                w.step.set_model(Some(&gtk::StringList::new(&labels)));
            }
            if let Some(i) = steps.iter().position(|(step, _)| *step == m.timing.step) {
                w.step.set_selected(i as u32);
            }
            show_switch(&w.default, m.default);
        }
        self.quiet.set(false);
        self.shown.replace(self.next.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};

    const NEW: AnimId = AnimId::from_raw(0xa1);

    fn model(project: &Project) -> AnimationMenuModel {
        let ball = &project.compositions[&BALL];
        AnimationMenuModel::build(ball, BALL_BOUNCE, &ball.animations[&BALL_BOUNCE])
    }

    /// The menu after `ask`.
    fn after(project: &mut Project, ask: AnimationAsk) -> AnimationMenuModel {
        ask.command(project, BALL, NEW).unwrap().apply(project).unwrap();
        model(project)
    }

    #[test]
    fn each_field_changes_only_its_own() {
        let mut p = sample::bounce();
        let start = model(&p);
        assert!(start.default);
        let long = Time::from_secs(9);
        let timing = Timing { duration: long, ..start.timing };
        let m = after(&mut p, AnimationAsk::Duration(BALL_BOUNCE, long));
        assert_eq!(m, AnimationMenuModel { timing, ..start.clone() });
        let timing = Timing { looping: LoopMode::PingPong, ..timing };
        let m = after(&mut p, AnimationAsk::Looping(BALL_BOUNCE, LoopMode::PingPong));
        assert_eq!(m, AnimationMenuModel { timing, ..start.clone() });
        let step = Some(Time::from_ratio(1, 12));
        let timing = Timing { step, ..timing };
        let m = after(&mut p, AnimationAsk::Step(BALL_BOUNCE, step));
        assert_eq!(m, AnimationMenuModel { timing, ..start.clone() });
        let m = after(&mut p, AnimationAsk::Rename(BALL_BOUNCE, "hop".into()));
        assert_eq!(m, AnimationMenuModel { timing, name: "hop".into(), ..start.clone() });
        let m = after(&mut p, AnimationAsk::Default(BALL_BOUNCE, false));
        assert!(!m.default);
        let again = AnimationAsk::Default(BALL_BOUNCE, false).command(&p, BALL, NEW);
        assert_eq!(again, Err(AnimationError::Unchanged));
    }

    #[test]
    fn turning_off_one_that_isnt_the_default_leaves_the_default() {
        let p = sample::bounce();
        let ask = AnimationAsk::Default(BALL_SQUASH, false);
        assert_eq!(ask.command(&p, BALL, NEW), Err(AnimationError::Unchanged));
    }

    #[test]
    fn a_step_of_its_own_is_listed() {
        let mut m = model(&sample::bounce());
        m.timing.step = Some(Time::from_ratio(1, 12));
        assert_eq!(m.steps().len(), 1 + STEP_RATES.len());
        m.timing.step = Some(Time::from_ratio(1, 5));
        assert_eq!(m.steps().last().unwrap(), &(m.timing.step, "0.200 s a pose".to_owned()));
    }

    #[test]
    fn a_duration_cut_short_says_why() {
        let p = sample::bounce();
        let held = |secs| AnimationAsk::Duration(BALL_BOUNCE, secs).held(&p, BALL);
        assert!(held(Time::from_flicks(1)).unwrap().contains("last key"));
        assert_eq!(held(Time::from_secs(60)), None);
    }

    #[test]
    fn typed_durations_are_exact() {
        assert_eq!(typed_time(0.1 + 0.2), Time::from_ratio(3, 10));
        assert_eq!(typed_time(1.25), Time::from_ratio(5, 4));
    }
}
