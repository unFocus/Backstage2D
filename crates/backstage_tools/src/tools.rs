//! The tool strip at the stage's left edge: what a press on the stage does
//! (Flash's Tools panel). It's part of the stage's role, not a panel of its
//! own (`docs/specs/editor-panels.md`). The editor owns the tool and the
//! stage mirrors it (ADR 0005): session state, never saved.
//!
//! - Select (V): select, move, scale, and rotate.
//! - Points (A): move points and bend edges (DE-4), with a bar of its own
//!   (`tool_options.rs`).
//! - Rectangle (R), Ellipse (O), and Line (N): a drag draws one (DE-2),
//!   painted with the fill and stroke in the tool's bar.
//! - Pen (P): clicks and drags place a path's points (DE-2).
//! - Text (T): a click adds a text, or edits the words of the one there
//!   (EP-35).
//! - Light (L): a click places a light, a drag sets its radius (DE-40).
//! - Grid Paint (G): drag to stamp composition instances on the level grid.

use backstage_edit::Figure;
use backstage_protocol::{ToStage, Tool};
use gtk::prelude::*;
use relm4::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

/// How a tool shows in the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolInfo {
    pub tool: Tool,
    pub name: &'static str,
    /// Its key, without modifiers.
    pub key: &'static str,
    pub icon: Icon,
}

/// A tool's icon: a stock symbolic one, or one drawn here where the icon
/// theme has none (it has no pointer arrow).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Named(&'static str),
    /// Flash's selection arrow.
    Arrow,
    /// Flash's Subselection: the same arrow, hollow.
    HollowArrow,
    /// The figure itself, in outline.
    Figure(Figure),
    /// A fountain pen's nib.
    Nib,
    /// A tipped paint bucket and a drop.
    Bucket,
    /// A capital T with serifs.
    Letter,
}

/// The strip's tools, top to bottom.
pub fn strip() -> [ToolInfo; Tool::ALL.len()] {
    Tool::ALL.map(info)
}

pub fn info(tool: Tool) -> ToolInfo {
    match tool {
        Tool::Select => ToolInfo { tool, name: "Select", key: "v", icon: Icon::Arrow },
        Tool::Points => ToolInfo { tool, name: "Points", key: "a", icon: Icon::HollowArrow },
        Tool::Rectangle => {
            ToolInfo { tool, name: "Rectangle", key: "r", icon: Icon::Figure(Figure::Rectangle) }
        }
        Tool::Ellipse => ToolInfo { tool, name: "Ellipse", key: "o", icon: Icon::Figure(Figure::Ellipse) },
        Tool::Line => ToolInfo { tool, name: "Line", key: "n", icon: Icon::Figure(Figure::Line) },
        Tool::Pen => ToolInfo { tool, name: "Pen", key: "p", icon: Icon::Nib },
        Tool::Bucket => ToolInfo { tool, name: "Bucket", key: "k", icon: Icon::Bucket },
        Tool::Text => ToolInfo { tool, name: "Text", key: "t", icon: Icon::Letter },
        Tool::Light => {
            ToolInfo { tool, name: "Light", key: "l", icon: Icon::Named("display-brightness-symbolic") }
        }
        Tool::Grid => {
            ToolInfo { tool, name: "Grid Paint", key: "g", icon: Icon::Named("view-grid-symbolic") }
        }
    }
}

/// A button's tooltip: its name and key.
pub fn tooltip(info: &ToolInfo) -> String {
    format!("{} ({})", info.name, info.key.to_uppercase())
}

/// The editor's tool: what it sends the stage when the tool changes, and
/// again to a stage that connects.
#[derive(Debug, Default)]
pub struct ToolState {
    tool: Tool,
}

impl ToolState {
    pub fn tool(&self) -> Tool {
        self.tool
    }

    /// Switches to `tool`: the message for the stage, or `None` if it's
    /// already the tool.
    pub fn set(&mut self, tool: Tool) -> Option<ToStage> {
        (tool != self.tool).then(|| {
            self.tool = tool;
            self.message()
        })
    }

    /// The tool, for a stage that just connected.
    pub fn message(&self) -> ToStage {
        ToStage::Tool(self.tool)
    }
}

/// The strip's widgets: one toggle button per tool, one of them down.
pub struct ToolStrip {
    buttons: Vec<(Tool, gtk::ToggleButton)>,
    /// Set while the strip shows a tool it was told, so the buttons'
    /// signals don't report it back.
    showing: Rc<Cell<bool>>,
}

#[derive(Debug)]
pub enum ToolStripMsg {
    /// Show this tool as chosen (from a key, say).
    Show(Tool),
}

#[derive(Debug)]
pub enum ToolStripOutput {
    /// A button was pressed.
    Chose(Tool),
}

#[relm4::component(pub)]
impl SimpleComponent for ToolStrip {
    type Init = ();
    type Input = ToolStripMsg;
    type Output = ToolStripOutput;

    view! {
        gtk::Box {
            set_orientation: gtk::Orientation::Vertical,
            add_css_class: "linked",
            set_valign: gtk::Align::Start,
            set_margin_all: 4,
        }
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let showing = Rc::new(Cell::new(false));
        let mut buttons: Vec<(Tool, gtk::ToggleButton)> = Vec::new();
        for info in strip() {
            let button = gtk::ToggleButton::new();
            match info.icon {
                Icon::Named(name) => button.set_icon_name(name),
                Icon::Arrow => button.set_child(Some(&arrow_icon(true))),
                Icon::HollowArrow => button.set_child(Some(&arrow_icon(false))),
                Icon::Figure(figure) => button.set_child(Some(&figure_icon(figure))),
                Icon::Nib => button.set_child(Some(&nib_icon())),
                Icon::Bucket => button.set_child(Some(&bucket_icon())),
                Icon::Letter => button.set_child(Some(&letter_icon())),
            }
            button.set_tooltip_text(Some(&tooltip(&info)));
            button.update_property(&[gtk::accessible::Property::Label(info.name)]);
            // Keys belong to the stage's shortcuts, not the buttons.
            button.set_focus_on_click(false);
            button.set_active(info.tool == Tool::default());
            if let Some((_, first)) = buttons.first() {
                button.set_group(Some(first));
            }
            let (s, showing) = (sender.clone(), showing.clone());
            button.connect_toggled(move |b| {
                if b.is_active() && !showing.get() {
                    let _ = s.output(ToolStripOutput::Chose(info.tool));
                }
            });
            root.append(&button);
            buttons.push((info.tool, button));
        }
        let model = ToolStrip { buttons, showing };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: ToolStripMsg, _: ComponentSender<Self>) {
        let ToolStripMsg::Show(tool) = msg;
        self.showing.set(true);
        for (t, button) in &self.buttons {
            if *t == tool {
                button.set_active(true);
            }
        }
        self.showing.set(false);
    }
}

/// A 16 px pointer arrow in the theme's foreground colour, the size of a
/// symbolic icon: solid, or only its outline.
fn arrow_icon(solid: bool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(16);
    area.set_content_height(16);
    area.set_draw_func(move |area, cr, _, _| {
        let c = area.color();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
        // Tip at the top left; a notch where the tail leaves the head.
        let points =
            [(4.0, 1.5), (4.0, 13.5), (7.0, 10.5), (9.3, 15.0), (11.2, 14.0), (9.0, 9.7), (13.0, 9.7)];
        cr.move_to(points[0].0, points[0].1);
        for &(x, y) in &points[1..] {
            cr.line_to(x, y);
        }
        cr.close_path();
        if solid {
            let _ = cr.fill();
        } else {
            cr.set_line_width(1.2);
            let _ = cr.stroke();
        }
    });
    area
}

/// A 16 px outline of `figure` in the theme's foreground colour.
fn figure_icon(figure: Figure) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(16);
    area.set_content_height(16);
    area.set_draw_func(move |area, cr, _, _| {
        let c = area.color();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
        cr.set_line_width(1.5);
        match figure {
            Figure::Rectangle => cr.rectangle(1.75, 3.75, 12.5, 8.5),
            Figure::Ellipse => cr.arc(8.0, 8.0, 6.25, 0.0, std::f64::consts::TAU),
            Figure::Line => {
                cr.move_to(2.5, 13.5);
                cr.line_to(13.5, 2.5);
            }
        }
        let _ = cr.stroke();
    });
    area
}

/// A 16 px pen nib, point down to the left, in the theme's foreground
/// colour.
fn nib_icon() -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(16);
    area.set_content_height(16);
    area.set_draw_func(move |area, cr, _, _| {
        let c = area.color();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
        cr.set_line_width(1.3);
        // The nib's outline, from its point round the shoulders.
        cr.move_to(1.8, 14.2);
        cr.line_to(4.2, 5.8);
        cr.line_to(9.0, 3.6);
        cr.line_to(12.4, 7.0);
        cr.line_to(10.2, 11.8);
        cr.close_path();
        let _ = cr.stroke();
        // The slit and its hole, and the holder's end.
        cr.move_to(1.8, 14.2);
        cr.line_to(6.6, 9.4);
        let _ = cr.stroke();
        cr.arc(7.2, 8.8, 1.3, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        cr.set_line_width(2.2);
        cr.move_to(9.8, 1.8);
        cr.line_to(14.2, 6.2);
        let _ = cr.stroke();
    });
    area
}

/// A 16 px paint bucket tipped to the right, with a drop falling from it, in
/// the theme's foreground colour.
fn bucket_icon() -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(16);
    area.set_content_height(16);
    area.set_draw_func(move |area, cr, _, _| {
        let c = area.color();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
        cr.set_line_width(1.3);
        // The bucket: a square on its corner, its lower half full.
        cr.move_to(6.8, 2.6);
        cr.line_to(12.4, 8.2);
        cr.line_to(6.8, 13.8);
        cr.line_to(1.2, 8.2);
        cr.close_path();
        let _ = cr.stroke();
        cr.move_to(1.2, 8.2);
        cr.line_to(12.4, 8.2);
        cr.line_to(6.8, 13.8);
        cr.close_path();
        let _ = cr.fill();
        // The handle.
        cr.move_to(6.8, 7.0);
        cr.line_to(6.8, 0.8);
        let _ = cr.stroke();
        // The drop.
        cr.move_to(14.0, 9.4);
        cr.curve_to(15.0, 11.4, 15.6, 12.2, 15.6, 13.2);
        cr.curve_to(15.6, 15.4, 12.4, 15.4, 12.4, 13.2);
        cr.curve_to(12.4, 12.2, 13.0, 11.4, 14.0, 9.4);
        let _ = cr.fill();
    });
    area
}

/// A 16 px capital T with serifs, in the theme's foreground colour.
fn letter_icon() -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_width(16);
    area.set_content_height(16);
    area.set_draw_func(move |area, cr, _, _| {
        let c = area.color();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
        // The bar and the serifs at its ends, the stem, and its foot.
        for (x, y, w, h) in [
            (2.0, 2.0, 12.0, 1.8),
            (2.0, 2.0, 1.3, 4.0),
            (12.7, 2.0, 1.3, 4.0),
            (7.0, 2.0, 2.0, 12.0),
            (5.0, 12.8, 6.0, 1.2),
        ] {
            cr.rectangle(x, y, w, h);
        }
        let _ = cr.fill();
    });
    area
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strip_lists_each_tool_once_with_its_own_key() {
        let strip = strip();
        assert_eq!(strip.map(|i| i.tool), Tool::ALL, "every tool, in order");
        assert_eq!(strip[0].tool, Tool::default(), "Select first, and chosen at the start");
        let mut keys: Vec<_> = strip.iter().map(|i| i.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), strip.len());
        assert_eq!(tooltip(&info(Tool::Light)), "Light (L)");
        assert_eq!(tooltip(&info(Tool::Grid)), "Grid Paint (G)");
    }

    #[test]
    fn the_stage_hears_of_a_tool_only_when_it_changes() {
        let mut state = ToolState::default();
        assert_eq!(state.set(Tool::Select), None, "already selecting");
        assert_eq!(state.set(Tool::Light), Some(ToStage::Tool(Tool::Light)));
        assert_eq!(state.set(Tool::Light), None);
        assert_eq!(state.tool(), Tool::Light);
        assert_eq!(state.message(), ToStage::Tool(Tool::Light), "and again on connect");
    }
}
