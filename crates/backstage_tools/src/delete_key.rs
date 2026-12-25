//! Delete and Backspace, which the stage and the outliner each handle while
//! they have the focus (EP-24). Whether a press is a repeat of a key held
//! down is told for the whole window: the focus can move while it's down.

use gtk::{gdk, glib, prelude::*};
use relm4::gtk;
use std::cell::Cell;
use std::rc::Rc;

/// Whether the key is held down. GTK doesn't say which presses are repeats:
/// they're the ones with no release since the last.
#[derive(Debug, Clone, Default)]
pub struct DeleteKey {
    down: Rc<Cell<bool>>,
    repeat: Rc<Cell<bool>>,
}

impl DeleteKey {
    fn press(&self) {
        self.repeat.set(self.down.replace(true));
    }

    fn release(&self) {
        self.down.set(false);
    }

    /// Follows the key anywhere in `window`, ahead of its widgets.
    pub fn watch(&self, window: &gtk::ApplicationWindow) {
        let controller = gtk::EventControllerKey::new();
        controller.set_propagation_phase(gtk::PropagationPhase::Capture);
        let key = self.clone();
        controller.connect_key_pressed(move |_, pressed, _, _| {
            if deletes(pressed) {
                key.press();
            }
            glib::Propagation::Proceed
        });
        let key = self.clone();
        controller.connect_key_released(move |_, released, _, _| {
            if deletes(released) {
                key.release();
            }
        });
        window.add_controller(controller);
        // A window left while the key was down never hears it go up.
        let key = self.clone();
        window.connect_is_active_notify(move |_| key.release());
    }

    /// Calls `pressed` with whether it's a repeat, and whether Shift is down,
    /// for each press while `widget` or something in it has the focus and
    /// `wanted` says so.
    pub fn connect(
        &self,
        widget: &impl IsA<gtk::Widget>,
        wanted: impl Fn() -> bool + 'static,
        pressed: impl Fn(bool, bool) + 'static,
    ) {
        let controller = gtk::EventControllerKey::new();
        let repeat = self.repeat.clone();
        controller.connect_key_pressed(move |_, key, _, state| {
            if !deletes(key) || !wanted() {
                return glib::Propagation::Proceed;
            }
            pressed(repeat.get(), state.contains(gdk::ModifierType::SHIFT_MASK));
            glib::Propagation::Stop
        });
        widget.add_controller(controller);
    }
}

fn deletes(key: gdk::Key) -> bool {
    matches!(key, gdk::Key::Delete | gdk::Key::KP_Delete | gdk::Key::BackSpace)
}

#[cfg(test)]
mod tests {
    use super::DeleteKey;

    #[test]
    fn presses_repeat_until_the_key_goes_up() {
        let key = DeleteKey::default();
        let press = || {
            key.press();
            key.repeat.get()
        };
        assert_eq!([press(), press(), press()], [false, true, true]);
        key.release();
        assert!(!press(), "a new press");
    }
}
