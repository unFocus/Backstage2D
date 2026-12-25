//! The timeline panel: the outliner ([`crate::layers`]) on the left, and
//! beside each of its rows that node's keys in one animation of the edited
//! composition, under a ruler with the playhead the editor owns and sends
//! to the stage (`ToStage::Transport`). The key area can be hidden, leaving
//! just the outliner (`EditorPrefs::hide_keys`).
//!
//! The model, layout, and playhead math are plain data, tested without
//! GTK. The [`Timeline`] component draws them with cairo and reports
//! scrubbing to the app; the outliner's own outputs pass through.

use crate::delete_key::DeleteKey;
use crate::layers::{Layers, LayersModel, LayersMsg, LayersOutput};
use crate::tree::{subtree, visible_rows};
use backstage_core::eval::clock::local_time;
use backstage_core::{
    AnimId, Animation, CompId, EditorPrefs, LoopMode, NodeId, Project, Repeat, Time, TimeGrid,
};
use backstage_protocol::ToStage;
use gtk::prelude::*;
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::rc::Rc;
use std::time::Instant;

/// The outliner column's starting width.
const OUTLINER_W: i32 = 240;
pub const RULER_H: f64 = 22.0;
/// Where time 0 sits in the key area, so its label and keys aren't cut.
pub const START_X: f64 = 8.0;
/// Space after the end of the animation.
const PAD_R: f64 = 24.0;
/// Grid lines closer than this are thinned out.
const MIN_TICK_SPACING: f64 = 6.0;
/// Grid choices offered in the toolbar, in ticks per second.
pub const GRID_CHOICES: [u32; 4] = [12, 24, 30, 60];

/// A node's row: its keys in the shown animation. Rows match the
/// outliner's one for one.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub node: NodeId,
    /// Times with a key on any of the node's tracks, ascending, no
    /// duplicates. A collapsed row has its whole subtree's keys.
    pub keys: Vec<Time>,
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
    pub duration: Time,
    pub looping: LoopMode,
    pub rows: Vec<Row>,
    pub grid: TimeGrid,
    pub snap: bool,
    /// The editor's selected nodes, highlighted.
    pub selected: Vec<NodeId>,
    /// Only the outliner shows.
    pub hide_keys: bool,
}

impl Default for TimelineModel {
    fn default() -> Self {
        Self {
            animations: Vec::new(),
            animation: None,
            duration: Time::ZERO,
            looping: LoopMode::Once,
            rows: Vec::new(),
            grid: TimeGrid::default(),
            snap: true,
            selected: Vec::new(),
            hide_keys: false,
        }
    }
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
        let anim = animation.and_then(|id| Some((id, comp.animations.get(&id)?)));
        if let Some((id, anim)) = anim {
            model.animation = Some(id);
            model.duration = anim.duration;
            model.looping = anim.looping;
        }

        for row in visible_rows(comp, expanded) {
            // A collapsed row stands for its whole subtree.
            let nodes = if row.has_children && !row.expanded {
                subtree(comp, row.node)
            } else {
                BTreeSet::from([row.node])
            };
            let mut keys: Vec<Time> = anim
                .iter()
                .flat_map(|(_, a)| &a.tracks)
                .filter(|t| nodes.contains(&t.node))
                .flat_map(|t| t.keys.iter().map(|k| k.at))
                .collect();
            keys.sort();
            keys.dedup();
            model.rows.push(Row { node: row.node, keys, summary: row.has_children && !row.expanded });
        }
        model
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
    let t = layout.time_at(x);
    let t = if model.snap { model.grid.snap(t) } else { t };
    t.clamp(Time::ZERO, model.duration)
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
    /// sitting at its end starts over.
    pub fn play(&mut self, anim: Option<&Animation>, now: Instant) {
        if self.is_playing() {
            return;
        }
        let mut from = self.local(anim, now);
        if let Some(anim) = anim
            && anim.looping == LoopMode::Once
            && from >= anim.duration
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
}

pub struct Timeline {
    drawn: Rc<RefCell<Drawn>>,
    playing: bool,
    /// The grid choices in the dropdown (the project's may be extra).
    grids: Vec<u32>,
    /// The key area's width at its last draw, for mapping scrubs (the
    /// ruler uses it too, so a scrollbar beside the keys can't skew it).
    width: Rc<Cell<f64>>,
    layers: Controller<Layers>,
    /// Set while the view refreshes its widgets, so the signals that
    /// refresh emits (a replaced list resets its dropdown to the first
    /// item) never become edits.
    quiet: Rc<Cell<bool>>,
}

#[derive(Debug)]
pub enum TimelineMsg {
    SetModel(TimelineModel),
    SetLayers(LayersModel),
    /// Local time within the shown animation.
    SetPlayhead(Time),
    SetPlaying(bool),
    /// The pointer pressed or dragged at x in the ruler or the key area.
    ScrubAt(f64),
    PlayClicked,
    AnimationSelected(u32),
    SnapToggled(bool),
    GridSelected(u32),
    KeysToggled(bool),
    Layers(LayersOutput),
}

#[derive(Debug)]
pub enum TimelineOutput {
    Scrub(Time),
    TogglePlay,
    PickAnimation(AnimId),
    SetSnap(bool),
    SetGrid(u32),
    /// Show or hide the key area.
    SetHideKeys(bool),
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
    timing: [gtk::Widget; 5],
    /// The outliner and the key area.
    body: gtk::Paned,
}

/// Reports presses and drags at x on `area` as scrubs.
fn scrub_on(area: &gtk::DrawingArea, sender: &ComponentSender<Timeline>) {
    let drag = gtk::GestureDrag::new();
    let s = sender.clone();
    drag.connect_drag_begin(move |_, x, _| s.input(TimelineMsg::ScrubAt(x)));
    let s = sender.clone();
    drag.connect_drag_update(move |g, dx, _| {
        if let Some((x, _)) = g.start_point() {
            s.input(TimelineMsg::ScrubAt(x + dx));
        }
    });
    area.add_controller(drag);
}

fn theme_palette(widget: &impl IsA<gtk::Widget>) -> &'static Palette {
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
        let a = area.clone();
        let layers = Layers::builder()
            .launch((Box::new(move || a.queue_draw()), delete_key))
            .forward(sender.input_sender(), TimelineMsg::Layers);
        let model = Timeline {
            drawn: Rc::default(),
            playing: false,
            grids: GRID_CHOICES.to_vec(),
            width: Rc::default(),
            layers,
            quiet: Rc::default(),
        };

        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        bar.set_margin_start(8);
        bar.set_margin_end(8);
        bar.set_margin_top(4);
        bar.set_margin_bottom(4);
        let title = gtk::Label::new(Some("Timeline"));
        title.add_css_class("backstage-panel-title");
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
        snap.set_tooltip_text(Some("Snap the playhead to the time grid"));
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
            keys.upcast_ref(),
            play.upcast_ref(),
            animations.upcast_ref(),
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
        });
        scrub_on(&area, &sender);
        let body = gtk::Paned::new(gtk::Orientation::Horizontal);
        body.set_start_child(Some(&list));
        body.set_end_child(Some(&area));
        body.set_vexpand(true);
        for paned in [&header, &body] {
            paned.set_position(OUTLINER_W);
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
        scroller.set_child(Some(&body));
        scroller.set_vexpand(true);

        root.append(&bar);
        root.append(&header);
        root.append(&scroller);
        let timing = [
            play.clone().upcast(),
            animations.clone().upcast(),
            time.clone().upcast(),
            snap.clone().upcast(),
            grid.clone().upcast(),
        ];
        let widgets = TimelineWidgets { ruler, area, play, animations, time, snap, grid, keys, timing, body };
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: TimelineMsg, sender: ComponentSender<Self>) {
        let mut drawn = self.drawn.borrow_mut();
        match msg {
            TimelineMsg::SetModel(model) => {
                if !self.grids.contains(&model.grid.ticks_per_second) {
                    self.grids = GRID_CHOICES.to_vec();
                    self.grids.push(model.grid.ticks_per_second);
                }
                drawn.model = model;
            }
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
            TimelineMsg::KeysToggled(shown) => {
                if shown == drawn.model.hide_keys {
                    let _ = sender.output(TimelineOutput::SetHideKeys(!shown));
                }
            }
            TimelineMsg::Layers(out) => {
                let _ = sender.output(TimelineOutput::Layers(out));
            }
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
        let names: Vec<&str> = model.animations.iter().map(|(_, n)| n.as_str()).collect();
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

        let shown = !model.hide_keys;
        widgets.keys.set_active(shown);
        widgets.ruler.set_visible(shown);
        widgets.area.set_visible(shown);
        for w in &widgets.timing {
            w.set_visible(shown);
        }
        // Hidden, the outliner keeps its column's width rather than
        // stretching its flags across the panel, away from the names.
        let list = self.layers.widget();
        list.set_halign(if shown { gtk::Align::Fill } else { gtk::Align::Start });
        list.set_width_request(if shown { -1 } else { widgets.body.position() });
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

fn list_strings(dropdown: &gtk::DropDown) -> Vec<String> {
    let Some(list) = dropdown.model().and_downcast::<gtk::StringList>() else { return Vec::new() };
    (0..list.n_items()).filter_map(|i| list.string(i)).map(|s| s.to_string()).collect()
}

type Rgb = (f64, f64, f64);

/// The timeline's colours for a light or a dark theme. The playhead and the
/// selection look the same in both.
#[derive(Debug, PartialEq)]
pub struct Palette {
    background: Rgb,
    name_column: Rgb,
    major_tick: Rgb,
    minor_tick: Rgb,
    label: Rgb,
    end: Rgb,
    separator: Rgb,
    key_span: Rgb,
    key: Rgb,
    summary_key: Rgb,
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
    };
}

/// Picks the palette from the theme's text colour: light text means a dark
/// theme.
pub fn palette_for(fg: Rgb) -> &'static Palette {
    let luminance = 0.2126 * fg.0 + 0.7152 * fg.1 + 0.0722 * fg.2;
    if luminance > 0.5 { &Palette::DARK } else { &Palette::LIGHT }
}

fn rgb(cr: &gtk::cairo::Context, (r, g, b): Rgb) {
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
        if model.selected.contains(&row.node) {
            cr.set_source_rgba(0.25, 0.45, 0.8, 0.45);
            cr.rectangle(0.0, y, width, h);
            cr.fill()?;
        }
        rgb(cr, pal.separator);
        cr.move_to(0.0, (y + h).floor() - 0.5);
        cr.line_to(width, (y + h).floor() - 0.5);
        cr.stroke()?;
        if let (Some(first), Some(last)) = (row.keys.first(), row.keys.last()) {
            cr.set_source_rgba(pal.key_span.0, pal.key_span.1, pal.key_span.2, 0.35);
            cr.rectangle(layout.x_of(*first), y + 4.0, layout.x_of(*last) - layout.x_of(*first), h - 8.0);
            cr.fill()?;
        }
        // A collapsed row's keys stand for its subtree: dimmer.
        rgb(cr, if row.summary { pal.summary_key } else { pal.key });
        for &key in &row.keys {
            let (x, cy, r) = (layout.x_of(key), y + h / 2.0, 4.0);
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
        assert_eq!(ids, root.children, "top-level nodes in child order");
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
        assert_eq!(&nodes[..2], [GROUND, EYES], "a child follows its parent");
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
        let rows = visible_rows(comp, &BTreeSet::from([GROUP]));
        assert_eq!(
            open.rows.iter().map(|r| (r.node, r.summary)).collect::<Vec<_>>(),
            rows.iter().map(|r| (r.node, r.has_children && !r.expanded)).collect::<Vec<_>>(),
            "one row per outliner row"
        );
        assert!(open.rows[0].keys.is_empty(), "the group itself has no keys");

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
        assert_eq!((closed.rows[0].node, closed.rows[0].summary), (GROUP, true));
        assert_eq!(closed.rows[0].keys, [secs(1, 2)]);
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
    fn the_palette_follows_the_text_colour() {
        assert_eq!(palette_for((0.95, 0.95, 0.95)), &Palette::DARK, "light text: dark theme");
        assert_eq!(palette_for((0.1, 0.1, 0.12)), &Palette::LIGHT, "dark text: light theme");
    }
}
