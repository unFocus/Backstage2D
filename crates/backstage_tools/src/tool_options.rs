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

use crate::properties::{escape_leaves_fields, from_rgba, moved, show_color, show_number, spin};
use backstage_core::Color;
use backstage_edit::{DrawMode, DrawPaint, Figure};
use backstage_protocol::{PenAction, PenState, PointsAction, PointsState, ToStage, Tool};
use gtk::prelude::*;
use relm4::prelude::*;
use std::cell::Cell;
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

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ToolOptionsModel {
    /// A project is open.
    pub open: bool,
    pub tool: Tool,
    pub points: PointsState,
    pub pen: PenState,
    pub paint: CurrentPaint,
    pub mode: DrawMode,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToolOptionsOutput {
    Points(PointsAction),
    Pen(PenAction),
    Paint(PaintChange),
    Mode(DrawMode),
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
    fn shows(&self) -> bool {
        self.open && (self.points() || self.fills() || self.strokes())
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

pub struct ToolOptions {
    shown: ToolOptionsModel,
    buttons: Vec<(Action, gtk::Button)>,
    fill: PaintControls,
    stroke: PaintControls,
    width: gtk::SpinButton,
    modes: gtk::Box,
    mode_buttons: Vec<(DrawMode, gtk::ToggleButton)>,
    /// Set while the bar shows values it was told, so its widgets' signals
    /// don't report them back.
    showing: Rc<Cell<bool>>,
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
            set_visible: model.shown.shows(),
            // The pen's own buttons leave no room beside them for the modes.
            #[watch]
            set_orientation: if model.shown.pen() {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            },

            #[name = "row"]
            gtk::Box {
                set_spacing: 2,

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
        let model = ToolOptions {
            modes,
            mode_buttons: mode_buttons.to_vec(),
            shown: ToolOptionsModel::default(),
            buttons: buttons.to_vec(),
            fill: PaintControls::new("Fill", &report, PaintChange::Fills, PaintChange::Fill),
            stroke: PaintControls::new("Stroke", &report, PaintChange::Strokes, PaintChange::Stroke),
            width,
            showing,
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
        root.add_controller(escape_leaves_fields());
        model.show();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, shown: ToolOptionsModel, _: ComponentSender<Self>) {
        self.shown = shown;
        self.show();
    }
}

impl ToolOptions {
    fn show(&self) {
        let ToolOptionsModel { paint, .. } = self.shown;
        self.showing.set(true);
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
        self.showing.set(false);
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
        assert!(!m.shows());
        m.tool = Tool::Points;
        assert!(!m.shows(), "no project");
        m.open = true;
        assert!(m.shows());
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
            (m.shows(), m.points(), m.fills(), m.strokes())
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
}
