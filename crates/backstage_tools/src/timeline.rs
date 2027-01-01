//! The timeline panel: the outliner ([`crate::layers`]) on the left, and
//! beside each of its rows that node's keys in one animation of the edited
//! composition, under a ruler with the playhead the editor owns and sends
//! to the stage (`ToStage::Transport`). The key area can be hidden, leaving
//! just the outliner (`EditorPrefs::hide_keys`).
//!
//! The model, layout, and playhead math are plain data, tested without
//! GTK. The [`Timeline`] component draws them with cairo and reports
//! scrubbing and what's done to keys to the app; the outliner's own outputs
//! pass through.

use crate::animation_menu::{AnimationAsk, AnimationMenu, AnimationMenuModel, AnimationMenuMsg};
use crate::context_menu;
use crate::delete_key::DeleteKey;
use crate::layers::{Layers, LayersModel, LayersMsg, LayersOutput};
use crate::properties::commit_typing;
use crate::tree::{subtree, visible_rows};
use backstage_core::eval::clock::local_time;
use backstage_core::{
    AnimId, Animation, CompId, EditorPrefs, LoopMode, NodeId, Project, Property, Repeat, Time, TimeGrid,
};
use backstage_edit::{KeyAt, limited_move, locked_nodes};
use backstage_protocol::ToStage;
use gtk::prelude::*;
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Instant;

/// The outliner column's starting width.
const OUTLINER_W: i32 = 240;
pub const RULER_H: f64 = 22.0;
/// Where time 0 sits in the key area. The divider beside it takes presses up
/// to 6 px from it, which mustn't cover the first keys.
pub const START_X: f64 = 13.0;
/// Space after the end of the animation.
const PAD_R: f64 = 24.0;
/// Grid lines closer than this are thinned out.
const MIN_TICK_SPACING: f64 = 6.0;
/// Grid choices offered in the toolbar, in ticks per second.
pub const GRID_CHOICES: [u32; 4] = [12, 24, 30, 60];
/// Half a key's diamond, corner to middle.
const KEY_R: f64 = 4.0;
/// How far from a key's middle a press still takes it.
const KEY_REACH: f64 = 6.0;
/// How far the pointer goes before a pressed key moves.
const DRAG_START: f64 = 3.0;

/// A node's row, or one of its properties': its keys in the shown animation.
/// Rows match the outliner's one for one.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub node: NodeId,
    /// Only this property's keys.
    pub property: Option<Property>,
    /// Times with a key on any of the node's tracks, ascending, no
    /// duplicates. A collapsed row has its whole subtree's keys.
    pub keys: Vec<Time>,
    /// The keys at those times.
    pub each: Vec<KeyAt>,
    /// A collapsed group: its keys stand for its subtree.
    pub summary: bool,
}

/// What the timeline shows.
#[derive(Debug, Clone, PartialEq)]
pub struct TimelineModel {
    /// The edited composition's animations, for the picker.
    pub animations: Vec<(AnimId, String)>,
    /// The one shown, if the composition has any.
    pub animation: Option<AnimId>,
    /// The one that plays on instances that name none.
    pub default: Option<AnimId>,
    /// The shown one, for the menu that edits it.
    pub menu: Option<AnimationMenuModel>,
    pub duration: Time,
    pub looping: LoopMode,
    pub rows: Vec<Row>,
    pub grid: TimeGrid,
    pub snap: bool,
    /// The editor's selected nodes, highlighted.
    pub selected: Vec<NodeId>,
    /// The picked keys.
    pub picked: BTreeSet<KeyAt>,
    /// Nodes whose keys can't be changed.
    pub locked: BTreeSet<NodeId>,
    /// Only the outliner shows.
    pub hide_keys: bool,
    /// Nothing here is animated: it's only a list of layers, in the left
    /// column ([`unanimated`]).
    pub layers_only: bool,
}

impl Default for TimelineModel {
    fn default() -> Self {
        Self {
            animations: Vec::new(),
            animation: None,
            default: None,
            menu: None,
            duration: Time::ZERO,
            looping: LoopMode::Once,
            rows: Vec::new(),
            grid: TimeGrid::default(),
            snap: true,
            selected: Vec::new(),
            picked: BTreeSet::new(),
            locked: BTreeSet::new(),
            hide_keys: false,
            layers_only: false,
        }
    }
}

/// Whether no animation of `comp` has a key or a marker. An empty one, as a
/// new project has, animates nothing.
pub fn unanimated(comp: &backstage_core::Composition) -> bool {
    comp.animations.values().all(|a| a.tracks.is_empty() && a.markers.is_empty())
}

/// Whether to show only the layers of `comp`, the edited composition: it's
/// `unanimated`, and hasn't shown its timeline since it was opened (then it's
/// `animating`). So deleting its last key, or undoing its first, doesn't take
/// the timeline away.
pub fn layers_only(animating: &mut Option<CompId>, comp: CompId, unanimated: bool) -> bool {
    if !unanimated {
        *animating = Some(comp);
    } else if *animating != Some(comp) {
        *animating = None;
    }
    *animating != Some(comp)
}

impl TimelineModel {
    /// Composition `comp` with `animation` shown, with the same rows as the
    /// outliner ([`visible_rows`]), and the time grid and hidden keys of the
    /// editor's `prefs`.
    pub fn build(
        project: &Project,
        prefs: &EditorPrefs,
        comp: CompId,
        animation: Option<AnimId>,
        expanded: &BTreeSet<NodeId>,
    ) -> Self {
        let mut model = TimelineModel {
            grid: prefs.time_grid,
            snap: prefs.time_snap,
            hide_keys: prefs.hide_keys,
            ..Self::default()
        };
        let Some(comp) = project.compositions.get(&comp) else { return model };
        model.animations = comp.animations.iter().map(|(id, a)| (*id, a.name.clone())).collect();
        model.default = comp.default_animation;
        model.locked = locked_nodes(comp);
        let anim = animation.and_then(|id| Some((id, comp.animations.get(&id)?)));
        if let Some((id, anim)) = anim {
            model.animation = Some(id);
            model.menu = Some(AnimationMenuModel::build(comp, id, anim));
            model.duration = anim.duration;
            model.looping = anim.looping;
        }

        // Property rows go with the key area.
        let keyed = anim.map(|(_, a)| a).filter(|_| !prefs.hide_keys);
        for row in visible_rows(comp, keyed, expanded) {
            let summary = row.has_children && !row.expanded;
            // A collapsed row stands for its whole subtree.
            let nodes = if summary { subtree(comp, row.node) } else { BTreeSet::from([row.node]) };
            let each: Vec<KeyAt> = anim
                .iter()
                .flat_map(|(_, a)| &a.tracks)
                .filter(|t| nodes.contains(&t.node) && row.property.is_none_or(|p| p == t.property))
                .flat_map(|t| t.keys.iter().map(|k| KeyAt::of(t, k.at)))
                .collect();
            let mut keys: Vec<Time> = each.iter().map(|k| k.at).collect();
            keys.sort();
            keys.dedup();
            model.rows.push(Row { node: row.node, property: row.property, keys, each, summary });
        }
        model
    }

    /// What the picker lists: the default is marked.
    fn picker(&self) -> Vec<String> {
        let mark = |id| if self.default == Some(id) { " (default)" } else { "" };
        self.animations.iter().map(|(id, name)| format!("{name}{}", mark(*id))).collect()
    }
}

/// The animation to show: `current` if composition `comp` still has it,
/// else its default animation, else its first.
pub fn pick_animation(project: &Project, comp: CompId, current: Option<AnimId>) -> Option<AnimId> {
    let comp = project.compositions.get(&comp)?;
    current
        .filter(|id| comp.animations.contains_key(id))
        .or(comp.default_animation.filter(|id| comp.animations.contains_key(id)))
        .or_else(|| comp.animations.keys().next().copied())
}

/// A grid line.
#[derive(Debug, Clone, PartialEq)]
pub struct Tick {
    pub x: f64,
    pub time: Time,
    /// On a whole second.
    pub major: bool,
    pub label: Option<String>,
}

/// Maps time to x in the key area (and the ruler over it): the animation's
/// duration fits its width.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    pub width: f64,
    pub duration: Time,
}

impl Layout {
    fn track_w(&self) -> f64 {
        (self.width - START_X - PAD_R).max(1.0)
    }

    fn secs(&self) -> f64 {
        self.duration.as_secs_f64()
    }

    pub fn x_of(&self, t: Time) -> f64 {
        if self.secs() <= 0.0 {
            return START_X;
        }
        START_X + t.as_secs_f64() / self.secs() * self.track_w()
    }

    pub fn time_at(&self, x: f64) -> Time {
        Time::from_secs_f64((x - START_X) / self.track_w() * self.secs())
    }

    /// Grid lines from 0 to the end, thinned to stay at least
    /// `MIN_TICK_SPACING` apart. Whole seconds are major; they're labeled
    /// when there's room.
    pub fn ticks(&self, grid: TimeGrid) -> Vec<Tick> {
        let tps = grid.ticks_per_second.max(1) as i64;
        if self.secs() <= 0.0 {
            return Vec::new();
        }
        let px_per_sec = self.track_w() / self.secs();
        let spacing = px_per_sec / tps as f64;
        let stride = (MIN_TICK_SPACING / spacing).ceil().max(1.0) as i64;
        // Label every Nth second so labels don't collide.
        let label_every =
            [1, 2, 5, 10, 30, 60].into_iter().find(|n| *n as f64 * px_per_sec >= 36.0).unwrap_or(120);
        let last = (self.secs() * tps as f64).floor() as i64;
        let mut ticks = Vec::new();
        let mut i = 0;
        while i <= last {
            let time = Time::from_ratio(i, tps);
            let major = i % tps == 0;
            let label = (major && (i / tps) % label_every == 0).then(|| format!("{}s", i / tps));
            ticks.push(Tick { x: self.x_of(time), time, major, label });
            i += stride;
        }
        ticks
    }
}

/// Where a scrub at `x` puts the playhead: snapped to the grid if snapping
/// is on, and within the animation.
pub fn scrub_time(model: &TimelineModel, layout: &Layout, x: f64) -> Time {
    snapped(model, layout.time_at(x)).clamp(Time::ZERO, model.duration)
}

fn snapped(model: &TimelineModel, t: Time) -> Time {
    if model.snap { model.grid.snap(t) } else { t }
}

/// The keys drawn as one diamond at (`x`, `y`) of the key area, with the rows
/// at `spans`, and their time.
fn keys_at(
    model: &TimelineModel,
    layout: &Layout,
    spans: &[(f64, f64)],
    x: f64,
    y: f64,
) -> Option<(Time, BTreeSet<KeyAt>)> {
    let (row, _) = model.rows.iter().zip(spans).find(|(_, (top, h))| (*top..top + h).contains(&y))?;
    let away = |t: &Time| (layout.x_of(*t) - x).abs();
    let at = row.keys.iter().copied().min_by(|a, b| away(a).total_cmp(&away(b)))?;
    (away(&at) <= KEY_REACH).then(|| (at, row.each.iter().filter(|k| k.at == at).copied().collect()))
}

/// What's picked after a press on the diamond of `keys`. With Shift it's
/// added or dropped; without, it's the only one, unless it's picked already,
/// when a drag moves all of them.
fn pick(picked: &BTreeSet<KeyAt>, keys: &BTreeSet<KeyAt>, shift: bool) -> BTreeSet<KeyAt> {
    match (shift, keys.is_subset(picked)) {
        (true, true) => picked - keys,
        (true, false) => picked | keys,
        (false, true) => picked.clone(),
        (false, false) => keys.clone(),
    }
}

/// How far dragging the key at `grabbed` by `dx` moves the picked keys: it
/// lands on the grid if snapping is on, and none leaves the animation.
fn dragged_by(model: &TimelineModel, layout: &Layout, grabbed: Time, dx: f64) -> Time {
    let to = snapped(model, layout.time_at(layout.x_of(grabbed) + dx));
    let moving = model.picked.iter().filter(|k| !model.locked.contains(&k.node)).map(|k| k.at);
    limited_move(moving, model.duration, to - grabbed)
}

/// A row's diamonds, and whether each is picked, with the picked keys moved by
/// `by`, as a drag shows them.
fn diamonds(model: &TimelineModel, row: &Row, by: Time) -> BTreeMap<Time, bool> {
    let mut diamonds = BTreeMap::new();
    for key in &row.each {
        let picked = model.picked.contains(key);
        let moves = picked && !model.locked.contains(&key.node);
        *diamonds.entry(if moves { key.at + by } else { key.at }).or_insert(false) |= picked;
    }
    diamonds
}

/// The editor's transport: which composition is shown, which animation it
/// plays, and its clock. The stage mirrors it (`ToStage::Transport`).
#[derive(Debug, Clone, PartialEq)]
pub struct Playhead {
    /// The composition shown; `None` is the root.
    pub composition: Option<CompId>,
    pub animation: Option<AnimId>,
    state: PlayState,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PlayState {
    Paused(Time),
    /// The clock read `from` at `since`.
    Playing {
        from: Time,
        since: Instant,
    },
}

impl Playhead {
    /// The root, paused at the start of `animation`.
    pub fn new(animation: Option<AnimId>) -> Self {
        Self { composition: None, animation, state: PlayState::Paused(Time::ZERO) }
    }

    pub fn is_playing(&self) -> bool {
        matches!(self.state, PlayState::Playing { .. })
    }

    /// The root's clock at `now`. It keeps counting past the end; `local`
    /// maps it into the animation.
    pub fn clock(&self, now: Instant) -> Time {
        match self.state {
            PlayState::Paused(t) => t,
            PlayState::Playing { from, since } => {
                let elapsed = now.saturating_duration_since(since);
                from + Time::from_ratio(elapsed.as_nanos() as i64, 1_000_000_000)
            }
        }
    }

    /// The time within `anim` at `now`, looped or ping-ponged exactly as
    /// the stage draws it.
    pub fn local(&self, anim: Option<&Animation>, now: Instant) -> Time {
        match anim {
            Some(anim) => local_time(anim, self.clock(now), Repeat::Natural),
            None => Time::ZERO,
        }
    }

    /// Starts playing from where the playhead is. A play-once animation
    /// sitting at its end, or in its last held pose, starts over.
    pub fn play(&mut self, anim: Option<&Animation>, now: Instant) {
        if self.is_playing() {
            return;
        }
        let mut from = self.local(anim, now);
        if let Some(anim) = anim
            && anim.looping == LoopMode::Once
            && from >= local_time(anim, anim.duration, Repeat::Natural)
        {
            from = Time::ZERO;
        }
        self.state = PlayState::Playing { from, since: now };
    }

    /// Stops where the playhead is, within the animation.
    pub fn pause(&mut self, anim: Option<&Animation>, now: Instant) {
        self.state = PlayState::Paused(self.local(anim, now));
    }

    pub fn toggle(&mut self, anim: Option<&Animation>, now: Instant) {
        if self.is_playing() { self.pause(anim, now) } else { self.play(anim, now) }
    }

    /// Scrubbing: paused at `t`.
    pub fn seek(&mut self, t: Time) {
        self.state = PlayState::Paused(t);
    }

    /// Shows another animation of the same composition, paused at its
    /// start.
    pub fn pick(&mut self, animation: Option<AnimId>) {
        *self = Self { composition: self.composition, ..Self::new(animation) };
    }

    /// Keeps a paused playhead inside `anim`, which may have been made
    /// shorter: whether it had to move.
    pub fn keep_inside(&mut self, anim: &Animation) -> bool {
        let outside = matches!(self.state, PlayState::Paused(t) if t > anim.duration);
        if outside {
            self.state = PlayState::Paused(anim.duration);
        }
        outside
    }

    /// The stage's copy of this transport.
    pub fn message(&self, now: Instant) -> ToStage {
        ToStage::Transport {
            composition: self.composition,
            animation: self.animation,
            time: self.clock(now),
            playing: self.is_playing(),
        }
    }
}

// ---------------------------------------------------------------------------
// GTK

/// What the draw functions read.
#[derive(Default)]
struct Drawn {
    model: TimelineModel,
    playhead: Time,
    /// How far the picked keys are dragged. It stays once they're let go,
    /// until the model has them there.
    moved: Time,
    /// Where the rows were at the last draw, for finding a pressed key.
    spans: Vec<(f64, f64)>,
}

/// What the primary button is doing in the key area.
#[derive(Debug, Clone, PartialEq)]
enum Drag {
    Scrub,
    Keys {
        /// The time of the key that was pressed.
        grabbed: Time,
        /// What was picked then.
        keys: BTreeSet<KeyAt>,
        /// Picked instead if it's let go without moving: a click on one of
        /// several picks just that.
        click: Option<BTreeSet<KeyAt>>,
        moving: bool,
    },
}

pub struct Timeline {
    drawn: Rc<RefCell<Drawn>>,
    playing: bool,
    /// The grid choices in the dropdown (the project's may be extra).
    grids: Vec<u32>,
    /// The key area's width at its last draw, for mapping scrubs (the
    /// ruler uses it too, so a scrollbar beside the keys can't skew it).
    width: Rc<Cell<f64>>,
    area: gtk::DrawingArea,
    drag: Option<Drag>,
    layers: Controller<Layers>,
    menu: Controller<AnimationMenu>,
    /// Set while the view refreshes its widgets, so the signals that
    /// refresh emits (a replaced list resets its dropdown to the first
    /// item) never become edits.
    quiet: Rc<Cell<bool>>,
}

#[derive(Debug)]
pub enum TimelineMsg {
    SetModel(TimelineModel),
    /// Why the animation menu didn't do all that was asked.
    SayAnimation(String),
    SetLayers(LayersModel),
    /// Local time within the shown animation.
    SetPlayhead(Time),
    SetPlaying(bool),
    /// The pointer pressed or dragged at x in the ruler.
    ScrubAt(f64),
    /// The primary button in the key area.
    Press {
        x: f64,
        y: f64,
        shift: bool,
    },
    /// The pointer moved to `x`, `dx` from where it was pressed.
    Drag {
        x: f64,
        dx: f64,
    },
    Release,
    /// Leave the keys where they were: Escape, or the press was taken away.
    CancelDrag,
    /// The secondary button in the key area, there and in the window.
    RightClick {
        x: f64,
        y: f64,
        at: (f32, f32),
    },
    /// Delete or Backspace in the key area.
    DeleteKeys,
    PlayClicked,
    AnimationSelected(u32),
    SnapToggled(bool),
    GridSelected(u32),
    KeysToggled(bool),
    Animate,
    Animation(AnimationAsk),
    Layers(LayersOutput),
}

#[derive(Debug)]
pub enum TimelineOutput {
    Scrub(Time),
    TogglePlay,
    PickAnimation(AnimId),
    /// Add, change, or delete an animation.
    Animation(AnimationAsk),
    SetSnap(bool),
    SetGrid(u32),
    /// Show or hide the key area.
    SetHideKeys(bool),
    /// Show the timeline of a composition that isn't animated yet.
    Animate,
    PickKeys(AnimId, BTreeSet<KeyAt>),
    /// Keys are held, to drag: Escape is theirs (`TimelineMsg::CancelDrag`).
    KeysHeld(bool),
    MoveKeys {
        anim: AnimId,
        keys: BTreeSet<KeyAt>,
        by: Time,
    },
    /// Delete the picked keys.
    DeleteKeys,
    /// Open the picked keys' menu, here in the window.
    KeysMenu {
        at: (f32, f32),
    },
    /// From the outliner.
    Layers(LayersOutput),
}

pub struct TimelineWidgets {
    ruler: gtk::DrawingArea,
    area: gtk::DrawingArea,
    play: gtk::Button,
    animations: gtk::DropDown,
    time: gtk::Label,
    snap: gtk::ToggleButton,
    grid: gtk::DropDown,
    keys: gtk::ToggleButton,
    /// Hidden with the key area.
    timing: [gtk::Widget; 6],
    /// The outliner and the key area.
    body: gtk::Paned,
    title: gtk::Label,
    animate: gtk::Button,
    header: gtk::Paned,
}

/// Reports presses and drags at x on `area` as scrubs.
fn scrub_on(area: &gtk::DrawingArea, sender: &ComponentSender<Timeline>) {
    let drag = gtk::GestureDrag::new();
    let s = sender.clone();
    drag.connect_drag_begin(move |g, x, _| {
        // A number being typed commits, at the time it was typed for.
        if let Some(ruler) = g.widget() {
            commit_typing(&ruler);
        }
        s.input(TimelineMsg::ScrubAt(x));
    });
    let s = sender.clone();
    drag.connect_drag_update(move |g, dx, _| {
        if let Some((x, _)) = g.start_point() {
            s.input(TimelineMsg::ScrubAt(x + dx));
        }
    });
    area.add_controller(drag);
}

/// Reports the primary button's presses and drags in the key area.
fn drag_on(area: &gtk::DrawingArea, sender: &ComponentSender<Timeline>) {
    let drag = gtk::GestureDrag::new();
    let s = sender.clone();
    drag.connect_drag_begin(move |g, x, y| {
        // As the ruler does.
        if let Some(area) = g.widget() {
            commit_typing(&area);
        }
        let shift = g.current_event_state().contains(gtk::gdk::ModifierType::SHIFT_MASK);
        s.input(TimelineMsg::Press { x, y, shift });
    });
    let s = sender.clone();
    drag.connect_drag_update(move |g, dx, _| {
        if let Some((x, _)) = g.start_point() {
            s.input(TimelineMsg::Drag { x: x + dx, dx });
        }
    });
    let s = sender.clone();
    drag.connect_drag_end(move |_, _, _| s.input(TimelineMsg::Release));
    // Before the end that follows it, which then has nothing to finish.
    let s = sender.clone();
    drag.connect_cancel(move |_, _| s.input(TimelineMsg::CancelDrag));
    area.add_controller(drag);
}

pub(crate) fn theme_palette(widget: &impl IsA<gtk::Widget>) -> &'static Palette {
    let fg = widget.as_ref().color();
    palette_for((fg.red() as f64, fg.green() as f64, fg.blue() as f64))
}

impl SimpleComponent for Timeline {
    type Init = DeleteKey;
    type Input = TimelineMsg;
    type Output = TimelineOutput;
    type Root = gtk::Box;
    type Widgets = TimelineWidgets;

    fn init_root() -> Self::Root {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("backstage-panel");
        root
    }

    fn init(delete_key: DeleteKey, root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        // The key area follows the outliner's row positions, so the
        // outliner redraws it whenever it rebuilds its rows (a rename's
        // entry, say, can shift the rows below without resizing anything).
        let area = gtk::DrawingArea::new();
        // Pressing a key takes the focus, so Delete is for keys then.
        area.set_focusable(true);
        let (s, drawn) = (sender.clone(), Rc::<RefCell<Drawn>>::default());
        delete_key.connect(
            &area,
            || true,
            move |repeat, _| {
                if !repeat {
                    s.input(TimelineMsg::DeleteKeys)
                }
            },
        );
        let a = area.clone();
        let layers = Layers::builder()
            .launch((Box::new(move || a.queue_draw()), delete_key))
            .forward(sender.input_sender(), TimelineMsg::Layers);
        let menu = AnimationMenu::builder().launch(()).forward(sender.input_sender(), TimelineMsg::Animation);
        let model = Timeline {
            drawn,
            playing: false,
            grids: GRID_CHOICES.to_vec(),
            width: Rc::default(),
            area: area.clone(),
            drag: None,
            layers,
            menu,
            quiet: Rc::default(),
        };

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar.set_margin_start(8);
        bar.set_margin_end(8);
        bar.set_margin_top(4);
        bar.set_margin_bottom(4);
        let title = gtk::Label::new(Some("Timeline"));
        title.add_css_class("backstage-panel-title");
        title.set_hexpand(true);
        title.set_xalign(0.0);
        let animate = gtk::Button::with_label("Animate");
        animate.set_tooltip_text(Some("Show the timeline, to animate these layers"));
        let s = sender.clone();
        animate.connect_clicked(move |_| s.input(TimelineMsg::Animate));
        let keys = gtk::ToggleButton::with_label("Keys");
        keys.set_tooltip_text(Some("Show the keys beside the layers"));
        // Each widget's signal is dropped while the view refreshes it.
        let (s, q) = (sender.clone(), model.quiet.clone());
        keys.connect_toggled(move |b| {
            if !q.get() {
                s.input(TimelineMsg::KeysToggled(b.is_active()))
            }
        });
        let play = gtk::Button::from_icon_name("media-playback-start-symbolic");
        play.set_tooltip_text(Some("Play (Enter)"));
        let s = sender.clone();
        play.connect_clicked(move |_| s.input(TimelineMsg::PlayClicked));
        let animations = gtk::DropDown::from_strings(&[]);
        animations.set_tooltip_text(Some("Animation"));
        // Its menu beside it stays put for all but long names, and those are
        // shortened.
        animations.set_width_request(170);
        animations.set_factory(Some(&short_names(false)));
        animations.set_list_factory(Some(&short_names(true)));
        let (s, q) = (sender.clone(), model.quiet.clone());
        animations.connect_selected_notify(move |d| {
            if !q.get() {
                s.input(TimelineMsg::AnimationSelected(d.selected()))
            }
        });
        let time = gtk::Label::new(None);
        time.add_css_class("backstage-timeline-time");
        time.set_hexpand(true);
        time.set_xalign(0.0);
        let snap = gtk::ToggleButton::with_label("Snap");
        snap.set_tooltip_text(Some("Snap the playhead and moved keys to the time grid"));
        let (s, q) = (sender.clone(), model.quiet.clone());
        snap.connect_toggled(move |b| {
            if !q.get() {
                s.input(TimelineMsg::SnapToggled(b.is_active()))
            }
        });
        let grid = gtk::DropDown::from_strings(&[]);
        grid.set_tooltip_text(Some("Time grid"));
        let (s, q) = (sender.clone(), model.quiet.clone());
        grid.connect_selected_notify(move |d| {
            if !q.get() {
                s.input(TimelineMsg::GridSelected(d.selected()))
            }
        });
        for w in [
            title.upcast_ref::<gtk::Widget>(),
            animate.upcast_ref(),
            keys.upcast_ref(),
            play.upcast_ref(),
            animations.upcast_ref(),
            model.menu.widget().upcast_ref(),
            time.upcast_ref(),
            snap.upcast_ref(),
            grid.upcast_ref(),
        ] {
            bar.append(w);
        }

        // Header: a label over the outliner, the ruler over the keys.
        let heading = gtk::Label::new(Some("Layers"));
        heading.set_xalign(0.0);
        heading.set_margin_start(8);
        heading.add_css_class("dim-label");
        let ruler = gtk::DrawingArea::new();
        ruler.set_content_height(RULER_H as i32);
        ruler.set_hexpand(true);
        let (drawn, width) = (model.drawn.clone(), model.width.clone());
        ruler.set_draw_func(move |ruler, cr, w, h| {
            let width = if width.get() > 0.0 { width.get() } else { w as f64 };
            let _ = draw_ruler(cr, &drawn.borrow(), theme_palette(ruler), width, h as f64);
        });
        scrub_on(&ruler, &sender);
        let header = gtk::Paned::new(gtk::Orientation::Horizontal);
        header.set_start_child(Some(&heading));
        header.set_end_child(Some(&ruler));

        // Body: the outliner and the keys share one scroller, so their rows
        // scroll together; the keys follow the outliner's row positions.
        let list = model.layers.widget().clone();
        area.set_hexpand(true);
        area.set_vexpand(true);
        let (drawn, last_width, rows) = (model.drawn.clone(), model.width.clone(), list.clone());
        area.set_draw_func(move |area, cr, width, height| {
            last_width.set(width as f64);
            let spans = row_spans(&rows, area, drawn.borrow().model.rows.len());
            let _ = draw_keys(cr, &drawn.borrow(), theme_palette(area), &spans, width as f64, height as f64);
            drawn.borrow_mut().spans = spans;
        });
        drag_on(&area, &sender);
        let (a, s) = (area.clone(), sender.clone());
        context_menu::on_right_click(&area, move |x, y| {
            s.input(TimelineMsg::RightClick { x, y, at: context_menu::in_window(&a, x, y) });
        });
        let body = gtk::Paned::new(gtk::Orientation::Horizontal);
        body.set_start_child(Some(&list));
        body.set_end_child(Some(&area));
        body.set_vexpand(true);
        for paned in [&header, &body] {
            paned.set_position(OUTLINER_W);
            paned.add_css_class("backstage-timeline-split");
            paned.set_shrink_start_child(false);
            paned.set_resize_start_child(false);
        }
        body.bind_property("position", &header, "position").bidirectional().build();
        // The ruler reads the key area's width, and paints before it: take
        // the new width here, at layout, so both paint at it.
        let (r, last_width) = (ruler.clone(), model.width.clone());
        area.connect_resize(move |_, w, _| {
            last_width.set(w as f64);
            r.queue_draw();
        });
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        // The viewport scrolls to what takes the focus, such as an outliner
        // row. The key area is as tall as all the rows, so scrolling to it
        // would take the pressed key out from under the pointer.
        let viewport = gtk::Viewport::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        viewport.set_child(Some(&body));
        viewport.set_scroll_to_focus(true);
        let focus = gtk::EventControllerFocus::new();
        let v = viewport.clone();
        focus.connect_enter(move |_| v.set_scroll_to_focus(false));
        let v = viewport.clone();
        focus.connect_leave(move |_| v.set_scroll_to_focus(true));
        area.add_controller(focus);
        scroller.set_child(Some(&viewport));
        scroller.set_vexpand(true);

        root.append(&bar);
        root.append(&header);
        root.append(&scroller);
        let timing = [
            play.clone().upcast(),
            animations.clone().upcast(),
            model.menu.widget().clone().upcast(),
            time.clone().upcast(),
            snap.clone().upcast(),
            grid.clone().upcast(),
        ];
        let widgets = TimelineWidgets {
            ruler,
            area,
            play,
            animations,
            time,
            snap,
            grid,
            keys,
            timing,
            body,
            title,
            animate,
            header,
        };
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: TimelineMsg, sender: ComponentSender<Self>) {
        let Some(msg) = self.key_input(msg, &sender) else { return };
        let mut drawn = self.drawn.borrow_mut();
        match msg {
            TimelineMsg::SetModel(model) => {
                if !self.grids.contains(&model.grid.ticks_per_second) {
                    self.grids = GRID_CHOICES.to_vec();
                    self.grids.push(model.grid.ticks_per_second);
                }
                let held = self.drag.is_some();
                self.drag = kept_drag(self.drag.take(), &drawn.model, &model);
                if held && self.drag.is_none() {
                    let _ = sender.output(TimelineOutput::KeysHeld(false));
                }
                self.menu.emit(AnimationMenuMsg::Show(model.menu.clone()));
                drawn.model = model;
                match &self.drag {
                    // The app may not have heard of the press yet.
                    Some(Drag::Keys { keys, .. }) => drawn.model.picked = keys.clone(),
                    _ => drawn.moved = Time::ZERO,
                }
            }
            TimelineMsg::SayAnimation(why) => self.menu.emit(AnimationMenuMsg::Say(why)),
            TimelineMsg::SetLayers(model) => self.layers.emit(LayersMsg::SetModel(model)),
            TimelineMsg::SetPlayhead(t) => drawn.playhead = t,
            TimelineMsg::SetPlaying(playing) => self.playing = playing,
            TimelineMsg::ScrubAt(x) => {
                let layout = Layout { width: self.width.get(), duration: drawn.model.duration };
                if drawn.model.animation.is_some() {
                    let t = scrub_time(&drawn.model, &layout, x);
                    drawn.playhead = t;
                    self.playing = false;
                    let _ = sender.output(TimelineOutput::Scrub(t));
                }
            }
            TimelineMsg::PlayClicked => {
                let _ = sender.output(TimelineOutput::TogglePlay);
            }
            TimelineMsg::AnimationSelected(i) => {
                if let Some((id, _)) = drawn.model.animations.get(i as usize)
                    && drawn.model.animation != Some(*id)
                {
                    let _ = sender.output(TimelineOutput::PickAnimation(*id));
                }
            }
            TimelineMsg::SnapToggled(on) => {
                if on != drawn.model.snap {
                    let _ = sender.output(TimelineOutput::SetSnap(on));
                }
            }
            TimelineMsg::GridSelected(i) => {
                if let Some(&tps) = self.grids.get(i as usize)
                    && tps != drawn.model.grid.ticks_per_second
                {
                    let _ = sender.output(TimelineOutput::SetGrid(tps));
                }
            }
            TimelineMsg::Animate => {
                let _ = sender.output(TimelineOutput::Animate);
            }
            TimelineMsg::KeysToggled(shown) => {
                if shown == drawn.model.hide_keys {
                    let _ = sender.output(TimelineOutput::SetHideKeys(!shown));
                }
            }
            TimelineMsg::Animation(ask) => {
                let _ = sender.output(TimelineOutput::Animation(ask));
            }
            TimelineMsg::Layers(out) => {
                let _ = sender.output(TimelineOutput::Layers(out));
            }
            // `key_input`'s.
            TimelineMsg::Press { .. }
            | TimelineMsg::Drag { .. }
            | TimelineMsg::Release
            | TimelineMsg::CancelDrag
            | TimelineMsg::RightClick { .. }
            | TimelineMsg::DeleteKeys => {}
        }
    }

    fn update_view(&self, widgets: &mut Self::Widgets, _sender: ComponentSender<Self>) {
        let drawn = self.drawn.borrow();
        let model = &drawn.model;
        self.quiet.set(true);

        widgets.play.set_icon_name(if self.playing {
            "media-playback-pause-symbolic"
        } else {
            "media-playback-start-symbolic"
        });
        widgets.play.set_tooltip_text(Some(if self.playing { "Pause (Enter)" } else { "Play (Enter)" }));
        widgets.play.set_sensitive(model.animation.is_some());

        // Rebuilding the lists re-selects: `quiet` keeps that from editing.
        let names = model.picker();
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        if list_strings(&widgets.animations) != names {
            widgets.animations.set_model(Some(&gtk::StringList::new(&names)));
        }
        let selected = model.animations.iter().position(|(id, _)| Some(*id) == model.animation);
        widgets.animations.set_selected(selected.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
        widgets.animations.set_sensitive(!names.is_empty());

        let grid_names: Vec<String> = self.grids.iter().map(|t| format!("{t}/s")).collect();
        let grid_refs: Vec<&str> = grid_names.iter().map(String::as_str).collect();
        if list_strings(&widgets.grid) != grid_refs {
            widgets.grid.set_model(Some(&gtk::StringList::new(&grid_refs)));
        }
        if let Some(i) = self.grids.iter().position(|&t| t == model.grid.ticks_per_second) {
            widgets.grid.set_selected(i as u32);
        }
        widgets.snap.set_active(model.snap);

        let only = model.layers_only;
        widgets.title.set_label(if only { "Layers" } else { "Timeline" });
        widgets.title.set_hexpand(only);
        widgets.animate.set_visible(only);
        widgets.header.set_visible(!only);
        widgets.keys.set_visible(!only);
        widgets.keys.set_active(!model.hide_keys);
        let shown = !model.hide_keys && !only;
        widgets.ruler.set_visible(shown);
        widgets.area.set_visible(shown);
        for w in &widgets.timing {
            w.set_visible(shown);
        }
        // Hidden, the outliner keeps its column's width rather than
        // stretching its flags across the panel, away from the names.
        let list = self.layers.widget();
        list.set_halign(if shown || only { gtk::Align::Fill } else { gtk::Align::Start });
        list.set_width_request(if shown || only { -1 } else { widgets.body.position() });
        widgets.time.set_label(&if model.animation.is_some() {
            format!("{:.2} s / {:.2} s", drawn.playhead.as_secs_f64(), model.duration.as_secs_f64())
        } else {
            "No animations".to_owned()
        });
        widgets.ruler.queue_draw();
        widgets.area.queue_draw();
        self.quiet.set(false);
    }
}

impl Timeline {
    /// Handles input in the key area. Gives back what's left to do: a scrub,
    /// or a message that's none of it.
    fn key_input(&mut self, msg: TimelineMsg, sender: &ComponentSender<Self>) -> Option<TimelineMsg> {
        let output = |out| {
            let _ = sender.output(out);
        };
        let mut drawn = self.drawn.borrow_mut();
        let layout = Layout { width: self.width.get(), duration: drawn.model.duration };
        match msg {
            TimelineMsg::Press { x, y, shift } => {
                let anim = drawn.model.animation?;
                drawn.moved = Time::ZERO;
                let Some((grabbed, keys)) = keys_at(&drawn.model, &layout, &drawn.spans, x, y) else {
                    self.drag = Some(Drag::Scrub);
                    if !drawn.model.picked.is_empty() {
                        drawn.model.picked.clear();
                        output(TimelineOutput::PickKeys(anim, BTreeSet::new()));
                    }
                    return Some(TimelineMsg::ScrubAt(x));
                };
                let picked = pick(&drawn.model.picked, &keys, shift);
                output(TimelineOutput::PickKeys(anim, picked.clone()));
                // Shift may have dropped it: then there's nothing to drag.
                self.drag = keys.is_subset(&picked).then(|| Drag::Keys {
                    grabbed,
                    click: (!shift && picked != keys).then_some(keys),
                    keys: picked.clone(),
                    moving: false,
                });
                if self.drag.is_some() {
                    output(TimelineOutput::KeysHeld(true));
                }
                drawn.model.picked = picked;
                // Taking the focus can run handlers that draw.
                drop(drawn);
                self.area.grab_focus();
            }
            TimelineMsg::Drag { x, dx } => match &mut self.drag {
                Some(Drag::Scrub) => return Some(TimelineMsg::ScrubAt(x)),
                Some(Drag::Keys { grabbed, moving, .. }) => {
                    *moving |= dx.abs() >= DRAG_START;
                    if *moving {
                        let by = dragged_by(&drawn.model, &layout, *grabbed, dx);
                        drawn.moved = by;
                    }
                }
                None => {}
            },
            TimelineMsg::Release => {
                let Some(Drag::Keys { keys, click, moving, .. }) = self.drag.take() else { return None };
                output(TimelineOutput::KeysHeld(false));
                let anim = drawn.model.animation?;
                if moving {
                    // Locked keys don't move, and the app says why.
                    let stuck = keys.iter().all(|k| drawn.model.locked.contains(&k.node));
                    if stuck || drawn.moved != Time::ZERO {
                        output(TimelineOutput::MoveKeys { anim, keys, by: drawn.moved });
                    }
                } else if let Some(click) = click {
                    drawn.model.picked = click.clone();
                    output(TimelineOutput::PickKeys(anim, click));
                }
            }
            TimelineMsg::CancelDrag => {
                if let Some(Drag::Keys { .. }) = self.drag.take() {
                    output(TimelineOutput::KeysHeld(false));
                }
                drawn.moved = Time::ZERO;
            }
            TimelineMsg::RightClick { x, y, at } => {
                let anim = drawn.model.animation?;
                if self.drag.is_some() {
                    return None;
                }
                let (_, keys) = keys_at(&drawn.model, &layout, &drawn.spans, x, y)?;
                let picked = pick(&drawn.model.picked, &keys, false);
                drawn.model.picked = picked.clone();
                output(TimelineOutput::PickKeys(anim, picked));
                output(TimelineOutput::KeysMenu { at });
                drop(drawn);
                self.area.grab_focus();
            }
            TimelineMsg::DeleteKeys => output(TimelineOutput::DeleteKeys),
            other => return Some(other),
        }
        None
    }
}

/// `drag` once `new` replaces the model `old`: keys are let go if one is gone,
/// or can't move as it could.
fn kept_drag(drag: Option<Drag>, old: &TimelineModel, new: &TimelineModel) -> Option<Drag> {
    let same = |m: &TimelineModel| (m.animation, m.duration);
    let changed = same(old) != same(new) || old.locked != new.locked;
    let there = |key: &KeyAt| new.rows.iter().any(|row| row.each.contains(key));
    drag.filter(|drag| match drag {
        Drag::Scrub => true,
        Drag::Keys { keys, .. } => !changed && keys.iter().all(there),
    })
}

/// Where each of the outliner's first `n` rows sits in `area`, top and
/// height: the keys line up with whatever height the theme gives rows.
fn row_spans(list: &gtk::ListBox, area: &gtk::DrawingArea, n: usize) -> Vec<(f64, f64)> {
    (0..n)
        .map_while(|i| {
            let row = list.row_at_index(i as i32)?;
            let b = row.compute_bounds(area)?;
            Some((b.y() as f64, b.height() as f64))
        })
        .collect()
}

/// Shows a dropdown's strings, long ones shortened in the middle, which keeps
/// "(default)". In its list, the chosen one has a check mark (`check`).
fn short_names(check: bool) -> gtk::SignalListItemFactory {
    let factory = gtk::SignalListItemFactory::new();
    factory.connect_setup(move |_, item| {
        let Some(item) = item.downcast_ref::<gtk::ListItem>() else { return };
        let name = gtk::Label::new(None);
        name.set_xalign(0.0);
        name.set_hexpand(true);
        name.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        name.set_max_width_chars(if check { 40 } else { 24 });
        item.property_expression("item").chain_property::<gtk::StringObject>("string").bind(
            &name,
            "label",
            gtk::Widget::NONE,
        );
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.append(&name);
        if check {
            let mark = gtk::Image::from_icon_name("object-select-symbolic");
            item.bind_property("selected", &mark, "opacity")
                .transform_to(|_, on: bool| Some(if on { 1.0 } else { 0.0 }))
                .sync_create()
                .build();
            row.append(&mark);
        }
        item.set_child(Some(&row));
    });
    factory
}

pub(crate) fn list_strings(dropdown: &gtk::DropDown) -> Vec<String> {
    let Some(list) = dropdown.model().and_downcast::<gtk::StringList>() else { return Vec::new() };
    (0..list.n_items()).filter_map(|i| list.string(i)).map(|s| s.to_string()).collect()
}

pub(crate) type Rgb = (f64, f64, f64);

/// The timeline's colours for a light or a dark theme. The playhead and the
/// selection look the same in both.
#[derive(Debug, PartialEq)]
pub struct Palette {
    pub(crate) background: Rgb,
    pub(crate) name_column: Rgb,
    pub(crate) major_tick: Rgb,
    pub(crate) minor_tick: Rgb,
    pub(crate) label: Rgb,
    end: Rgb,
    pub(crate) separator: Rgb,
    key_span: Rgb,
    key: Rgb,
    summary_key: Rgb,
    picked_key: Rgb,
}

impl Palette {
    pub const DARK: Palette = Palette {
        background: (0.16, 0.16, 0.18),
        name_column: (0.19, 0.19, 0.21),
        major_tick: (0.34, 0.34, 0.38),
        minor_tick: (0.23, 0.23, 0.26),
        label: (0.65, 0.65, 0.7),
        end: (0.5, 0.5, 0.56),
        separator: (0.28, 0.28, 0.31),
        key_span: (0.35, 0.55, 0.85),
        key: (0.9, 0.9, 0.95),
        summary_key: (0.6, 0.6, 0.66),
        picked_key: (1.0, 0.7, 0.2),
    };
    pub const LIGHT: Palette = Palette {
        background: (0.97, 0.97, 0.98),
        name_column: (0.92, 0.92, 0.93),
        major_tick: (0.7, 0.7, 0.74),
        minor_tick: (0.87, 0.87, 0.89),
        label: (0.35, 0.35, 0.4),
        end: (0.5, 0.5, 0.56),
        separator: (0.82, 0.82, 0.85),
        key_span: (0.35, 0.55, 0.85),
        key: (0.15, 0.15, 0.2),
        summary_key: (0.5, 0.5, 0.56),
        picked_key: (0.85, 0.42, 0.0),
    };
}

/// Picks the palette from the theme's text colour: light text means a dark
/// theme.
pub fn palette_for(fg: Rgb) -> &'static Palette {
    let luminance = 0.2126 * fg.0 + 0.7152 * fg.1 + 0.0722 * fg.2;
    if luminance > 0.5 { &Palette::DARK } else { &Palette::LIGHT }
}

pub(crate) fn rgb(cr: &gtk::cairo::Context, (r, g, b): Rgb) {
    cr.set_source_rgb(r, g, b);
}

/// The ruler: tick marks, whole-second labels, and the playhead's head.
fn draw_ruler(
    cr: &gtk::cairo::Context,
    drawn: &Drawn,
    pal: &Palette,
    width: f64,
    height: f64,
) -> Result<(), gtk::cairo::Error> {
    let model = &drawn.model;
    let layout = Layout { width, duration: model.duration };
    rgb(cr, pal.name_column);
    cr.paint()?;
    cr.set_font_size(11.0);
    cr.set_line_width(1.0);
    for tick in layout.ticks(model.grid) {
        let x = tick.x.floor() + 0.5;
        rgb(cr, if tick.major { pal.major_tick } else { pal.minor_tick });
        cr.move_to(x, if tick.major { height - 8.0 } else { height - 4.0 });
        cr.line_to(x, height);
        cr.stroke()?;
        if let Some(label) = &tick.label {
            rgb(cr, pal.label);
            cr.move_to(x + 3.0, height - 9.0);
            cr.show_text(label)?;
        }
    }
    rgb(cr, pal.separator);
    cr.move_to(0.0, height - 0.5);
    cr.line_to(width, height - 0.5);
    cr.stroke()?;
    if model.animation.is_some() {
        let x = layout.x_of(drawn.playhead).floor() + 0.5;
        cr.set_source_rgb(0.95, 0.25, 0.3);
        cr.rectangle(x - 4.0, 2.0, 8.0, height - 6.0);
        cr.fill()?;
        cr.move_to(x, height - 4.0);
        cr.line_to(x, height);
        cr.stroke()?;
    }
    Ok(())
}

/// The key area: grid lines, each row's keys at `spans` (the outliner's
/// rows), the selection, the end of the animation, and the playhead.
fn draw_keys(
    cr: &gtk::cairo::Context,
    drawn: &Drawn,
    pal: &Palette,
    spans: &[(f64, f64)],
    width: f64,
    height: f64,
) -> Result<(), gtk::cairo::Error> {
    let model = &drawn.model;
    let layout = Layout { width, duration: model.duration };
    rgb(cr, pal.background);
    cr.paint()?;
    cr.set_line_width(1.0);

    for tick in layout.ticks(model.grid) {
        let x = tick.x.floor() + 0.5;
        rgb(cr, if tick.major { pal.major_tick } else { pal.minor_tick });
        cr.move_to(x, 0.0);
        cr.line_to(x, height);
        cr.stroke()?;
    }
    if model.animation.is_some() {
        let x = layout.x_of(model.duration).floor() + 0.5;
        rgb(cr, pal.end);
        cr.move_to(x, 0.0);
        cr.line_to(x, height);
        cr.stroke()?;
    }

    for (row, &(y, h)) in model.rows.iter().zip(spans) {
        if row.property.is_none() && model.selected.contains(&row.node) {
            cr.set_source_rgba(0.25, 0.45, 0.8, 0.45);
            cr.rectangle(0.0, y, width, h);
            cr.fill()?;
        }
        rgb(cr, pal.separator);
        cr.move_to(0.0, (y + h).floor() - 0.5);
        cr.line_to(width, (y + h).floor() - 0.5);
        cr.stroke()?;
        let diamonds = diamonds(model, row, drawn.moved);
        if let (Some((first, _)), Some((last, _))) = (diamonds.first_key_value(), diamonds.last_key_value()) {
            cr.set_source_rgba(pal.key_span.0, pal.key_span.1, pal.key_span.2, 0.35);
            cr.rectangle(layout.x_of(*first), y + 4.0, layout.x_of(*last) - layout.x_of(*first), h - 8.0);
            cr.fill()?;
        }
        for (&key, &picked) in &diamonds {
            // A collapsed row's keys stand for its subtree: dimmer.
            rgb(
                cr,
                match (picked, row.summary) {
                    (true, _) => pal.picked_key,
                    (_, true) => pal.summary_key,
                    _ => pal.key,
                },
            );
            let r = if picked { KEY_R + 1.0 } else { KEY_R };
            let (x, cy) = (layout.x_of(key), y + h / 2.0);
            cr.move_to(x, cy - r);
            cr.line_to(x + r, cy);
            cr.line_to(x, cy + r);
            cr.line_to(x - r, cy);
            cr.close_path();
            cr.fill()?;
        }
    }

    if model.animation.is_some() {
        let x = layout.x_of(drawn.playhead).floor() + 0.5;
        cr.set_source_rgb(0.95, 0.25, 0.3);
        cr.move_to(x, 0.0);
        cr.line_to(x, height);
        cr.stroke()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};
    use std::time::Duration;

    /// Everything expanded, as a document starts, with default prefs.
    fn build(project: &Project, anim: Option<AnimId>) -> TimelineModel {
        build_with(project, &EditorPrefs::default(), anim)
    }

    fn build_with(project: &Project, prefs: &EditorPrefs, anim: Option<AnimId>) -> TimelineModel {
        TimelineModel::build(
            project,
            prefs,
            project.home(),
            anim,
            &crate::tree::expandable(project.home_composition().unwrap()),
        )
    }

    fn secs(num: i64, den: i64) -> Time {
        Time::from_ratio(num, den)
    }

    #[test]
    fn rows_follow_the_tree_with_the_animations_keys() {
        let project = sample::bounce();
        let model = build(&project, Some(STAGE_MAIN));
        let main = &project.compositions[&STAGE].animations[&STAGE_MAIN];
        assert_eq!(model.animations, [(STAGE_MAIN, "main".to_owned())]);
        assert_eq!(
            (model.animation, model.duration, model.looping),
            (Some(STAGE_MAIN), main.duration, main.looping)
        );

        let root = project.compositions[&STAGE].root_node().unwrap();
        let ids: Vec<_> = model.rows.iter().map(|r| r.node).collect();
        let front_first: Vec<_> = root.children.iter().rev().copied().collect();
        assert_eq!(ids, front_first, "the front layer at the top");
        for row in &model.rows {
            let mut expected: Vec<Time> = main
                .tracks
                .iter()
                .filter(|t| t.node == row.node)
                .flat_map(|t| t.keys.iter().map(|k| k.at))
                .collect();
            expected.sort();
            expected.dedup();
            assert_eq!(row.keys, expected, "{}", row.node);
        }
        assert!(model.rows.iter().any(|r| !r.keys.is_empty()), "the sample animates something");
        assert!(model.rows.iter().any(|r| r.keys.is_empty()), "and leaves something alone");
    }

    #[test]
    fn nested_nodes_are_indented_and_missing_animations_show_no_keys() {
        let mut project = sample::bounce();
        project.director = backstage_core::Project::director_for(BALL, &project.compositions);
        let model = build(&project, Some(BALL_SQUASH));
        assert_eq!(model.animations.len(), 2);
        assert_eq!(model.rows.iter().map(|r| r.node).collect::<Vec<_>>(), [BALL_BODY]);
        let squash = &project.compositions[&BALL].animations[&BALL_SQUASH];
        assert_eq!(model.duration, squash.duration);

        let model = build(&project, Some(STAGE_MAIN));
        assert_eq!(model.animation, None, "not an animation of this composition");
        assert!(model.rows.iter().all(|r| r.keys.is_empty()));

        let mut project = sample::bounce();
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        let ground = stage.nodes.get_mut(&GROUND).unwrap();
        ground.children = vec![EYES];
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.retain(|&n| n != EYES);
        let model = build(&project, Some(STAGE_MAIN));
        let nodes: Vec<_> = model.rows.iter().map(|r| r.node).collect();
        assert_eq!(nodes[nodes.len() - 2..], [GROUND, EYES], "a child follows its parent");
    }

    #[test]
    fn a_composition_without_keys_or_markers_isnt_animated() {
        let mut project = backstage_core::Project::blank();
        let home = project.home();
        let comp = project.compositions.get_mut(&home).unwrap();
        assert!(unanimated(comp), "its animation is empty");
        let animation = comp.animations.values_mut().next().unwrap();
        animation.markers.push(backstage_core::animation::Marker { at: Time::ZERO, name: "start".into() });
        assert!(!unanimated(comp), "a marker counts");
        comp.animations.clear();
        assert!(unanimated(comp));
        assert!(!unanimated(&sample::bounce().compositions[&STAGE]));
    }

    #[test]
    fn the_timeline_stays_until_another_composition_is_opened() {
        let mut animating = None;
        assert!(layers_only(&mut animating, STAGE, true));
        assert!(!layers_only(&mut animating, STAGE, false), "its first key");
        assert!(!layers_only(&mut animating, STAGE, true), "that undone");
        assert!(layers_only(&mut animating, BALL, true));
        assert!(layers_only(&mut animating, STAGE, true), "opened again");
        animating = Some(STAGE);
        assert!(!layers_only(&mut animating, STAGE, true), "Animate");
    }

    #[test]
    fn hiding_the_keys_follows_the_editors_prefs() {
        let project = sample::bounce();
        assert!(!build(&project, Some(STAGE_MAIN)).hide_keys, "keys show by default");
        let prefs = EditorPrefs { hide_keys: true, ..Default::default() };
        let model = build_with(&project, &prefs, Some(STAGE_MAIN));
        assert!(model.hide_keys);
        assert!(model.rows.iter().any(|r| !r.keys.is_empty()), "the rows keep their keys");
    }

    #[test]
    fn any_composition_can_be_shown() {
        let project = sample::bounce();
        let ball = &project.compositions[&BALL];
        let model = TimelineModel::build(
            &project,
            &EditorPrefs::default(),
            BALL,
            Some(BALL_SQUASH),
            &crate::tree::expandable(ball),
        );
        assert_eq!(model.animations.len(), 2);
        assert_eq!(model.rows.iter().map(|r| r.node).collect::<Vec<_>>(), [BALL_BODY]);
        assert_eq!(model.duration, ball.animations[&BALL_SQUASH].duration);
        assert_eq!(pick_animation(&project, BALL, None), Some(BALL_BOUNCE), "Ball's default");
        assert_eq!(pick_animation(&project, BALL, Some(STAGE_MAIN)), Some(BALL_BOUNCE), "not Ball's");

        let mut playhead = Playhead::new(Some(BALL_BOUNCE));
        playhead.composition = Some(BALL);
        playhead.pick(Some(BALL_SQUASH));
        assert_eq!(playhead.composition, Some(BALL), "picking keeps the composition");
        assert!(matches!(
            playhead.message(Instant::now()),
            ToStage::Transport { composition: Some(BALL), .. }
        ));
    }

    #[test]
    fn the_picked_animation_falls_back_to_the_default_then_the_first() {
        let mut project = sample::bounce();
        assert_eq!(pick_animation(&project, STAGE, Some(STAGE_MAIN)), Some(STAGE_MAIN));
        assert_eq!(pick_animation(&project, STAGE, Some(BALL_BOUNCE)), Some(STAGE_MAIN), "not the root's");
        assert_eq!(pick_animation(&project, STAGE, None), Some(STAGE_MAIN));
        project.compositions.get_mut(&STAGE).unwrap().default_animation = None;
        assert_eq!(pick_animation(&project, STAGE, None), Some(STAGE_MAIN), "first");
        project.compositions.get_mut(&STAGE).unwrap().animations.clear();
        assert_eq!(pick_animation(&project, STAGE, None), None);
    }

    #[test]
    fn collapsed_rows_summarize_their_subtree_and_the_timeline_mirrors_the_tree() {
        use crate::tree::tests::{GROUP, grouped};
        let project = grouped();
        let comp = &project.compositions[&STAGE];
        let open = TimelineModel::build(
            &project,
            &EditorPrefs::default(),
            STAGE,
            Some(STAGE_MAIN),
            &BTreeSet::from([GROUP]),
        );
        let rows = visible_rows(comp, comp.animations.get(&STAGE_MAIN), &BTreeSet::from([GROUP]));
        assert_eq!(
            open.rows.iter().map(|r| (r.node, r.summary)).collect::<Vec<_>>(),
            rows.iter().map(|r| (r.node, r.has_children && !r.expanded)).collect::<Vec<_>>(),
            "one row per outliner row"
        );
        assert_eq!(open.rows[2].node, GROUP);
        assert!(open.rows[2].keys.is_empty(), "the group itself has no keys");

        // Key the ground, then collapse its group: the group's row shows it.
        let mut project = project;
        let anim = project.compositions.get_mut(&STAGE).unwrap().animations.get_mut(&STAGE_MAIN).unwrap();
        anim.tracks.push(backstage_core::Track {
            node: GROUND,
            property: backstage_core::Property::Y,
            keys: vec![backstage_core::Key::new(
                secs(1, 2),
                backstage_core::Value::Number(1.0),
                Default::default(),
            )],
        });
        let closed = TimelineModel::build(
            &project,
            &EditorPrefs::default(),
            STAGE,
            Some(STAGE_MAIN),
            &BTreeSet::new(),
        );
        assert_eq!(closed.rows.len(), 3);
        assert_eq!((closed.rows[2].node, closed.rows[2].summary), (GROUP, true));
        assert_eq!(closed.rows[2].keys, [secs(1, 2)]);
    }

    #[test]
    fn a_propertys_row_has_only_its_keys_and_goes_with_the_key_area() {
        use backstage_core::{Key, Property, Track, Value};
        let mut project = sample::bounce();
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        let animation = stage.animations.get_mut(&STAGE_MAIN).unwrap();
        let key = Key::new(secs(1, 1), Value::Number(0.5), Default::default());
        animation.tracks.push(Track { node: SYNCED_BALL, property: Property::Opacity, keys: vec![key] });
        let x = animation.track(SYNCED_BALL, Property::X).unwrap().keys.len();
        let build = |hide_keys| {
            let prefs = EditorPrefs { hide_keys, ..EditorPrefs::default() };
            TimelineModel::build(&project, &prefs, STAGE, Some(STAGE_MAIN), &BTreeSet::from([SYNCED_BALL]))
        };
        let rows: Vec<_> = build(false)
            .rows
            .into_iter()
            .filter(|r| r.node == SYNCED_BALL)
            .map(|r| (r.property, r.each.len()))
            .collect();
        assert_eq!(rows, [(None, x + 1), (Some(Property::X), x), (Some(Property::Opacity), 1)]);
        assert!(build(true).rows.iter().all(|r| r.property.is_none()));
    }

    #[test]
    fn x_and_time_round_trip() {
        let layout = Layout { width: 972.0, duration: Time::from_secs(4) };
        assert_eq!(layout.x_of(Time::ZERO), START_X);
        assert_eq!(layout.x_of(Time::from_secs(4)), 972.0 - PAD_R);
        for t in [secs(0, 1), secs(1, 3), secs(5, 2), secs(4, 1)] {
            let back = layout.time_at(layout.x_of(t));
            assert!((back - t).as_secs_f64().abs() < 1e-6, "{t} -> {back}");
        }
    }

    #[test]
    fn scrubbing_snaps_to_the_grid_and_stays_in_the_animation() {
        let project = sample::bounce();
        let mut model = build(&project, Some(STAGE_MAIN));
        let layout = Layout { width: START_X + 400.0 + PAD_R, duration: Time::from_secs(4) }; // 100 px/s
        model.grid = TimeGrid::new(60);
        assert_eq!(scrub_time(&model, &layout, START_X + 50.4), secs(30, 60));
        model.grid = TimeGrid::new(24);
        assert_eq!(scrub_time(&model, &layout, START_X + 50.4), secs(12, 24));
        model.snap = false;
        let t = scrub_time(&model, &layout, START_X + 50.4);
        assert!((t.as_secs_f64() - 0.504).abs() < 1e-6, "{t}");
        model.snap = true;
        assert_eq!(scrub_time(&model, &layout, 0.0), Time::ZERO);
        assert_eq!(scrub_time(&model, &layout, 5000.0), Time::from_secs(4));
    }

    #[test]
    fn ticks_are_thinned_and_whole_seconds_are_labeled() {
        for (width, tps) in [(400.0, 60), (2000.0, 60), (400.0, 12), (180.0, 24)] {
            let layout = Layout { width, duration: Time::from_secs(4) };
            let ticks = layout.ticks(TimeGrid::new(tps));
            assert!(ticks.windows(2).all(|w| w[1].x - w[0].x >= MIN_TICK_SPACING - 1e-9), "{width} {tps}");
            assert_eq!(ticks[0].label.as_deref(), Some("0s"));
            assert!(ticks.iter().all(|t| t.label.is_none() || t.major));
        }
        let wide = Layout { width: 2000.0, duration: Time::from_secs(4) }.ticks(TimeGrid::new(12));
        assert_eq!(wide.len(), 49, "every tick fits");
        assert_eq!(wide.iter().filter(|t| t.label.is_some()).count(), 5, "0s..4s");
    }

    #[test]
    fn the_playhead_pauses_plays_and_loops_like_the_stage() {
        let project = sample::bounce();
        let main = &project.compositions[&STAGE].animations[&STAGE_MAIN]; // 4 s ping-pong
        let t0 = Instant::now();
        let mut playhead = Playhead::new(Some(STAGE_MAIN));
        assert_eq!(playhead.clock(t0 + Duration::from_secs(3)), Time::ZERO, "starts paused at 0");

        playhead.seek(Time::from_secs(1));
        playhead.play(Some(main), t0);
        assert!(playhead.is_playing());
        let later = t0 + Duration::from_secs(4);
        assert_eq!(playhead.clock(later), Time::from_secs(5));
        assert_eq!(playhead.local(Some(main), later), Time::from_secs(3), "ping-pong on the way back");
        assert_eq!(
            playhead.message(later),
            ToStage::Transport {
                composition: None,
                animation: Some(STAGE_MAIN),
                time: Time::from_secs(5),
                playing: true
            }
        );

        playhead.pause(Some(main), later);
        assert_eq!(
            playhead.clock(later + Duration::from_secs(9)),
            Time::from_secs(3),
            "paused within the animation"
        );
        playhead.toggle(Some(main), later);
        assert!(playhead.is_playing());
        playhead.seek(Time::from_secs(2));
        assert!(!playhead.is_playing(), "scrubbing pauses");
        playhead.pick(Some(BALL_BOUNCE));
        assert_eq!(playhead, Playhead::new(Some(BALL_BOUNCE)));
    }

    #[test]
    fn a_play_once_animation_at_its_end_starts_over() {
        let project = sample::bounce();
        let squash = &project.compositions[&BALL].animations[&BALL_SQUASH];
        let t0 = Instant::now();
        let mut playhead = Playhead::new(Some(BALL_SQUASH));
        playhead.seek(squash.duration);
        playhead.play(Some(squash), t0);
        assert_eq!(playhead.clock(t0), Time::ZERO);
    }

    #[test]
    fn a_play_once_animation_in_its_last_held_pose_starts_over() {
        let mut anim = Animation::new("a", Time::from_ratio(11, 10), LoopMode::Once);
        anim.step = Some(Time::from_ratio(1, 12));
        let t0 = Instant::now();
        let end = t0 + Duration::from_secs(3);
        let mut playhead = Playhead::new(None);
        playhead.play(Some(&anim), t0);
        playhead.pause(Some(&anim), end);
        assert_eq!(playhead.clock(end), Time::from_ratio(13, 12), "the last pose, before the end");
        playhead.play(Some(&anim), end);
        assert_eq!(playhead.clock(end), Time::ZERO);
        // The pose before it still plays on.
        playhead.seek(Time::from_ratio(1, 1));
        playhead.play(Some(&anim), end);
        assert_eq!(playhead.clock(end), Time::from_ratio(1, 1));
    }

    #[test]
    fn a_shortened_animation_keeps_the_playhead_inside() {
        let mut project = sample::bounce();
        let main = project.compositions.get_mut(&STAGE).unwrap().animations.get_mut(&STAGE_MAIN).unwrap();
        let mut playhead = Playhead::new(Some(STAGE_MAIN));
        playhead.seek(main.duration);
        assert!(!playhead.keep_inside(main));
        main.duration = Time::from_secs(1);
        assert!(playhead.keep_inside(main));
        assert_eq!(playhead.clock(Instant::now()), Time::from_secs(1));
        // The clock of one that's playing counts past the end anyway.
        let t0 = Instant::now();
        playhead.play(Some(main), t0);
        assert!(!playhead.keep_inside(main));
    }

    #[test]
    fn the_picker_marks_the_default() {
        let mut project = sample::bounce();
        assert_eq!(build(&project, Some(STAGE_MAIN)).picker(), ["main (default)"]);
        project.compositions.get_mut(&STAGE).unwrap().default_animation = None;
        let model = build(&project, Some(STAGE_MAIN));
        assert_eq!(model.picker(), ["main"]);
        assert_eq!(model.menu.unwrap().id, STAGE_MAIN);
        assert_eq!(build(&project, None).menu, None);
    }

    #[test]
    fn the_palette_follows_the_text_colour() {
        assert_eq!(palette_for((0.95, 0.95, 0.95)), &Palette::DARK, "light text: dark theme");
        assert_eq!(palette_for((0.1, 0.1, 0.12)), &Palette::LIGHT, "dark text: light theme");
    }

    /// Two rows, 20 px each: the ball's Y at 0, 1, and 2 s with its X at 1,
    /// and the locked ground's Y at 1. 100 px a second, on a 10/s grid.
    fn keyed() -> (TimelineModel, Layout, [(f64, f64); 2]) {
        use backstage_core::Property::{X, Y};
        let key = |node, property, at| KeyAt { node, property, at: Time::from_secs(at) };
        let row = |node, each: &[KeyAt]| Row {
            node,
            property: None,
            keys: each.iter().map(|k| k.at).collect::<BTreeSet<_>>().into_iter().collect(),
            each: each.to_vec(),
            summary: false,
        };
        let model = TimelineModel {
            animation: Some(STAGE_MAIN),
            duration: Time::from_secs(4),
            grid: TimeGrid::new(10),
            rows: vec![
                row(
                    FREE_BALL,
                    &[key(FREE_BALL, Y, 0), key(FREE_BALL, Y, 1), key(FREE_BALL, Y, 2), key(FREE_BALL, X, 1)],
                ),
                row(GROUND, &[key(GROUND, Y, 1)]),
            ],
            locked: BTreeSet::from([GROUND]),
            ..TimelineModel::default()
        };
        (
            model,
            Layout { width: START_X + 400.0 + PAD_R, duration: Time::from_secs(4) },
            [(0.0, 20.0), (20.0, 20.0)],
        )
    }

    #[test]
    fn a_press_takes_the_diamond_under_it() {
        let (model, layout, spans) = keyed();
        let at = |x: f64, y| keys_at(&model, &layout, &spans, START_X + x, y);
        let (time, keys) = at(104.0, 10.0).unwrap();
        assert_eq!((time, keys.len()), (Time::from_secs(1), 2), "both properties");
        assert!(keys.iter().all(|k| k.node == FREE_BALL));
        assert!(at(100.0, 30.0).unwrap().1.iter().all(|k| k.node == GROUND));
        assert_eq!(at(110.0, 10.0), None, "beside it");
        assert_eq!(at(0.0, 30.0), None, "another row's");
        assert_eq!(at(100.0, 50.0), None, "below the rows");
    }

    #[test]
    fn shift_adds_and_drops_and_a_picked_key_keeps_the_rest() {
        let (model, layout, spans) = keyed();
        let at = |secs: f64| keys_at(&model, &layout, &spans, START_X + secs * 100.0, 10.0).unwrap().1;
        let (first, second) = (at(0.0), at(1.0));
        let both = &first | &second;
        assert_eq!(pick(&first, &second, false), second);
        assert_eq!(pick(&first, &second, true), both);
        assert_eq!(pick(&both, &second, true), first);
        assert_eq!(pick(&both, &second, false), both, "to drag them all");
    }

    #[test]
    fn dragged_keys_snap_stay_in_the_animation_and_leave_locked_ones() {
        let (mut model, layout, spans) = keyed();
        let at = |secs: f64, y| keys_at(&model, &layout, &spans, START_X + secs * 100.0, y).unwrap().1;
        model.picked = &(&at(1.0, 10.0) | &at(2.0, 10.0)) | &at(1.0, 30.0);
        let by = |model: &TimelineModel, dx| dragged_by(model, &layout, Time::from_secs(1), dx);
        assert_eq!(by(&model, 33.0), secs(3, 10));
        assert_eq!(by(&model, 900.0), Time::from_secs(2), "the last stops at the end");
        assert_eq!(by(&model, -900.0), Time::from_secs(-1), "the first at the start");

        let shown = |row: usize, by| diamonds(&model, &model.rows[row], by).into_iter().collect::<Vec<_>>();
        let whole = Time::from_secs;
        assert_eq!(shown(0, secs(3, 10)), [(whole(0), false), (secs(13, 10), true), (secs(23, 10), true)]);
        assert_eq!(shown(1, secs(3, 10)), [(whole(1), true)], "locked");

        model.picked = BTreeSet::new();
        assert_eq!(by(&model, 33.0), Time::ZERO, "nothing to move");
        model.snap = false;
        model.picked = model.rows[0].each[1..2].iter().copied().collect();
        assert!((by(&model, 33.3).as_secs_f64() - 0.333).abs() < 1e-6);
    }

    #[test]
    fn a_drag_ends_when_its_keys_change_under_it() {
        let (model, ..) = keyed();
        let keys = BTreeSet::from([model.rows[0].each[0]]);
        let drag = || Some(Drag::Keys { grabbed: Time::ZERO, keys: keys.clone(), click: None, moving: true });
        let mut fewer = model.clone();
        fewer.rows[0].each.pop();
        assert_eq!(kept_drag(drag(), &model, &fewer), drag(), "another key went");
        fewer.rows[0].each.remove(0);
        assert_eq!(kept_drag(drag(), &model, &fewer), None);
        assert_eq!(kept_drag(Some(Drag::Scrub), &model, &fewer), Some(Drag::Scrub));
    }
}
