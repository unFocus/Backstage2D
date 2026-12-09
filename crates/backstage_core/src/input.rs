//! Input as `step` sees it: one [`InputFrame`] per logic tick, built by an
//! [`InputState`] from the events that arrived since the last tick, and read
//! through the project's named actions. Serializable, so a recorded replay
//! is a list of frames. See ADR 0008's "The fixed tick and input (M6)" note.
//!
//! Core knows no windowing library: the player translates its events into
//! [`InputEvent`]s, keys by physical position (W3C `code` names, so WASD
//! stays put on any layout) and the pointer in stage coordinates.

use crate::geom::Vec2;
use crate::project::Project;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::collections::BTreeSet;
use std::fmt;
use std::str::FromStr;

macro_rules! keys {
    ($($variant:ident),* $(,)?) => {
        /// A physical key, named in files by its W3C `KeyboardEvent.code`
        /// (`"KeyA"`, `"ArrowLeft"`, `"Space"`).
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub enum Key {
            $($variant),*
        }

        impl Key {
            /// Every key, in order.
            pub const ALL: &'static [Key] = &[$(Key::$variant),*];

            /// Its W3C `code` name.
            pub fn name(self) -> &'static str {
                match self {
                    $(Key::$variant => stringify!($variant)),*
                }
            }
        }

        impl FromStr for Key {
            type Err = ParseKeyError;

            fn from_str(s: &str) -> Result<Self, Self::Err> {
                match s {
                    $(stringify!($variant) => Ok(Key::$variant),)*
                    _ => Err(ParseKeyError(s.to_owned())),
                }
            }
        }
    };
}

keys! {
    KeyA, KeyB, KeyC, KeyD, KeyE, KeyF, KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM,
    KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU, KeyV, KeyW, KeyX, KeyY, KeyZ,
    Digit0, Digit1, Digit2, Digit3, Digit4, Digit5, Digit6, Digit7, Digit8, Digit9,
    ArrowUp, ArrowDown, ArrowLeft, ArrowRight,
    Space, Enter, Escape, Tab, Backspace,
    ShiftLeft, ShiftRight, ControlLeft, ControlRight, AltLeft, AltRight,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown key {0:?} (expected a W3C key code such as \"KeyA\" or \"ArrowLeft\")")]
pub struct ParseKeyError(String);

impl fmt::Display for Key {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl Serialize for Key {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.name())
    }
}

impl<'de> Deserialize<'de> for Key {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?.parse().map_err(de::Error::custom)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
}

/// What a named action listens to. Gamepad buttons and axes come later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Binding {
    Key(Key),
    Pointer(PointerButton),
}

/// One thing that happened, as the player reports it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InputEvent {
    KeyDown(Key),
    KeyUp(Key),
    /// The pointer, in stage coordinates (it can be outside the stage).
    PointerMoved(Vec2),
    /// The pointer left the window.
    PointerLeft,
    PointerDown(PointerButton),
    PointerUp(PointerButton),
    /// A pointer press was cancelled by the OS or browser (e.g. palm rejection
    /// or an edge swipe): drops the held state without reporting a release.
    PointerCancelled(PointerButton),
    /// The window lost focus: everything held is let go.
    ReleaseAll,
}

/// What was held, and what changed, during one tick.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputFrame {
    /// Held at the end of the tick.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub held: BTreeSet<Binding>,
    /// Went down during the tick (even if it also came up again).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub pressed: BTreeSet<Binding>,
    /// Came up during the tick.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub released: BTreeSet<Binding>,
    /// Where the pointer is, in stage coordinates; `None` outside the window.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pointer: Option<Vec2>,
}

impl InputFrame {
    /// Whether any of the action's bindings is held. An action the project
    /// doesn't define is never held.
    pub fn held(&self, project: &Project, action: &str) -> bool {
        self.any(project, action, &self.held)
    }

    /// Whether any of the action's bindings went down this tick.
    pub fn pressed(&self, project: &Project, action: &str) -> bool {
        self.any(project, action, &self.pressed)
    }

    /// Whether any of the action's bindings came up this tick.
    pub fn released(&self, project: &Project, action: &str) -> bool {
        self.any(project, action, &self.released)
    }

    pub fn key_held(&self, key: Key) -> bool {
        self.held.contains(&Binding::Key(key))
    }

    pub fn pointer(&self) -> Option<Vec2> {
        self.pointer
    }

    fn any(&self, project: &Project, action: &str, set: &BTreeSet<Binding>) -> bool {
        project.actions.get(action).is_some_and(|bindings| bindings.iter().any(|b| set.contains(b)))
    }
}

/// Collects events between ticks into the next [`InputFrame`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InputState {
    held: BTreeSet<Binding>,
    pressed: BTreeSet<Binding>,
    released: BTreeSet<Binding>,
    pointer: Option<Vec2>,
}

impl InputState {
    pub fn apply(&mut self, event: InputEvent) {
        let (down, binding) = match event {
            InputEvent::KeyDown(k) => (true, Binding::Key(k)),
            InputEvent::KeyUp(k) => (false, Binding::Key(k)),
            InputEvent::PointerDown(b) => (true, Binding::Pointer(b)),
            InputEvent::PointerUp(b) => (false, Binding::Pointer(b)),
            InputEvent::PointerCancelled(b) => {
                let binding = Binding::Pointer(b);
                self.held.remove(&binding);
                self.pressed.remove(&binding);
                self.pointer = None;
                return;
            }
            InputEvent::PointerMoved(at) => return self.pointer = Some(at),
            InputEvent::PointerLeft => return self.pointer = None,
            InputEvent::ReleaseAll => {
                let held = std::mem::take(&mut self.held);
                self.released.extend(held);
                return;
            }
        };
        if down {
            // Key repeat sends more downs; only the first presses.
            if self.held.insert(binding) {
                self.pressed.insert(binding);
            }
        } else if self.held.remove(&binding) {
            self.released.insert(binding);
        }
    }

    /// The frame for the tick about to run. What went down or up is
    /// reported once, in this frame; what's held carries on.
    pub fn take_frame(&mut self) -> InputFrame {
        InputFrame {
            held: self.held.clone(),
            pressed: std::mem::take(&mut self.pressed),
            released: std::mem::take(&mut self.released),
            pointer: self.pointer,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use InputEvent::*;

    const LEFT: Binding = Binding::Key(Key::ArrowLeft);

    fn with_actions() -> Project {
        let mut p = crate::sample::bounce();
        p.actions.insert("left".into(), vec![Binding::Key(Key::ArrowLeft), Binding::Key(Key::KeyA)]);
        p.actions.insert(
            "launch".into(),
            vec![Binding::Key(Key::Space), Binding::Pointer(PointerButton::Primary)],
        );
        p
    }

    fn frame(events: &[InputEvent], state: &mut InputState) -> InputFrame {
        for &e in events {
            state.apply(e);
        }
        state.take_frame()
    }

    #[test]
    fn a_hold_presses_once_then_stays_held() {
        let mut s = InputState::default();
        let first = frame(&[KeyDown(Key::ArrowLeft)], &mut s);
        assert!(first.held.contains(&LEFT) && first.pressed.contains(&LEFT));
        let second = frame(&[KeyDown(Key::ArrowLeft)], &mut s); // a key repeat
        assert!(second.held.contains(&LEFT) && second.pressed.is_empty(), "{second:?}");
        let third = frame(&[KeyUp(Key::ArrowLeft)], &mut s);
        assert!(!third.held.contains(&LEFT) && third.released.contains(&LEFT));
        assert_eq!(frame(&[], &mut s), InputFrame::default(), "and then nothing");
    }

    #[test]
    fn a_tap_within_one_tick_is_not_lost() {
        let mut s = InputState::default();
        let f = frame(&[KeyDown(Key::Space), KeyUp(Key::Space)], &mut s);
        let space = Binding::Key(Key::Space);
        assert!(f.pressed.contains(&space) && f.released.contains(&space) && !f.held.contains(&space));
    }

    #[test]
    fn letting_go_of_everything() {
        let mut s = InputState::default();
        frame(&[KeyDown(Key::KeyA), PointerDown(PointerButton::Primary)], &mut s);
        let f = frame(&[ReleaseAll], &mut s);
        assert!(f.held.is_empty());
        assert_eq!(f.released.len(), 2);
    }

    #[test]
    fn actions_listen_to_any_of_their_bindings() {
        let p = with_actions();
        let mut s = InputState::default();
        let f = frame(&[KeyDown(Key::KeyA)], &mut s);
        assert!(f.held(&p, "left") && f.pressed(&p, "left"));
        assert!(!f.held(&p, "launch") && !f.held(&p, "no such action"));
        let f = frame(&[PointerDown(PointerButton::Primary)], &mut s);
        assert!(f.pressed(&p, "launch") && f.held(&p, "left") && !f.pressed(&p, "left"));
        let f = frame(&[KeyUp(Key::KeyA)], &mut s);
        assert!(f.released(&p, "left") && !f.held(&p, "left"));
        assert!(f.key_held(Key::KeyA) == f.held.contains(&Binding::Key(Key::KeyA)));
    }

    #[test]
    fn cancelled_pointer_clears_hold_without_reporting_release() {
        let mut s = InputState::default();
        let down = frame(&[PointerMoved(Vec2::new(10.0, 20.0)), PointerDown(PointerButton::Primary)], &mut s);
        assert!(down.held.contains(&Binding::Pointer(PointerButton::Primary)));
        let cancelled = frame(&[PointerCancelled(PointerButton::Primary)], &mut s);
        assert!(cancelled.held.is_empty());
        assert!(cancelled.released.is_empty(), "cancellation is not a tap release");
        assert_eq!(cancelled.pointer(), None);

        // Started and cancelled within the same tick leaves no press either.
        let same_tick = frame(
            &[
                PointerMoved(Vec2::new(5.0, 5.0)),
                PointerDown(PointerButton::Primary),
                PointerCancelled(PointerButton::Primary),
            ],
            &mut s,
        );
        assert!(same_tick.held.is_empty());
        assert!(same_tick.pressed.is_empty());
        assert!(same_tick.released.is_empty());
        assert_eq!(same_tick.pointer(), None);
    }

    #[test]
    fn the_pointer_follows_moves_and_leaves() {
        let mut s = InputState::default();
        assert_eq!(
            frame(&[PointerMoved(Vec2::new(10.0, 20.0))], &mut s).pointer(),
            Some(Vec2::new(10.0, 20.0))
        );
        assert_eq!(frame(&[], &mut s).pointer(), Some(Vec2::new(10.0, 20.0)), "it stays put");
        assert_eq!(frame(&[PointerLeft], &mut s).pointer(), None);
    }

    #[test]
    fn every_key_name_reads_back() {
        for &key in Key::ALL {
            assert_eq!(key.name().parse::<Key>(), Ok(key));
            let text = ron::to_string(&key).unwrap();
            assert_eq!(ron::from_str::<Key>(&text).unwrap(), key, "{text}");
        }
        assert_eq!(ron::to_string(&Key::ArrowLeft).unwrap(), "\"ArrowLeft\"");
        assert!("Left".parse::<Key>().is_err());
    }

    #[test]
    fn frames_round_trip_through_ron() {
        let mut s = InputState::default();
        let f = frame(
            &[KeyDown(Key::KeyW), PointerMoved(Vec2::new(1.5, -2.0)), PointerDown(PointerButton::Middle)],
            &mut s,
        );
        let text = ron::to_string(&f).unwrap();
        assert_eq!(ron::from_str::<InputFrame>(&text).unwrap(), f);
        assert_eq!(ron::to_string(&InputFrame::default()).unwrap(), "()", "an idle tick is tiny");
    }
}
