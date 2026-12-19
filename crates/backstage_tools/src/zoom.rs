//! The stage's zoom: what of it the stage section shows. The editor owns it
//! and the stage mirrors it (ADR 0005): session state, never saved.
//!
//! The stage works out what `Zoom::Fit` comes to, since it has the art's
//! geometry, and reports it (`ToTools::Framing`). Zooming and panning start
//! from there.

use backstage_core::Vec2;
use backstage_protocol::{ToStage, Zoom};

/// The zooms Ctrl+= and Ctrl+- step through.
const STEPS: [f32; 16] =
    [0.05, 0.1, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 32.0];
/// How far one wheel notch pans, in logical pixels.
const NOTCH_PAN: f32 = 48.0;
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
}

#[derive(Debug, Default)]
pub struct ZoomState {
    zoom: Zoom,
    /// The stage's last report, or `None` while a new `Fit` is unanswered.
    framing: Option<Framing>,
}

impl ZoomState {
    pub fn framing(&self) -> Option<Framing> {
        self.framing
    }

    /// The stage reported where it sits.
    pub fn framed(&mut self, framing: Framing) {
        self.framing = Some(framing);
    }

    /// Forgets the report: no stage is showing anything.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Fits the stage, or the art of a composition entered.
    pub fn fit(&mut self) -> ToStage {
        self.clear();
        self.message()
    }

    /// The zoom, for a stage that just loaded the document.
    pub fn message(&self) -> ToStage {
        ToStage::Zoom(self.zoom)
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
        state.framed(Framing { origin: Vec2::new(125.0, 100.0), scale: 0.5 });
        state
    }

    /// The stage point shown at `at`.
    fn under(state: &ZoomState, at: Vec2) -> Vec2 {
        let (center, scale) = state.view(SIZE).unwrap();
        center + (at - SIZE / 2.0) / scale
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
    /// framing would jump.
    #[test]
    fn a_new_fit_waits_for_the_stage() {
        let mut state = fitted();
        state.change(ZoomBy::Actual, SIZE);
        assert_eq!(state.fit(), ToStage::Zoom(Zoom::Fit));
        assert_eq!(state.change(ZoomBy::Actual, SIZE), None);
        assert_eq!(label(state.scale()), "–");
        state.framed(Framing { origin: Vec2::ZERO, scale: 7.5 });
        assert_eq!(label(state.scale()), "750%");
        assert!(state.change(ZoomBy::Actual, SIZE).is_some());
        assert_eq!(state.message(), ToStage::Zoom(state.zoom), "and again on connect");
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
