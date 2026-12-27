//! The stage's zoom: what of it the stage section shows. The editor owns it
//! and the stage mirrors it (ADR 0005): session state, never saved.
//!
//! The stage works out what `Zoom::Fit` comes to, since it has the art's
//! geometry, and reports it (`ToTools::Framing`). Zooming and panning start
//! from there.

use backstage_core::Vec2;
use backstage_protocol::{PointerAt, PointerEvent, ToStage, Zoom};

/// The zooms Ctrl+= and Ctrl+- step through.
const STEPS: [f32; 16] =
    [0.05, 0.1, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0];
/// How far one wheel notch pans, in logical pixels.
const NOTCH_PAN: f32 = 48.0;
/// How far a finger moves, in logical pixels, before its press reaches the
/// stage: a second finger landing within it makes a pinch instead.
const TOUCH_SLOP: f32 = 8.0;
/// Wheel notches, and logical pixels of smooth scrolling, to double the zoom.
const NOTCHES_TO_DOUBLE: f32 = 4.0;
const PIXELS_TO_DOUBLE: f32 = 200.0;

/// Where the stage sits in the stage section: stage point `p` is at
/// `origin + p × scale`, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Framing {
    pub origin: Vec2,
    pub scale: f32,
}

/// A change to the zoom. `size` (of the stage section) and points in it are
/// in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ZoomBy {
    /// This many times closer, keeping what's at this point of the section
    /// there (`None`: its middle).
    Factor(f32, Option<Vec2>),
    /// To the next zoom in (`true`) or out, about the middle.
    Step(bool),
    /// 100%, about the middle.
    Actual,
    /// Moves what's shown by this much.
    Pan(Vec2),
    /// Two fingers: this many times closer, and what was at `from` (where
    /// they were centred) is now at `to` (where they are).
    Pinch { factor: f32, from: Vec2, to: Vec2 },
}

#[derive(Debug, Default)]
pub struct ZoomState {
    zoom: Zoom,
    /// The id of the last `Zoom` sent: only a framing that echoes it is of
    /// this zoom. It only grows, also across stages and documents.
    id: u64,
    /// The stage's last report of this zoom, or `None` while a new `Fit`
    /// is unanswered.
    framing: Option<Framing>,
}

impl ZoomState {
    pub fn framing(&self) -> Option<Framing> {
        self.framing
    }

    /// The stage reported where it sits, following the `Zoom` with id
    /// `zoom`. Older reports were on their way before the last zoom was
    /// sent, and are ignored. True if this one is taken.
    pub fn framed(&mut self, framing: Framing, zoom: u64) -> bool {
        let current = zoom == self.id;
        if current {
            self.framing = Some(framing);
        }
        current
    }

    /// Forgets the report: no stage is showing anything.
    pub fn clear(&mut self) {
        *self = Self { id: self.id, ..Self::default() };
    }

    /// Fits the stage, or the art of a composition entered.
    pub fn fit(&mut self) -> ToStage {
        self.clear();
        self.message()
    }

    /// The zoom, for a stage that just loaded the document; also every
    /// change. Each message has a new id.
    pub fn message(&mut self) -> ToStage {
        self.id += 1;
        ToStage::Zoom { id: self.id, zoom: self.zoom }
    }

    /// Zoom, as logical pixels per stage unit.
    pub fn scale(&self) -> Option<f32> {
        match self.zoom {
            Zoom::At { scale, .. } => Some(scale),
            Zoom::Fit => self.framing.map(|f| f.scale),
        }
    }

    /// The stage point in the middle of a section of `size`, and the scale.
    fn view(&self, size: Vec2) -> Option<(Vec2, f32)> {
        match self.zoom {
            Zoom::At { center, scale } => Some((center.into(), scale)),
            Zoom::Fit => self.framing.map(|f| ((size / 2.0 - f.origin) / f.scale, f.scale)),
        }
    }

    /// The stage point shown at `at` of a section of `size`, once the stage
    /// has said where a fit put it.
    pub fn stage_point(&self, at: Vec2, size: Vec2) -> Option<Vec2> {
        let (center, scale) = self.view(size)?;
        Some(center + (at - size / 2.0) / scale)
    }

    /// Changes the zoom: the message for the stage, or `None` if nothing
    /// changes, or the stage hasn't said where a fit put it yet.
    pub fn change(&mut self, by: ZoomBy, size: Vec2) -> Option<ToStage> {
        let (center, scale) = self.view(size)?;
        let about = |to: f32, at: Vec2| {
            let to = to.clamp(Zoom::MIN, Zoom::MAX);
            let from_middle = at - size / 2.0;
            (center + from_middle / scale - from_middle / to, to)
        };
        let middle = size / 2.0;
        let (center, scale) = match by {
            ZoomBy::Factor(factor, at) => about(scale * factor, at.unwrap_or(middle)),
            ZoomBy::Step(closer) => about(step(scale, closer), middle),
            ZoomBy::Actual => about(1.0, middle),
            ZoomBy::Pan(by) => (center - by / scale, scale),
            ZoomBy::Pinch { factor, from, to } => {
                let held = center + (from - middle) / scale;
                let scale = (scale * factor).clamp(Zoom::MIN, Zoom::MAX);
                (held - (to - middle) / scale, scale)
            }
        };
        if !(center.is_finite() && scale.is_finite()) {
            return None;
        }
        let zoom = Zoom::At { center: center.into(), scale };
        (zoom != self.zoom).then(|| {
            self.zoom = zoom;
            self.message()
        })
    }
}

/// The next of `STEPS` in (`closer`) or out from `scale`, past rounding.
fn step(scale: f32, closer: bool) -> f32 {
    if closer {
        STEPS.into_iter().find(|s| *s > scale * 1.001).unwrap_or(Zoom::MAX)
    } else {
        STEPS.into_iter().rfind(|s| *s < scale * 0.999).unwrap_or(Zoom::MIN)
    }
}

/// What scrolling by `(dx, dy)` over the stage does, with the pointer at
/// `at`: pans (Shift: sideways), or zooms there with Ctrl. `notches`: a
/// mouse wheel's, rather than a touchpad's logical pixels.
pub fn scrolled(dx: f32, dy: f32, notches: bool, shift: bool, ctrl: bool, at: Option<Vec2>) -> ZoomBy {
    if ctrl {
        let double = if notches { NOTCHES_TO_DOUBLE } else { PIXELS_TO_DOUBLE };
        return ZoomBy::Factor((-dy / double).exp2(), at);
    }
    let by = if shift && dx == 0.0 { Vec2::new(dy, 0.0) } else { Vec2::new(dx, dy) };
    ZoomBy::Pan(-by * if notches { NOTCH_PAN } else { 1.0 })
}

/// The button a pan of the stage is held with: the primary one (with Space
/// down), or the middle one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanBy {
    Primary,
    Middle,
}

/// What a button does on the stage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PanInput {
    Down(Vec2),
    Move(Vec2),
    Up(Vec2),
}

/// What to do with one, after [`Panning::input`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PanAction {
    /// Not a pan's: the stage gets it.
    Stage,
    /// Nobody gets it: another gesture has the pointer.
    Ignore,
    /// A pan begins.
    Start,
    /// The pan moves what's shown by this much.
    By(Vec2),
    /// The pan ends here.
    End,
}

/// Who pans the stage, if anyone. A pan belongs to the button that
/// started it: the other one neither ends it nor reaches the stage until
/// its own press is over, and a press the stage already holds (a drag)
/// can't be taken over by a pan.
#[derive(Debug, Default)]
pub struct Panning {
    pan: Option<(PanBy, Vec2)>,
    /// A primary press made during a middle-button pan, which the stage
    /// never heard about: its release is ignored too.
    swallowed: bool,
}

impl Panning {
    pub fn active(&self) -> bool {
        self.pan.is_some()
    }

    /// Routes `input` from `by`. `space`: Space is held over the stage.
    /// `stage_held`: the stage has a primary press of its own.
    pub fn input(&mut self, by: PanBy, input: PanInput, space: bool, stage_held: bool) -> PanAction {
        let owner = self.pan.map(|(owner, _)| owner);
        match (by, input) {
            (_, PanInput::Move(at)) if owner == Some(by) => {
                let Some((_, from)) = self.pan.replace((by, at)) else { unreachable!() };
                PanAction::By(at - from)
            }
            (_, PanInput::Up(_)) if owner == Some(by) => {
                self.pan = None;
                PanAction::End
            }
            (PanBy::Primary, PanInput::Down(_)) if owner.is_some() => {
                self.swallowed = true;
                PanAction::Ignore
            }
            (PanBy::Primary, PanInput::Down(at)) if space && !stage_held => {
                self.pan = Some((by, at));
                PanAction::Start
            }
            (PanBy::Primary, PanInput::Move(_)) if owner.is_some() => PanAction::Ignore,
            (PanBy::Primary, PanInput::Up(_)) if self.swallowed => {
                self.swallowed = false;
                PanAction::Ignore
            }
            (PanBy::Primary, _) => PanAction::Stage,
            (PanBy::Middle, PanInput::Down(at)) if owner.is_none() && !stage_held => {
                self.pan = Some((by, at));
                PanAction::Start
            }
            // The middle button does nothing else.
            (PanBy::Middle, _) => PanAction::Ignore,
        }
    }
}

/// A primary press on the stage, touch held back. A finger's press reaches
/// the stage only once it moves past `TOUCH_SLOP` or lifts: a second finger
/// before that makes a pinch, and the stage never hears of the first one.
/// A mouse press goes straight through, and a pinch on a touchpad leaves it
/// alone.
#[derive(Debug, Default)]
pub struct TouchPress {
    /// A finger's press not yet sent.
    held: Option<PointerAt>,
    /// The press sent reaches the stage, and came from a finger.
    sent: Option<bool>,
    /// Two fingers are down: the first one's moves are the pinch's.
    pinching: bool,
}

impl TouchPress {
    /// What the stage gets for `event`: none, one, or a held-back press and
    /// this. `touch`: a finger's press (for `Down`).
    pub fn input(&mut self, event: PointerEvent, touch: bool) -> Vec<PointerEvent> {
        match event {
            PointerEvent::Down(at) => {
                *self = Self::default();
                if touch {
                    self.held = Some(at);
                    return vec![];
                }
                self.sent = Some(false);
                vec![event]
            }
            PointerEvent::Move(_) if self.pinching => vec![],
            PointerEvent::Move(at) => match self.held {
                Some(from) if Vec2::new(at.x - from.x, at.y - from.y).length() < TOUCH_SLOP => vec![],
                Some(from) => {
                    self.held = None;
                    self.sent = Some(true);
                    vec![PointerEvent::Down(from), event]
                }
                None => vec![event],
            },
            PointerEvent::Up(_) => {
                let held = self.held.take();
                let sent = self.sent.take();
                self.pinching = false;
                match (held, sent) {
                    (Some(from), _) => vec![PointerEvent::Down(from), event],
                    (None, Some(_)) => vec![event],
                    (None, None) => vec![],
                }
            }
            PointerEvent::Leave => vec![event],
        }
    }

    /// Two fingers began a pinch. True if the stage has a finger's press to
    /// cancel (its release still follows, as after Escape).
    pub fn pinch(&mut self) -> bool {
        if self.held.take().is_some() || self.sent.is_some_and(|touch| touch) {
            self.pinching = true;
        }
        self.pinching && self.sent.is_some()
    }
}

/// The zoom as the view bar shows it.
pub fn label(scale: Option<f32>) -> String {
    scale.map_or("–".into(), |s| format!("{:.0}%", s * 100.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: Vec2 = Vec2::new(800.0, 600.0);

    fn fitted() -> ZoomState {
        let mut state = ZoomState::default();
        state.fit();
        assert!(state.framed(Framing { origin: Vec2::new(125.0, 100.0), scale: 0.5 }, 1));
        state
    }

    /// The stage point shown at `at`.
    fn under(state: &ZoomState, at: Vec2) -> Vec2 {
        state.stage_point(at, SIZE).unwrap()
    }

    #[test]
    fn zooming_keeps_whats_under_the_pointer() {
        let mut state = fitted();
        let at = Vec2::new(613.0, 77.0);
        let before = under(&state, at);
        assert_eq!(before, (at - Vec2::new(125.0, 100.0)) / 0.5, "as the stage reported");
        for factor in [3.0, 2.5, 0.2, 1.1] {
            assert!(state.change(ZoomBy::Factor(factor, Some(at)), SIZE).is_some());
            assert!(under(&state, at).abs_diff_eq(before, 1e-2), "{factor}: {:?}", under(&state, at));
        }
        // Also against the limits.
        state.change(ZoomBy::Factor(1e6, Some(at)), SIZE);
        assert_eq!(state.scale(), Some(Zoom::MAX));
        assert!(under(&state, at).abs_diff_eq(before, 1e-2));
        assert_eq!(state.change(ZoomBy::Factor(2.0, Some(at)), SIZE), None, "no closer");
    }

    #[test]
    fn panning_moves_the_stage_with_the_hand() {
        let mut state = fitted();
        let grabbed = under(&state, Vec2::new(300.0, 300.0));
        state.change(ZoomBy::Pan(Vec2::new(40.0, -25.0)), SIZE);
        assert!(under(&state, Vec2::new(340.0, 275.0)).abs_diff_eq(grabbed, 1e-3));
        assert_eq!(state.scale(), Some(0.5));
        assert_eq!(state.change(ZoomBy::Pan(Vec2::ZERO), SIZE), None);
    }

    #[test]
    fn steps_and_actual_size_keep_the_middle() {
        let mut state = fitted();
        let middle = under(&state, SIZE / 2.0);
        for (by, scale) in [
            (ZoomBy::Step(true), 0.75),
            (ZoomBy::Step(true), 1.0),
            (ZoomBy::Step(true), 1.5),
            (ZoomBy::Factor(1.1, None), 1.65),
            (ZoomBy::Step(false), 1.5),
            (ZoomBy::Actual, 1.0),
        ] {
            state.change(by, SIZE);
            assert!((state.scale().unwrap() - scale).abs() < 1e-5, "{by:?}: {:?}", state.scale());
            assert!(under(&state, SIZE / 2.0).abs_diff_eq(middle, 1e-3), "{by:?}");
        }
        assert_eq!((step(32.0, true), step(0.05, false)), (Zoom::MAX, Zoom::MIN));
    }

    /// A fit's answer can be on its way: zooming from the old composition's
    /// framing would jump. So can framings of earlier zooms: only one that
    /// answers the last zoom sent counts.
    #[test]
    fn a_new_fit_waits_for_the_stage() {
        let mut state = fitted();
        let Some(ToStage::Zoom { id: actual, .. }) = state.change(ZoomBy::Actual, SIZE) else { panic!() };
        assert_eq!(state.fit(), ToStage::Zoom { id: actual + 1, zoom: Zoom::Fit });
        assert_eq!(state.change(ZoomBy::Actual, SIZE), None);
        assert_eq!(label(state.scale()), "–");

        // Still on its way when the fit was sent: from 100%, and the fit
        // before it.
        assert!(!state.framed(Framing { origin: Vec2::ZERO, scale: 1.0 }, actual));
        assert!(!state.framed(Framing { origin: Vec2::ZERO, scale: 0.5 }, 1));
        assert_eq!((state.framing(), label(state.scale())), (None, "–".into()));

        assert!(state.framed(Framing { origin: Vec2::ZERO, scale: 7.5 }, actual + 1));
        assert_eq!(label(state.scale()), "750%");
        assert!(state.change(ZoomBy::Actual, SIZE).is_some());

        // Again for a new stage, or document: a new id, the old framing
        // forgotten, and the new id only.
        state.clear();
        let ToStage::Zoom { id, zoom } = state.message() else { panic!() };
        assert_eq!((id, zoom), (actual + 3, Zoom::Fit));
        assert!(!state.framed(Framing { origin: Vec2::ZERO, scale: 7.5 }, actual + 2));
        assert_eq!(state.framing(), None);
    }

    /// Space+drag and middle-drag pans each belong to their button.
    #[test]
    fn a_pan_belongs_to_the_button_that_started_it() {
        use PanAction::*;
        use PanBy::*;
        use PanInput::{Down, Move, Up};
        let (a, b, c) = (Vec2::new(10.0, 10.0), Vec2::new(14.0, 7.0), Vec2::new(20.0, 20.0));

        // Middle-drag; a primary click meanwhile neither ends it nor
        // reaches the stage, even when released after the pan ends.
        let mut pan = Panning::default();
        assert_eq!(pan.input(Middle, Down(a), false, false), Start);
        assert_eq!(pan.input(Middle, Move(b), false, false), By(b - a));
        assert_eq!(pan.input(Primary, Down(b), false, false), Ignore);
        assert_eq!(pan.input(Primary, Move(c), false, false), Ignore);
        assert_eq!(pan.input(Middle, Move(c), false, false), By(c - b));
        assert_eq!(pan.input(Middle, Up(c), false, false), End);
        assert!(!pan.active());
        assert_eq!(pan.input(Primary, Up(c), false, false), Ignore);
        assert_eq!(pan.input(Primary, Down(c), false, false), Stage, "the next press is the stage's");

        // A stage drag keeps the pointer: the middle button does nothing.
        let mut pan = Panning::default();
        assert_eq!(pan.input(Middle, Down(a), false, true), Ignore);
        assert_eq!(pan.input(Middle, Move(b), false, true), Ignore);
        assert_eq!(pan.input(Middle, Up(b), false, true), Ignore);
        assert_eq!(pan.input(Primary, Move(b), false, true), Stage);
        assert_eq!(pan.input(Primary, Up(b), false, true), Stage);

        // Space+drag; the middle button can't take it over or end it.
        let mut pan = Panning::default();
        assert_eq!(pan.input(Primary, Move(a), true, false), Stage, "hovering");
        assert_eq!(pan.input(Primary, Down(a), true, false), Start);
        assert_eq!(pan.input(Middle, Down(a), true, false), Ignore);
        assert_eq!(pan.input(Middle, Up(b), true, false), Ignore);
        assert_eq!(pan.input(Primary, Move(b), false, false), By(b - a), "Space let go mid-pan");
        assert_eq!(pan.input(Primary, Up(b), false, false), End);
        assert_eq!(pan.input(Primary, Down(a), false, false), Stage);
    }

    /// Two fingers pan and zoom at once: what was under them stays under
    /// them.
    #[test]
    fn a_pinch_keeps_whats_under_the_fingers() {
        let mut state = fitted();
        let (from, to) = (Vec2::new(300.0, 200.0), Vec2::new(340.0, 170.0));
        let held = under(&state, from);
        state.change(ZoomBy::Pinch { factor: 1.0, from, to }, SIZE);
        assert!(under(&state, to).abs_diff_eq(held, 1e-3), "a slide pans");
        assert_eq!(state.scale(), Some(0.5));
        let from = to;
        state.change(ZoomBy::Pinch { factor: 3.0, from, to: Vec2::new(500.0, 400.0) }, SIZE);
        assert!(under(&state, Vec2::new(500.0, 400.0)).abs_diff_eq(held, 1e-3));
        assert!((state.scale().unwrap() - 1.5).abs() < 1e-6);
    }

    /// One finger is a pointer, once it's clearly not the first of two.
    #[test]
    fn a_finger_presses_once_it_moves_or_lifts() {
        use PointerEvent::{Down, Move, Up};
        let at = |x: f32| PointerAt::new(x, 10.0);
        let mut press = TouchPress::default();

        // A mouse press goes straight through, and a pinch on a touchpad
        // leaves it alone.
        assert_eq!(press.input(Down(at(0.0)), false), [Down(at(0.0))]);
        assert!(!press.pinch());
        assert_eq!(press.input(Move(at(1.0)), false), [Move(at(1.0))]);
        assert_eq!(press.input(Up(at(1.0)), false), [Up(at(1.0))]);

        // A finger: held back within the slop, then sent with the move.
        assert_eq!(press.input(Down(at(0.0)), true), []);
        assert_eq!(press.input(Move(at(5.0)), false), []);
        assert_eq!(press.input(Move(at(12.0)), false), [Down(at(0.0)), Move(at(12.0))]);
        assert_eq!(press.input(Up(at(12.0)), false), [Up(at(12.0))]);
        assert_eq!(press.input(Up(at(12.0)), false), [], "once, also after a cancel");

        // A tap.
        assert_eq!(press.input(Down(at(0.0)), true), []);
        assert_eq!(press.input(Up(at(2.0)), false), [Down(at(0.0)), Up(at(2.0))]);

        // A second finger within the slop: the stage hears nothing.
        assert_eq!(press.input(Down(at(0.0)), true), []);
        assert!(!press.pinch(), "nothing to cancel");
        assert_eq!(press.input(Move(at(40.0)), false), []);
        assert_eq!(press.input(Up(at(40.0)), false), []);

        // A second finger after the first began a drag: cancelled, then
        // released.
        press.input(Down(at(0.0)), true);
        press.input(Move(at(20.0)), false);
        assert!(press.pinch());
        assert_eq!(press.input(Move(at(40.0)), false), []);
        assert_eq!(press.input(Up(at(40.0)), false), [Up(at(40.0))]);
    }

    #[test]
    fn the_wheel_pans_and_with_ctrl_zooms() {
        let at = Some(Vec2::new(5.0, 6.0));
        assert_eq!(scrolled(0.0, 1.0, true, false, false, at), ZoomBy::Pan(Vec2::new(0.0, -48.0)));
        assert_eq!(scrolled(0.0, 1.0, true, true, false, at), ZoomBy::Pan(Vec2::new(-48.0, 0.0)));
        assert_eq!(scrolled(3.0, 2.0, false, false, false, at), ZoomBy::Pan(Vec2::new(-3.0, -2.0)));
        assert_eq!(scrolled(0.0, -4.0, true, false, true, at), ZoomBy::Factor(2.0, at));
        assert_eq!(scrolled(0.0, 200.0, false, false, true, at), ZoomBy::Factor(0.5, at));
    }
}
