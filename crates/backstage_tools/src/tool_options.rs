//! What the current tool can do beside pressing on the stage: a short bar
//! at the stage's top left, next to the tool strip. Part of the stage, not a
//! panel (`docs/specs/editor-panels.md`). Nothing in a tool needs a
//! modifier key only: a pen has none (DE-9).
//!
//! - Points (DE-4): add, delete, corner, smooth, for the selected points.
//!   The stage says which have something to do (`ToTools::Points`).
//!
//! Tools without options show no bar.

use backstage_protocol::{PointsAction, PointsState, Tool};
use gtk::prelude::*;
use relm4::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ToolOptionsModel {
    /// A project is open.
    pub open: bool,
    pub tool: Tool,
    pub points: PointsState,
}

/// One of the bar's buttons.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Button {
    action: PointsAction,
    name: &'static str,
    tooltip: &'static str,
}

const BUTTONS: [Button; 4] = [
    Button {
        action: PointsAction::Add,
        name: "Add point",
        tooltip: "Add a point between the selected ones (or Alt-click an edge)",
    },
    Button {
        action: PointsAction::Delete,
        name: "Delete points",
        tooltip: "Delete the selected points (Delete)",
    },
    Button {
        action: PointsAction::Corner,
        name: "Corner",
        tooltip: "Make the selected points corners (or Alt-click one)",
    },
    Button {
        action: PointsAction::Smooth,
        name: "Smooth",
        tooltip: "Make the selected points smooth (or Alt-click one)",
    },
];

impl ToolOptionsModel {
    fn shows(&self) -> bool {
        self.open && self.tool == Tool::Points
    }

    fn enabled(&self, action: PointsAction) -> bool {
        let p = &self.points;
        match action {
            PointsAction::Add => p.add,
            PointsAction::Delete => p.delete,
            PointsAction::Nudge(..) => p.selected > 0,
            PointsAction::Corner => p.corner,
            PointsAction::Smooth => p.smooth,
        }
    }

    /// What the bar says: how many points are selected, or how to get some.
    fn label(&self) -> String {
        match (self.points.shape, self.points.selected) {
            (false, _) => "Click a shape".into(),
            (true, 0) => "Click a point".into(),
            (true, 1) => "1 point".into(),
            (true, n) => format!("{n} points"),
        }
    }
}

pub struct ToolOptions {
    shown: ToolOptionsModel,
    buttons: Vec<(PointsAction, gtk::Button)>,
}

#[relm4::component(pub)]
impl SimpleComponent for ToolOptions {
    type Init = ();
    type Input = ToolOptionsModel;
    type Output = PointsAction;

    view! {
        gtk::Box {
            add_css_class: "backstage-view-bar",
            set_spacing: 2,
            #[watch]
            set_visible: model.shown.shows(),

            #[name = "label"]
            gtk::Label {
                set_width_chars: 13,
                #[watch]
                set_label: &model.shown.label(),
            },
        }
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let buttons = BUTTONS.map(|info| {
            let button = gtk::Button::new();
            match info.action {
                PointsAction::Add => button.set_icon_name("list-add-symbolic"),
                PointsAction::Corner => button.set_child(Some(&point_icon(false))),
                PointsAction::Smooth => button.set_child(Some(&point_icon(true))),
                PointsAction::Delete | PointsAction::Nudge(..) => {
                    button.set_icon_name("list-remove-symbolic")
                }
            }
            button.add_css_class("flat");
            // Keys belong to the stage's shortcuts, not the buttons.
            button.set_focus_on_click(false);
            button.set_tooltip_text(Some(info.tooltip));
            button.update_property(&[gtk::accessible::Property::Label(info.name)]);
            button.set_sensitive(false);
            let s = sender.clone();
            button.connect_clicked(move |_| {
                let _ = s.output(info.action);
            });
            (info.action, button)
        });
        let model = ToolOptions { shown: ToolOptionsModel::default(), buttons: buttons.to_vec() };
        let widgets = view_output!();
        model.buttons.iter().for_each(|(_, b)| root.append(b));
        ComponentParts { model, widgets }
    }

    fn update(&mut self, shown: ToolOptionsModel, _: ComponentSender<Self>) {
        self.shown = shown;
        for (action, button) in &self.buttons {
            button.set_sensitive(shown.enabled(*action));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_points_tool_has_a_bar_and_says_whats_next() {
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
        assert_eq!(BUTTONS.map(|b| m.enabled(b.action)), [true, false, false, true]);
    }
}
