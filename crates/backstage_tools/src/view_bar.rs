//! The view bar at the stage's bottom right: how the stage is shown. Like
//! the tool strip it's part of the stage, not a panel of its own
//! (`docs/specs/editor-panels.md`). It only shows state and reports presses:
//! the zoom is `zoom.rs`'s, the preview light an editor pref.

use crate::app::primary_shortcut;
use crate::zoom;
use gtk::prelude::*;
use relm4::prelude::*;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ViewBarModel {
    /// A project is open.
    pub open: bool,
    /// The shown composition is lit, so a light changes something.
    pub lit: bool,
    pub preview_light: bool,
    /// Logical pixels per stage unit, once known.
    pub scale: Option<f32>,
}

#[derive(Debug)]
pub enum ViewBarOutput {
    /// The light button was pressed, to turn the preview light on or off.
    PreviewLight(bool),
    Step(bool),
    Actual,
    Fit,
}

/// The light button's tooltip.
fn light_tooltip(model: &ViewBarModel) -> String {
    if model.lit {
        format!("Preview light ({})", primary_shortcut(true, "L"))
    } else {
        "Preview light (this composition isn't lit)".into()
    }
}

#[relm4::component(pub)]
impl SimpleComponent for ViewBar {
    type Init = ();
    type Input = ViewBarModel;
    type Output = ViewBarOutput;

    view! {
        gtk::Box {
            add_css_class: "backstage-view-bar",
            set_halign: gtk::Align::End,
            set_valign: gtk::Align::End,
            set_margin_all: 8,
            set_spacing: 2,
            #[watch]
            set_visible: model.shown.open,

            // Keys belong to the stage's shortcuts, not the buttons.
            gtk::ToggleButton {
                set_icon_name: "display-brightness-symbolic",
                add_css_class: "flat",
                set_focus_on_click: false,
                update_property: &[gtk::accessible::Property::Label("Preview light")],
                #[watch]
                set_tooltip_text: Some(&light_tooltip(&model.shown)),
                #[watch]
                set_sensitive: model.shown.lit,
                #[watch]
                #[block_signal(toggled)]
                set_active: model.shown.preview_light,
                connect_toggled[sender] => move |b| {
                    let _ = sender.output(ViewBarOutput::PreviewLight(b.is_active()));
                } @toggled,
            },
            gtk::Separator { set_orientation: gtk::Orientation::Vertical },
            gtk::Button {
                set_icon_name: "zoom-out-symbolic",
                add_css_class: "flat",
                set_focus_on_click: false,
                set_tooltip_text: Some(&format!("Zoom out ({})", primary_shortcut(false, "-"))),
                connect_clicked[sender] => move |_| { let _ = sender.output(ViewBarOutput::Step(false)); },
            },
            gtk::Button {
                add_css_class: "flat",
                set_focus_on_click: false,
                set_width_request: 64,
                set_tooltip_text: Some(&format!("Zoom to 100% ({})", primary_shortcut(false, "1"))),
                #[watch]
                set_label: &zoom::label(model.shown.scale),
                connect_clicked[sender] => move |_| { let _ = sender.output(ViewBarOutput::Actual); },
            },
            gtk::Button {
                set_icon_name: "zoom-in-symbolic",
                add_css_class: "flat",
                set_focus_on_click: false,
                set_tooltip_text: Some(&format!("Zoom in ({})", primary_shortcut(false, "="))),
                connect_clicked[sender] => move |_| { let _ = sender.output(ViewBarOutput::Step(true)); },
            },
            gtk::Button {
                set_icon_name: "zoom-fit-best-symbolic",
                add_css_class: "flat",
                set_focus_on_click: false,
                set_tooltip_text: Some(&format!("Fit ({})", primary_shortcut(false, "0"))),
                connect_clicked[sender] => move |_| { let _ = sender.output(ViewBarOutput::Fit); },
            },
        }
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let model = ViewBar { shown: ViewBarModel::default() };
        let widgets = view_output!();
        ComponentParts { model, widgets }
    }

    fn update(&mut self, shown: ViewBarModel, _: ComponentSender<Self>) {
        self.shown = shown;
    }
}

pub struct ViewBar {
    shown: ViewBarModel,
}
