//! What the current tool can do beside pressing on the stage: a short bar
//! at the stage's top left, next to the tool strip. Part of the stage, not a
//! panel (`docs/specs/editor-panels.md`). Nothing in a tool needs a
//! modifier key only: a pen has none (DE-9).
//!
//! - Points (DE-4): add, delete, corner, smooth, for the selected points.
//!   The stage says which have something to do (`ToTools::Points`).
//! - Rectangle, Ellipse, and Line (DE-2): the fill and stroke new shapes
//!   get ([`CurrentPaint`]). A line has only a stroke, and always has it.
//! - Pen (DE-2): the same, and finish, close, and take back a point, for
//!   the path being drawn (`ToTools::Pen`). An open path is a line; a closed
//!   one can go without the stroke.
//!
//! - Rectangle, Ellipse, and Pen also have the drawing mode (DE-7): what
//!   the shape does to those it's drawn over.
//! - Bucket (DE-6): the fill it paints, which is always on.
//!
//! Tools without options show no bar.

use crate::properties::{
    ShownEntry, commit_on_leave, commit_typing, escape_leaves_fields, from_rgba, moved, on_press,
    show_choices, show_color, show_number, spin,
};
use backstage_core::{Color, CompId, LevelGrid, Project};
use backstage_edit::{DrawMode, DrawPaint, Figure, normalize_tags};
use backstage_protocol::{PenAction, PenState, PointsAction, PointsState, StampBrush, ToStage, Tool};
use gtk::prelude::*;
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// The fill and stroke new shapes get. The editor owns them and the stage
/// mirrors them (ADR 0005): session state, never saved. One turned off
/// keeps its colour for when it's turned on again.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CurrentPaint {
    pub fill: Color,
    pub fills: bool,
    pub stroke: Color,
    pub strokes: bool,
    pub width: f32,
}

impl Default for CurrentPaint {
    fn default() -> Self {
        let DrawPaint { fill, filled, stroke, outlined, width } = DrawPaint::default();
        Self { fill, fills: filled, stroke, strokes: outlined, width }
    }
}

/// A change to the current paint, as the bar asks for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PaintChange {
    Fills(bool),
    Fill(Color),
    Strokes(bool),
    Stroke(Color),
    Width(f64),
}

/// The narrowest stroke the bar offers: none at all is Stroke turned off.
const MIN_WIDTH: f64 = 0.1;
const WIDTH_DIGITS: u32 = 2;

impl CurrentPaint {
    /// Makes `change`: the message for the stage, or `None` if it changes
    /// nothing.
    pub fn set(&mut self, change: PaintChange) -> Option<ToStage> {
        let before = *self;
        match change {
            PaintChange::Fills(on) => self.fills = on,
            PaintChange::Fill(color) => self.fill = as_saved(color),
            PaintChange::Strokes(on) => self.strokes = on,
            PaintChange::Stroke(color) => self.stroke = as_saved(color),
            PaintChange::Width(width) if moved(self.width, width, WIDTH_DIGITS) => {
                self.width = width.max(MIN_WIDTH) as f32;
            }
            PaintChange::Width(_) => {}
        }
        (*self != before).then(|| self.message())
    }

    /// The paint, for a stage that just connected.
    pub fn message(&self) -> ToStage {
        ToStage::Paint(DrawPaint {
            fill: self.fill,
            filled: self.fills,
            stroke: self.stroke,
            outlined: self.strokes,
            width: self.width,
        })
    }
}

/// `color` as files keep it, 8 bits a channel.
fn as_saved(color: Color) -> Color {
    let [r, g, b, a] = color.to_rgba8();
    Color::rgba8(r, g, b, a)
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolOptionsModel {
    /// A project is open.
    pub open: bool,
    pub tool: Tool,
    pub points: PointsState,
    pub pen: PenState,
    pub paint: CurrentPaint,
    pub mode: DrawMode,
    pub stamp: StampBrush,
    pub level_grid: LevelGrid,
    pub compositions: Vec<(CompId, String)>,
    pub used_tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ToolOptionsOutput {
    Points(PointsAction),
    Pen(PenAction),
    Paint(PaintChange),
    Mode(DrawMode),
    Stamp(StampBrush),
    LevelGrid(LevelGrid),
}

/// Compositions that can be stamped into `edited` without creating recursion,
/// sorted alphabetically by name.
pub fn paintable_compositions(project: &Project, edited: CompId) -> Vec<(CompId, String)> {
    let mut comps: Vec<_> = project
        .compositions
        .iter()
        .filter(|(id, _)| !backstage_edit::shows(project, **id, edited))
        .map(|(&id, comp)| (id, comp.name.clone()))
        .collect();
    comps.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
    comps
}

/// Picks a sensible default composition to stamp: the first paintable
/// non-scene composition, else the first paintable composition, else `None`.
pub fn default_stamp_comp(project: &Project, compositions: &[(CompId, String)]) -> Option<CompId> {
    let is_scene = |id: CompId| project.director.states.values().any(|s| s.comp == id);
    compositions.iter().find(|(id, _)| !is_scene(*id)).or_else(|| compositions.first()).map(|(id, _)| *id)
}

/// The brush to paint with in `edited`: `chosen`, or while its composition
/// can't go there (it's the one being edited, say), one with a composition
/// that can. `chosen` keeps its own for when it can again; it's only given one
/// if it has none yet.
pub fn usable_stamp(chosen: &mut StampBrush, project: &Project, edited: CompId) -> StampBrush {
    let comps = paintable_compositions(project, edited);
    if chosen.comp.is_none() {
        chosen.comp = default_stamp_comp(project, &comps);
    }
    let usable = chosen.comp.filter(|id| comps.iter().any(|(c, _)| c == id));
    StampBrush { comp: usable.or_else(|| default_stamp_comp(project, &comps)), ..chosen.clone() }
}

/// What the user has chosen once the bar, showing `shown`, asks for `asked`.
/// A change to the tags or Erase leaves the composition chosen before, which
/// `shown` may only be standing in for.
pub fn chosen_stamp(asked: StampBrush, shown: &StampBrush, chosen: &StampBrush) -> StampBrush {
    let comp = if asked.comp == shown.comp { chosen.comp } else { asked.comp };
    StampBrush { comp, ..asked }
}

/// `tags` with `tag` added if absent, or removed if present.
pub fn toggle_stamp_tag(tags: &[String], tag: &str) -> Vec<String> {
    crate::properties::toggle_tag(tags, tag)
}

/// What a button does, with the tool it belongs to.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Action {
    Points(PointsAction),
    Pen(PenAction),
}

/// One of the bar's buttons.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Button {
    action: Action,
    name: &'static str,
    tooltip: &'static str,
}

const BUTTONS: [Button; 7] = [
    Button {
        action: Action::Points(PointsAction::Add),
        name: "Add point",
        tooltip: "Add a point between the selected ones (or Alt-click an edge)",
    },
    Button {
        action: Action::Points(PointsAction::Delete),
        name: "Delete points",
        tooltip: "Delete the selected points (Delete)",
    },
    Button {
        action: Action::Points(PointsAction::Corner),
        name: "Corner",
        tooltip: "Make the selected points corners (or Alt-click one)",
    },
    Button {
        action: Action::Points(PointsAction::Smooth),
        name: "Smooth",
        tooltip: "Make the selected points smooth (or Alt-click one)",
    },
    Button {
        action: Action::Pen(PenAction::Finish),
        name: "Finish path",
        tooltip: "Finish the path, open (Enter or Escape)",
    },
    Button {
        action: Action::Pen(PenAction::Close),
        name: "Close path",
        tooltip: "Close the path (or click its first point)",
    },
    Button {
        action: Action::Pen(PenAction::RemoveLast),
        name: "Remove last point",
        tooltip: "Take back the last point (Backspace)",
    },
];

/// A drawing mode's name, and what its button says it does.
fn mode_text(mode: DrawMode) -> (&'static str, &'static str) {
    match mode {
        DrawMode::Merge => ("Merge", "Join shapes that look the same, and cut into the others"),
        DrawMode::Add => ("Add", "Join the topmost shape under the new one, and take its look"),
        DrawMode::Cut => ("Cut", "Cut a hole in the shapes there, and draw nothing"),
        DrawMode::Separate => ("Separate", "Leave other shapes as they are"),
    }
}

impl ToolOptionsModel {
    pub fn visible(&self) -> bool {
        self.open && (self.points() || self.fills() || self.strokes() || self.grid())
    }

    fn points(&self) -> bool {
        self.tool == Tool::Points
    }

    fn pen(&self) -> bool {
        self.tool == Tool::Pen
    }

    fn bucket(&self) -> bool {
        self.tool == Tool::Bucket
    }

    fn grid(&self) -> bool {
        self.tool == Tool::Grid
    }

    /// The tool draws something with a stroke: all that draw do.
    fn strokes(&self) -> bool {
        self.tool.figure().is_some() || self.pen()
    }

    fn fills(&self) -> bool {
        self.tool.figure().is_some_and(|f| f != Figure::Line) || self.pen() || self.bucket()
    }

    /// The tool can draw something that joins or cuts: a line can't.
    fn modes(&self) -> bool {
        self.fills() && !self.bucket()
    }

    /// The current tool has the button.
    fn has(&self, action: Action) -> bool {
        match action {
            Action::Points(_) => self.points(),
            Action::Pen(_) => self.pen(),
        }
    }

    fn enabled(&self, action: Action) -> bool {
        let p = &self.points;
        let action = match action {
            Action::Points(action) => action,
            Action::Pen(PenAction::RemoveLast) => return self.pen.points > 0,
            Action::Pen(PenAction::Finish | PenAction::Close) => return self.pen.drawable,
        };
        match action {
            PointsAction::Add => p.add,
            PointsAction::Delete => p.delete,
            PointsAction::Nudge(..) => p.selected > 0,
            PointsAction::Corner => p.corner,
            PointsAction::Smooth => p.smooth,
        }
    }

    /// What the bar says: how many points are selected (or drawn), or how
    /// to get some.
    fn label(&self) -> String {
        let (shape, points) =
            if self.pen() { (true, self.pen.points) } else { (self.points.shape, self.points.selected) };
        match (shape, points) {
            (true, 0) if self.pen() => "Click to start".into(),
            (false, _) => "Click a shape".into(),
            (true, 0) => "Click a point".into(),
            (true, 1) => "1 point".into(),
            (true, n) => format!("{n} points"),
        }
    }
}

const GRID_DIGITS: u32 = 1;

#[derive(Default)]
struct GridBarState {
    stamp: StampBrush,
    level_grid: LevelGrid,
    comp_ids: Vec<CompId>,
}

pub struct ToolOptions {
    shown: ToolOptionsModel,
    buttons: Vec<(Action, gtk::Button)>,
    fill: PaintControls,
    stroke: PaintControls,
    width: gtk::SpinButton,
    modes: gtk::Box,
    mode_buttons: Vec<(DrawMode, gtk::ToggleButton)>,
    grid_brush_row: gtk::Box,
    grid_settings_row: gtk::Box,
    comp_names: gtk::StringList,
    comp_drop: gtk::DropDown,
    erase: gtk::ToggleButton,
    tags_entry: ShownEntry,
    chips_box: gtk::Box,
    chip_buttons: RefCell<Vec<(String, gtk::ToggleButton)>>,
    cell_w: gtk::SpinButton,
    cell_h: gtk::SpinButton,
    origin_x: gtk::SpinButton,
    origin_y: gtk::SpinButton,
    prefix_entry: ShownEntry,
    group_entry: ShownEntry,
    grid_state: Rc<RefCell<GridBarState>>,
    report: Report,
}

/// Whether there's a fill (or stroke), and its colour.
struct PaintControls {
    on: gtk::CheckButton,
    color: gtk::ColorDialogButton,
}

impl PaintControls {
    fn new(
        name: &str,
        report: &Report,
        turned: fn(bool) -> PaintChange,
        colored: fn(Color) -> PaintChange,
    ) -> Self {
        let on = gtk::CheckButton::with_label(name);
        on.set_focus_on_click(false);
        on.set_tooltip_text(Some(&format!("Give new shapes a {}", name.to_lowercase())));
        let r = report.clone();
        on.connect_toggled(move |b| r.ask(turned(b.is_active())));
        let color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
        color.set_tooltip_text(Some(&format!("The {} new shapes get", name.to_lowercase())));
        let r = report.clone();
        color.connect_rgba_notify(move |b| r.ask(colored(from_rgba(b.rgba()))));
        Self { on, color }
    }

    fn show(&self, visible: bool, on: bool, color: Color) {
        self.on.set_visible(visible);
        self.color.set_visible(visible);
        self.on.set_active(on);
        self.color.set_sensitive(on);
        show_color(&self.color, color);
    }
}

/// Reports what the paint controls and mode are set to, unless the bar set them.
#[derive(Clone)]
struct Report {
    sender: ComponentSender<ToolOptions>,
    /// Set while the bar shows values it was told, so its widgets' signals
    /// don't report them back.
    showing: Rc<Cell<bool>>,
}

impl Report {
    fn ask(&self, change: PaintChange) {
        self.output(ToolOptionsOutput::Paint(change));
    }

    fn output(&self, output: ToolOptionsOutput) {
        if !self.showing.get() {
            let _ = self.sender.output(output);
        }
    }
}

#[relm4::component(pub)]
impl SimpleComponent for ToolOptions {
    type Init = ();
    type Input = ToolOptionsModel;
    type Output = ToolOptionsOutput;

    view! {
        gtk::Box {
            add_css_class: "backstage-view-bar",
            set_spacing: 2,
            #[watch]
            set_visible: model.shown.visible(),
            // The pen's own buttons leave no room beside them for the modes;
            // Grid Paint has two compact rows (brush and grid settings).
            #[watch]
            set_orientation: if model.shown.pen() || model.shown.grid() {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            },

            #[name = "row"]
            gtk::Box {
                set_spacing: 2,
                #[watch]
                set_visible: !model.shown.grid(),

                gtk::Label {
                    set_width_chars: 13,
                    #[watch]
                    set_visible: model.shown.points() || model.shown.pen(),
                    #[watch]
                    set_label: &model.shown.label(),
                },
            },
        }
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let buttons = BUTTONS.map(|info| {
            let button = gtk::Button::new();
            match info.action {
                Action::Points(PointsAction::Add) => button.set_icon_name("list-add-symbolic"),
                Action::Points(PointsAction::Corner) => button.set_child(Some(&point_icon(false))),
                Action::Points(PointsAction::Smooth) => button.set_child(Some(&point_icon(true))),
                Action::Points(PointsAction::Delete | PointsAction::Nudge(..))
                | Action::Pen(PenAction::RemoveLast) => button.set_icon_name("list-remove-symbolic"),
                Action::Pen(PenAction::Finish) => button.set_child(Some(&path_icon(false))),
                Action::Pen(PenAction::Close) => button.set_child(Some(&path_icon(true))),
            }
            button.add_css_class("flat");
            // Keys belong to the stage's shortcuts, not the buttons.
            button.set_focus_on_click(false);
            button.set_tooltip_text(Some(info.tooltip));
            button.update_property(&[gtk::accessible::Property::Label(info.name)]);
            button.set_sensitive(false);
            let s = sender.clone();
            button.connect_clicked(move |_| {
                let _ = s.output(match info.action {
                    Action::Points(action) => ToolOptionsOutput::Points(action),
                    Action::Pen(action) => ToolOptionsOutput::Pen(action),
                });
            });
            (info.action, button)
        });
        let showing = Rc::new(Cell::new(false));
        let report = Report { sender: sender.clone(), showing: showing.clone() };
        let width = spin(MIN_WIDTH, 1000.0, 1.0, WIDTH_DIGITS);
        width.set_hexpand(false);
        width.set_tooltip_text(Some("The stroke's width"));
        width.update_property(&[gtk::accessible::Property::Label("Stroke width")]);
        let r = report.clone();
        width.connect_value_changed(move |w| r.ask(PaintChange::Width(w.value())));
        let modes = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        modes.add_css_class("linked");
        modes.set_margin_start(4);
        modes.set_halign(gtk::Align::Start);
        let mode_buttons = DrawMode::ALL.map(|mode| {
            let (name, tooltip) = mode_text(mode);
            let button = gtk::ToggleButton::with_label(name);
            button.set_focus_on_click(false);
            button.set_tooltip_text(Some(tooltip));
            let r = report.clone();
            button.connect_toggled(move |b| {
                if b.is_active() {
                    r.output(ToolOptionsOutput::Mode(mode));
                }
            });
            modes.append(&button);
            (mode, button)
        });
        for (_, button) in &mode_buttons[1..] {
            button.set_group(Some(&mode_buttons[0].1));
        }

        let grid_state = Rc::new(RefCell::new(GridBarState::default()));
        let grid_brush_row = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let grid_brush_top = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let comp_names = gtk::StringList::new(&[]);
        let comp_drop = gtk::DropDown::new(Some(comp_names.clone()), None::<gtk::Expression>);
        comp_drop.set_tooltip_text(Some("Composition to stamp"));
        on_press(&comp_drop, commit_typing);
        {
            let (r, state) = (report.clone(), grid_state.clone());
            comp_drop.connect_selected_notify(move |d| {
                if r.showing.get() || d.selected() == gtk::INVALID_LIST_POSITION {
                    return;
                }
                let mut s = state.borrow_mut();
                if let Some(&id) = s.comp_ids.get(d.selected() as usize)
                    && s.stamp.comp != Some(id)
                {
                    s.stamp.comp = Some(id);
                    let stamp = s.stamp.clone();
                    drop(s);
                    r.output(ToolOptionsOutput::Stamp(stamp));
                }
            });
        }
        let erase = gtk::ToggleButton::with_label("Erase");
        erase.set_focus_on_click(false);
        erase.set_tooltip_text(Some("Erase cells instead of stamping (or hold Alt while dragging)"));
        on_press(&erase, commit_typing);
        {
            let (r, state) = (report.clone(), grid_state.clone());
            erase.connect_toggled(move |b| {
                if r.showing.get() {
                    return;
                }
                let mut s = state.borrow_mut();
                if s.stamp.erase != b.is_active() {
                    s.stamp.erase = b.is_active();
                    let stamp = s.stamp.clone();
                    drop(s);
                    r.output(ToolOptionsOutput::Stamp(stamp));
                }
            });
        }
        let tags_label = compact_label("Tags");
        let tags_entry = gtk::Entry::new();
        tags_entry.set_width_chars(14);
        tags_entry.set_placeholder_text(Some("tags"));
        tags_entry.set_tooltip_text(Some("Comma-separated tags for stamped instances"));
        {
            let (r, state, e) = (report.clone(), grid_state.clone(), tags_entry.clone());
            commit_on_leave(&tags_entry, move || commit_tags_entry(&e, &state, &r));
        }
        let chips_box = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        chips_box.set_visible(false);
        grid_brush_top.append(&comp_drop);
        grid_brush_top.append(&erase);
        grid_brush_top.append(&tags_label);
        grid_brush_top.append(&tags_entry);
        grid_brush_row.append(&grid_brush_top);
        grid_brush_row.append(&chips_box);

        let grid_settings_row = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let grid_dims_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let grid_names_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let grid_spin = |min: f64, max: f64, tip: &str| {
            let s = spin(min, max, 1.0, GRID_DIGITS);
            s.set_hexpand(false);
            s.set_width_chars(4);
            s.set_tooltip_text(Some(tip));
            s
        };
        let cell_w = grid_spin(1.0, 4096.0, "Grid cell width");
        let cell_h = grid_spin(1.0, 4096.0, "Grid cell height");
        let origin_x = grid_spin(-100_000.0, 100_000.0, "Grid origin X");
        let origin_y = grid_spin(-100_000.0, 100_000.0, "Grid origin Y");
        let wire_grid_spin =
            |w: &gtk::SpinButton, get: fn(&LevelGrid) -> f32, set: fn(&mut LevelGrid, f32)| {
                let (r, state) = (report.clone(), grid_state.clone());
                w.connect_value_changed(move |b| {
                    if r.showing.get() {
                        return;
                    }
                    let mut s = state.borrow_mut();
                    let val = b.value();
                    if moved(get(&s.level_grid), val, GRID_DIGITS) {
                        set(&mut s.level_grid, val as f32);
                        let grid = s.level_grid.clone();
                        drop(s);
                        r.output(ToolOptionsOutput::LevelGrid(grid));
                    }
                });
            };
        wire_grid_spin(&cell_w, |g| g.cell_w, |g, v| g.cell_w = v.max(1.0));
        wire_grid_spin(&cell_h, |g| g.cell_h, |g, v| g.cell_h = v.max(1.0));
        wire_grid_spin(&origin_x, |g| g.origin_x, |g, v| g.origin_x = v);
        wire_grid_spin(&origin_y, |g| g.origin_y, |g, v| g.origin_y = v);

        let prefix_entry = gtk::Entry::new();
        prefix_entry.set_width_chars(8);
        prefix_entry.set_placeholder_text(Some("comp name"));
        prefix_entry
            .set_tooltip_text(Some("Name prefix for stamped instances (blank uses composition name)"));
        {
            let (r, state, e) = (report.clone(), grid_state.clone(), prefix_entry.clone());
            commit_on_leave(&prefix_entry, move || {
                commit_grid_text(&e, &state, &r, |g| &g.prefix, |g, v| g.prefix = v);
            });
        }
        let group_entry = gtk::Entry::new();
        group_entry.set_width_chars(8);
        group_entry.set_placeholder_text(Some("root"));
        group_entry.set_tooltip_text(Some("Target group name (blank places directly in root)"));
        {
            let (r, state, e) = (report.clone(), grid_state.clone(), group_entry.clone());
            commit_on_leave(&group_entry, move || {
                commit_grid_text(&e, &state, &r, |g| &g.group, |g, v| g.group = v);
            });
        }
        for (lbl, widget) in [
            ("W", cell_w.upcast_ref::<gtk::Widget>()),
            ("H", cell_h.upcast_ref()),
            ("X", origin_x.upcast_ref()),
            ("Y", origin_y.upcast_ref()),
        ] {
            grid_dims_row.append(&compact_label(lbl));
            grid_dims_row.append(widget);
        }
        for (lbl, widget) in
            [("Prefix", prefix_entry.upcast_ref::<gtk::Widget>()), ("Group", group_entry.upcast_ref())]
        {
            grid_names_row.append(&compact_label(lbl));
            grid_names_row.append(widget);
        }
        grid_settings_row.append(&grid_dims_row);
        grid_settings_row.append(&grid_names_row);

        let model = ToolOptions {
            modes,
            mode_buttons: mode_buttons.to_vec(),
            shown: ToolOptionsModel::default(),
            buttons: buttons.to_vec(),
            fill: PaintControls::new("Fill", &report, PaintChange::Fills, PaintChange::Fill),
            stroke: PaintControls::new("Stroke", &report, PaintChange::Strokes, PaintChange::Stroke),
            width,
            grid_brush_row,
            grid_settings_row,
            comp_names,
            comp_drop,
            erase,
            tags_entry: tags_entry.into(),
            chips_box,
            chip_buttons: RefCell::default(),
            cell_w,
            cell_h,
            origin_x,
            origin_y,
            prefix_entry: prefix_entry.into(),
            group_entry: group_entry.into(),
            grid_state,
            report,
        };
        model.fill.color.set_tooltip_text(Some("The fill new shapes get, and the Bucket paints"));
        let widgets = view_output!();
        model.buttons.iter().for_each(|(_, b)| widgets.row.append(b));
        for paint in [&model.fill, &model.stroke] {
            widgets.row.append(&paint.on);
            widgets.row.append(&paint.color);
        }
        widgets.row.append(&model.width);
        root.append(&model.modes);
        root.append(&model.grid_brush_row);
        root.append(&model.grid_settings_row);
        root.add_controller(escape_leaves_fields());
        model.show(&sender);
        ComponentParts { model, widgets }
    }

    fn update(&mut self, shown: ToolOptionsModel, sender: ComponentSender<Self>) {
        if self.shown.open && self.shown.grid() && shown.open && !shown.grid() {
            self.commit_grid_entries();
        }
        self.shown = shown;
        self.show(&sender);
    }
}

fn commit_tags_entry(entry: &gtk::Entry, state: &RefCell<GridBarState>, report: &Report) {
    if report.showing.get() {
        return;
    }
    let normalized = normalize_tags(&entry.text());
    let mut s = state.borrow_mut();
    if s.stamp.tags != normalized {
        s.stamp.tags = normalized;
        let stamp = s.stamp.clone();
        drop(s);
        report.output(ToolOptionsOutput::Stamp(stamp));
    } else {
        let formatted = normalized.join(", ");
        if entry.text() != formatted {
            entry.set_text(&formatted);
        }
    }
}

fn commit_grid_text(
    entry: &gtk::Entry,
    state: &RefCell<GridBarState>,
    report: &Report,
    get: fn(&LevelGrid) -> &str,
    set: fn(&mut LevelGrid, String),
) {
    if report.showing.get() {
        return;
    }
    let value = entry.text().trim().to_owned();
    let mut s = state.borrow_mut();
    if get(&s.level_grid) != value {
        set(&mut s.level_grid, value);
        let grid = s.level_grid.clone();
        drop(s);
        report.output(ToolOptionsOutput::LevelGrid(grid));
    } else if entry.text() != value {
        entry.set_text(&value);
    }
}

fn compact_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("dim-label");
    label.set_margin_start(2);
    label
}

impl ToolOptions {
    fn commit_grid_entries(&self) {
        commit_tags_entry(&self.tags_entry, &self.grid_state, &self.report);
        commit_grid_text(
            &self.prefix_entry,
            &self.grid_state,
            &self.report,
            |g| &g.prefix,
            |g, v| g.prefix = v,
        );
        commit_grid_text(&self.group_entry, &self.grid_state, &self.report, |g| &g.group, |g, v| g.group = v);
    }

    fn show(&self, sender: &ComponentSender<Self>) {
        let ToolOptionsModel { paint, .. } = self.shown;
        self.report.showing.set(true);
        for (action, button) in &self.buttons {
            button.set_visible(self.shown.has(*action));
            button.set_sensitive(self.shown.enabled(*action));
        }
        // The bucket paints nothing else, so there it can't be turned off.
        let bucket = self.shown.bucket();
        self.fill.show(self.shown.fills(), paint.fills || bucket, paint.fill);
        self.fill.on.set_sensitive(!bucket);
        // A line is all stroke, so there it can't be turned off.
        let line = self.shown.tool == Tool::Line;
        let strokes = paint.strokes || line;
        self.stroke.show(self.shown.strokes(), strokes, paint.stroke);
        self.stroke.on.set_sensitive(!line);
        // The pen's open paths have it even when it's off.
        let strokes = strokes || self.shown.pen();
        self.stroke.color.set_sensitive(strokes);
        self.width.set_visible(self.shown.strokes());
        self.width.set_sensitive(strokes);
        show_number(&self.width, paint.width as f64);
        self.modes.set_visible(self.shown.modes());
        for (mode, button) in &self.mode_buttons {
            if *mode == self.shown.mode {
                button.set_active(true);
            }
        }

        let grid = self.shown.grid();
        self.grid_brush_row.set_visible(grid);
        self.grid_settings_row.set_visible(grid);
        {
            let mut state = self.grid_state.borrow_mut();
            state.stamp = self.shown.stamp.clone();
            state.level_grid = self.shown.level_grid.clone();
            state.comp_ids = self.shown.compositions.iter().map(|(id, _)| *id).collect();
        }
        if grid {
            let names: Vec<String> = self.shown.compositions.iter().map(|(_, n)| n.clone()).collect();
            show_choices(&self.comp_names, &names);
            let selected = self
                .shown
                .stamp
                .comp
                .and_then(|id| self.shown.compositions.iter().position(|(c, _)| *c == id));
            self.comp_drop.set_selected(selected.map_or(gtk::INVALID_LIST_POSITION, |i| i as u32));
            self.comp_drop.set_sensitive(!self.shown.compositions.is_empty());
            if self.erase.is_active() != self.shown.stamp.erase {
                self.erase.set_active(self.shown.stamp.erase);
            }
            let tags_text = self.shown.stamp.tags.join(", ");
            self.tags_entry.show("stamp", &tags_text);
            self.sync_chips(sender);

            let g = &self.shown.level_grid;
            for (spin, value) in [
                (&self.cell_w, g.cell_w),
                (&self.cell_h, g.cell_h),
                (&self.origin_x, g.origin_x),
                (&self.origin_y, g.origin_y),
            ] {
                if moved(spin.value(), value as f64, GRID_DIGITS) {
                    show_number(spin, value as f64);
                }
            }
            self.prefix_entry.show("grid", &g.prefix);
            self.group_entry.show("grid", &g.group);
        }
        self.report.showing.set(false);
    }

    fn sync_chips(&self, sender: &ComponentSender<Self>) {
        let used = &self.shown.used_tags;
        self.chips_box.set_visible(!used.is_empty());
        let mut buttons = self.chip_buttons.borrow_mut();
        let same = buttons.len() == used.len() && buttons.iter().zip(used).all(|((a, _), b)| a == b);
        if !same {
            while let Some(child) = self.chips_box.first_child() {
                self.chips_box.remove(&child);
            }
            buttons.clear();
            for tag in used {
                let chip = gtk::ToggleButton::with_label(tag);
                chip.set_focus_on_click(false);
                chip.add_css_class("backstage-tag-chip");
                on_press(&chip, commit_typing);
                let (s, showing, state, t) =
                    (sender.clone(), self.report.showing.clone(), self.grid_state.clone(), tag.clone());
                chip.connect_toggled(move |_| {
                    if showing.get() {
                        return;
                    }
                    let mut st = state.borrow_mut();
                    let next = toggle_stamp_tag(&st.stamp.tags, &t);
                    if next != st.stamp.tags {
                        st.stamp.tags = next;
                        let stamp = st.stamp.clone();
                        drop(st);
                        let _ = s.output(ToolOptionsOutput::Stamp(stamp));
                    }
                });
                self.chips_box.append(&chip);
                buttons.push((tag.clone(), chip));
            }
        }
        for (tag, chip) in buttons.iter() {
            let active = self.shown.stamp.tags.iter().any(|t| t == tag);
            if chip.is_active() != active {
                chip.set_active(active);
            }
        }
    }
}

/// A 16 px icon in the theme's foreground colour: a line turning at a
/// square point, or a curve through a round one.
fn point_icon(smooth: bool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(16);
    area.set_content_height(16);
    area.set_draw_func(move |area, cr, _, _| {
        let c = area.color();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
        cr.set_line_width(1.5);
        cr.move_to(1.5, 14.0);
        if smooth {
            cr.curve_to(2.0, 1.5, 14.0, 1.5, 14.5, 14.0);
        } else {
            cr.line_to(8.0, 4.5);
            cr.line_to(14.5, 14.0);
        }
        let _ = cr.stroke();
        if smooth {
            cr.arc(8.0, 4.6, 3.0, 0.0, std::f64::consts::TAU);
        } else {
            cr.rectangle(5.2, 1.7, 5.6, 5.6);
        }
        let _ = cr.fill();
    });
    area
}

/// A 16 px path through square points in the theme's foreground colour:
/// open, or back to where it started.
fn path_icon(closed: bool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(16);
    area.set_content_height(16);
    // The bar is taller with the paint in it.
    area.set_valign(gtk::Align::Center);
    area.set_draw_func(move |area, cr, _, _| {
        let c = area.color();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
        cr.set_line_width(1.5);
        let points = [(3.0, 13.0), (8.0, 3.0), (13.0, 13.0)];
        for (x, y) in points {
            cr.line_to(x, y);
        }
        if closed {
            cr.close_path();
        }
        let _ = cr.stroke();
        for (x, y) in points {
            cr.rectangle(x - 2.0, y - 2.0, 4.0, 4.0);
        }
        let _ = cr.fill();
    });
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_points_bar_says_whats_next() {
        let mut m = ToolOptionsModel::default();
        assert!(!m.visible());
        m.tool = Tool::Points;
        assert!(!m.visible(), "no project");
        m.open = true;
        assert!(m.visible());
        assert_eq!(m.label(), "Click a shape");
        m.points.shape = true;
        assert_eq!(m.label(), "Click a point");
        assert!(!BUTTONS.iter().any(|b| m.enabled(b.action)));
        m.points = PointsState { selected: 2, add: true, smooth: true, ..m.points };
        assert_eq!(m.label(), "2 points");
        let its = |m: &ToolOptionsModel| -> Vec<(&str, bool)> {
            let has = BUTTONS.iter().filter(|b| m.has(b.action));
            has.map(|b| (b.name, m.enabled(b.action))).collect()
        };
        let points = [("Add point", true), ("Delete points", false), ("Corner", false), ("Smooth", true)];
        assert_eq!(its(&m), points);
        m.tool = Tool::Pen;
        assert_eq!(m.label(), "Click to start");
        for (points, drawable, label) in
            [(0, false, "Click to start"), (1, false, "1 point"), (2, true, "2 points")]
        {
            m.pen = PenState { points, drawable };
            assert_eq!(m.label(), label);
            let expected =
                [("Finish path", drawable), ("Close path", drawable), ("Remove last point", points > 0)];
            assert_eq!(its(&m), expected);
        }
        m.tool = Tool::Rectangle;
        assert_eq!(its(&m), []);
    }

    #[test]
    fn drawing_tools_show_the_paint_they_use() {
        let shown = |tool| {
            let m = ToolOptionsModel { open: true, tool, ..Default::default() };
            (m.visible(), m.points(), m.fills(), m.strokes())
        };
        assert_eq!(shown(Tool::Select), (false, false, false, false));
        assert_eq!(shown(Tool::Light), (false, false, false, false));
        assert_eq!(shown(Tool::Points), (true, true, false, false));
        assert_eq!(shown(Tool::Rectangle), (true, false, true, true));
        assert_eq!(shown(Tool::Ellipse), (true, false, true, true));
        assert_eq!(shown(Tool::Line), (true, false, false, true), "a line has no fill");
        assert_eq!(shown(Tool::Pen), (true, false, true, true));
        assert_eq!(shown(Tool::Bucket), (true, false, true, false), "only a fill");
    }

    #[test]
    fn tools_that_draw_areas_have_the_modes() {
        let with = |tool| ToolOptionsModel { open: true, tool, ..Default::default() };
        let have: Vec<Tool> = Tool::ALL.into_iter().filter(|t| with(*t).modes()).collect();
        assert_eq!(have, [Tool::Rectangle, Tool::Ellipse, Tool::Pen]);
        assert_eq!(with(Tool::Pen).mode, DrawMode::Merge, "what a session starts with");
        assert_eq!(DrawMode::ALL.map(|m| mode_text(m).0), ["Merge", "Add", "Cut", "Separate"]);
    }

    #[test]
    fn the_stage_hears_of_the_paint_only_when_it_changes() {
        let mut paint = CurrentPaint::default();
        assert_eq!(paint.message(), ToStage::Paint(DrawPaint::default()));
        assert_eq!(paint.set(PaintChange::Fills(true)), None, "already filling");
        assert_eq!(paint.set(PaintChange::Width(1.001)), None, "shows as the same number");
        let red = Color::rgb8(0xff, 0, 0);
        let sent = |filled, width| {
            Some(ToStage::Paint(DrawPaint { fill: red, filled, width, ..DrawPaint::default() }))
        };
        assert_eq!(paint.set(PaintChange::Fill(red)), sent(true, 1.0));
        assert_eq!(paint.set(PaintChange::Fills(false)), sent(false, 1.0));
        assert_eq!(paint.set(PaintChange::Width(4.5)), sent(false, 4.5));
        assert_eq!(paint.set(PaintChange::Fills(true)), sent(true, 4.5), "the colour was kept");
    }

    #[test]
    fn grid_tool_visibility_follows_open_and_tool() {
        let closed = ToolOptionsModel { open: false, tool: Tool::Grid, ..Default::default() };
        assert!(!closed.visible());

        let open = ToolOptionsModel { open: true, tool: Tool::Grid, ..Default::default() };
        assert!(open.visible());
        assert!(open.grid());
        assert!(!open.points());
        assert!(!open.fills());
        assert!(!open.strokes());
        assert!(!open.modes());
    }

    #[test]
    fn paintable_compositions_exclude_self_and_ancestors_and_pick_default() {
        use backstage_core::sample::{self, ids::*};

        let project = sample::bounce();
        // Stage contains Ball (which contains Blinker).
        let for_stage = paintable_compositions(&project, STAGE);
        assert_eq!(for_stage, vec![(BALL, "Ball".into()), (BLINKER, "Blinker".into())]);
        assert_eq!(default_stamp_comp(&project, &for_stage), Some(BALL));

        // Ball cannot paint Stage (Stage contains Ball) or Ball itself, only Blinker.
        let for_ball = paintable_compositions(&project, BALL);
        assert_eq!(for_ball, vec![(BLINKER, "Blinker".into())]);
        assert_eq!(default_stamp_comp(&project, &for_ball), Some(BLINKER));

        // Blinker cannot paint Stage (Stage contains Blinker) or Blinker itself, only Ball.
        assert_eq!(paintable_compositions(&project, BLINKER), vec![(BALL, "Ball".into())]);

        // Nothing else can go in Blinker once Ball is gone.
        let mut isolated = project.clone();
        isolated.compositions.remove(&BALL);
        assert!(paintable_compositions(&isolated, BLINKER).is_empty());
        assert_eq!(usable_stamp(&mut StampBrush::default(), &isolated, BLINKER).comp, None);
    }

    #[test]
    fn a_brush_that_cant_be_used_here_comes_back_where_it_can() {
        use backstage_core::sample::{self, ids::*};

        let project = sample::bounce();
        let mut chosen = StampBrush::default();
        let shown = usable_stamp(&mut chosen, &project, STAGE);
        assert_eq!((shown.comp, chosen.comp), (Some(BALL), Some(BALL)), "the first is a choice");

        // Inside the ball, another stands in, also when the tags change.
        let shown = usable_stamp(&mut chosen, &project, BALL);
        assert_eq!((shown.comp, chosen.comp), (Some(BLINKER), Some(BALL)));
        let asked = StampBrush { tags: vec!["solid".into()], ..shown.clone() };
        chosen = chosen_stamp(asked, &shown, &chosen);
        assert_eq!(usable_stamp(&mut chosen, &project, BALL).comp, Some(BLINKER));
        let back = usable_stamp(&mut chosen, &project, STAGE);
        assert_eq!((back.comp, &back.tags[..]), (Some(BALL), &["solid".to_owned()][..]));

        // Picking another is a new choice.
        let asked = StampBrush { comp: Some(BLINKER), ..back.clone() };
        assert_eq!(chosen_stamp(asked, &back, &chosen).comp, Some(BLINKER));
    }

    #[test]
    fn default_stamp_comp_prefers_non_scene_composition() {
        use backstage_core::sample::{self, ids::*};

        let mut project = sample::scenes();
        // Title is a scene composition; Ball and Blinker are not. Rename them so Title sorts first.
        project.compositions.get_mut(&BALL).unwrap().name = "Zebra".into();
        project.compositions.get_mut(&BLINKER).unwrap().name = "Zebra 2".into();
        let comps = paintable_compositions(&project, STAGE);
        assert!(comps.iter().any(|(id, _)| *id == TITLE));
        assert!(comps.iter().any(|(id, _)| *id == BALL));
        assert_eq!(comps[0].0, TITLE, "scene sorts first alphabetically");
        assert_eq!(default_stamp_comp(&project, &comps), Some(BALL), "prefers non-scene");

        // When only scene compositions are paintable, falls back to the first paintable one.
        let only_scene: Vec<_> = comps.into_iter().filter(|(id, _)| *id == TITLE).collect();
        assert_eq!(default_stamp_comp(&project, &only_scene), Some(TITLE));
    }

    #[test]
    fn tag_chip_toggling_adds_and_removes_preserving_order() {
        let tags = vec!["solid".into(), "floor".into()];
        assert_eq!(toggle_stamp_tag(&tags, "hazard"), ["solid", "floor", "hazard"]);
        assert_eq!(toggle_stamp_tag(&tags, "solid"), ["floor"]);
        assert_eq!(toggle_stamp_tag(&tags, "  "), ["solid", "floor"]);
    }
}
