//! The camera: where the view looks, as world state. A first slice of the
//! camera ADR 0008 plans for M8: a position game code sets, and a screen
//! shake, which decays over a duration on a clock of its choosing.
//!
//! `evaluate` draws the scene moved by the camera's [`Camera::view`], so
//! the renderer and picking see the shaken scene as it is drawn. Frames
//! between ticks interpolate the view from where the tick began
//! ([`World::looking_ahead`](super::World::looking_ahead)), the way they
//! interpolate game code's overrides.

use crate::id::ClockId;
use crate::time::Time;
use glam::Vec2;
use serde::{Deserialize, Serialize};

/// The view: a position (the stage point drawn at the stage's origin) and
/// a shake on top. The default looks at the origin, unshaken.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Camera {
    /// What game code set; the stage is drawn moved by `-position`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub position: Vec2,
    /// A shake running now, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shake: Option<Shake>,
    /// The shake's displacement as of the last tick (zero when none).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offset: Vec2,
    /// The view when the last tick's game code began, so frames between
    /// ticks can move from there. Zero at rest, so a camera never touched
    /// stays out of saved worlds.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub previous: Vec2,
}

/// A screen shake: a jitter whose size falls linearly from `amplitude` to
/// zero over `duration` of its clock.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Shake {
    /// The largest displacement, in stage pixels, at its start.
    pub amplitude: f32,
    pub duration: Time,
    /// How much of `duration` is still to run.
    pub left: Time,
    /// The clock it runs on; `None` is real time, so it runs through a
    /// hit-stop on any clock.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockId>,
}

impl Shake {
    /// How large it is now: `amplitude` at its start, zero at its end.
    pub fn strength(&self) -> f32 {
        if self.duration <= Time::ZERO {
            return 0.0;
        }
        self.amplitude * (self.left.flicks() as f64 / self.duration.flicks() as f64) as f32
    }
}

impl Camera {
    /// Where the stage is drawn from: the position, shaken.
    pub fn view(&self) -> Vec2 {
        self.position + self.offset
    }

    /// Starts a shake, unless one at least as strong is running now: the
    /// stronger wins, so a small knock never cuts a big one short.
    pub fn shake(&mut self, amplitude: f32, duration: Time, clock: Option<ClockId>) {
        let amplitude = amplitude.max(0.0);
        if duration <= Time::ZERO || amplitude == 0.0 {
            return;
        }
        if self.shake.is_some_and(|s| s.strength() >= amplitude) {
            return;
        }
        self.shake = Some(Shake { amplitude, duration, left: duration, clock });
    }

    /// Ends a tick: the shake runs `advance` of its clock, then takes a new
    /// displacement for `tick` (the world's tick count, which seeds the
    /// jitter so the same tick always shakes the same way). A finished shake
    /// rests at zero.
    pub(crate) fn settle(&mut self, advance: Time, tick: u64) {
        let Some(shake) = self.shake.as_mut() else {
            self.offset = Vec2::ZERO;
            return;
        };
        shake.left = (shake.left - advance).max(Time::ZERO);
        if shake.left == Time::ZERO {
            self.shake = None;
            self.offset = Vec2::ZERO;
            return;
        }
        let strength = shake.strength();
        let bits = mix(tick);
        self.offset = Vec2::new(unit(bits), unit(bits >> 32)) * strength;
    }

    /// Remembers the view as a tick's game code begins.
    pub(crate) fn remember(&mut self) {
        self.previous = self.view();
    }

    /// Shows the view where it is now until the next tick: a cut.
    pub(crate) fn snap(&mut self) {
        self.previous = self.view();
    }

    /// The view `w` of the way (0 to 1) from the tick's start to its end.
    pub(crate) fn view_at(&self, w: f32) -> Vec2 {
        self.previous.lerp(self.view(), w)
    }
}

/// SplitMix64's finaliser: well-spread bits from a tick count.
fn mix(n: u64) -> u64 {
    let mut z = n.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The low 24 bits of `bits` as a number in -1 to 1.
fn unit(bits: u64) -> f32 {
    (bits & 0xff_ffff) as f32 / 0xff_ffff as f32 * 2.0 - 1.0
}

fn is_zero(v: &Vec2) -> bool {
    *v == Vec2::ZERO
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ticks(n: i64) -> Time {
        Time::from_ratio(n, 60)
    }

    #[test]
    fn a_shake_fades_to_nothing_over_its_duration() {
        let mut camera = Camera::default();
        camera.shake(8.0, ticks(4), None);
        let mut sizes = Vec::new();
        for tick in 0..5 {
            camera.settle(ticks(1), tick);
            let size = camera.offset.x.abs().max(camera.offset.y.abs());
            sizes.push(size);
        }
        // 3/4, 2/4, 1/4 of 8 at most, then rest.
        for (size, bound) in sizes.iter().zip([6.0, 4.0, 2.0, 0.0, 0.0]) {
            assert!(*size <= bound, "{sizes:?}");
        }
        assert!(sizes[0] > 0.0, "it moves");
        assert_eq!(camera.shake, None, "gone when done");
        assert_eq!(camera.view(), Vec2::ZERO);
    }

    #[test]
    fn the_same_tick_shakes_the_same_way() {
        let shaken = |tick| {
            let mut camera = Camera::default();
            camera.shake(5.0, ticks(10), None);
            camera.settle(ticks(1), tick);
            camera.offset
        };
        assert_eq!(shaken(7), shaken(7));
        assert_ne!(shaken(7), shaken(8));
    }

    #[test]
    fn the_stronger_shake_wins() {
        let mut camera = Camera::default();
        camera.shake(8.0, ticks(10), None);
        camera.shake(3.0, ticks(30), None);
        assert_eq!(camera.shake.unwrap().amplitude, 8.0, "a small knock doesn't cut it short");
        camera.settle(ticks(8), 0); // 8 × 2/10 = 1.6 left
        camera.shake(3.0, ticks(30), None);
        assert_eq!(camera.shake.unwrap().amplitude, 3.0, "a stronger one replaces a fading one");
        camera.shake(0.0, ticks(30), None);
        camera.shake(9.0, Time::ZERO, None);
        assert_eq!(camera.shake.unwrap().amplitude, 3.0, "nothing to shake");
    }

    #[test]
    fn a_held_clock_holds_the_shake() {
        let mut camera = Camera::default();
        camera.shake(8.0, ticks(2), None);
        camera.settle(Time::ZERO, 0);
        camera.settle(Time::ZERO, 1);
        assert_eq!(camera.shake.unwrap().left, ticks(2));
        assert!(camera.offset != Vec2::ZERO, "it jitters at full size while held");
    }

    #[test]
    fn frames_between_ticks_move_the_view_from_where_it_was() {
        let mut camera = Camera { position: Vec2::new(10.0, 0.0), ..Camera::default() };
        assert_eq!(camera.view_at(0.5), Vec2::new(5.0, 0.0), "from the origin, where it rested");
        camera.snap();
        assert_eq!(camera.view_at(0.5), Vec2::new(10.0, 0.0), "a cut");
        camera.remember();
        camera.position = Vec2::new(20.0, 4.0);
        assert_eq!(camera.view_at(0.0), Vec2::new(10.0, 0.0));
        assert_eq!(camera.view_at(0.5), Vec2::new(15.0, 2.0));
        assert_eq!(camera.view_at(1.0), Vec2::new(20.0, 4.0));
    }
}
