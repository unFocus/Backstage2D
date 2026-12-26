//! The project's named clocks as they run: each one's reading, rate, and
//! any ramp, pause, or hit-stop, advanced by its parent's advance. See ADR
//! 0008's addendum and its "Clocks (M6)" implementation note.

use crate::id::ClockId;
use crate::project::Project;
use crate::rate::{Accumulator, Rate};
use crate::time::Time;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Ramp rates are quantized to this denominator while they change. It
/// divides by every whole number from 2 to 16, so common rates stay exact.
pub const RAMP_DENOMINATOR: i64 = 720_720;

/// One clock while the world runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClockState {
    now: Time,
    rate: Rate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    parent: Option<ClockId>,
    #[serde(default, skip_serializing_if = "is_false")]
    paused: bool,
    /// Parent time still to wait out before running again (a hit-stop).
    #[serde(default, skip_serializing_if = "is_zero")]
    hold: Time,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ramp: Option<Ramp>,
    #[serde(default)]
    acc: Accumulator,
    /// How far it moved on the last advance (zero before the first).
    #[serde(default, skip_serializing_if = "is_zero")]
    last: Time,
}

/// A linear change of rate from `from` to `to` over `over` of the parent's
/// time, `elapsed` of the way through.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Ramp {
    from: Rate,
    to: Rate,
    over: Time,
    elapsed: Time,
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn is_zero(t: &Time) -> bool {
    *t == Time::ZERO
}

impl ClockState {
    pub fn new(rate: Rate, parent: Option<ClockId>) -> Self {
        Self {
            now: Time::ZERO,
            rate,
            parent,
            paused: false,
            hold: Time::ZERO,
            ramp: None,
            acc: Accumulator::default(),
            last: Time::ZERO,
        }
    }

    /// How much time this clock has run.
    pub fn now(&self) -> Time {
        self.now
    }

    /// Its rate relative to its parent (or real time). During a ramp, the
    /// rate it is ramping from until the ramp ends; see [`Self::target`].
    pub fn rate(&self) -> Rate {
        self.ramp.map_or(self.rate, |r| r.from)
    }

    /// The rate it is heading for: the end of a ramp, or else its rate.
    pub fn target(&self) -> Rate {
        self.ramp.map_or(self.rate, |r| r.to)
    }

    pub fn parent(&self) -> Option<ClockId> {
        self.parent
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    /// Parent time left on a hit-stop.
    pub fn hold(&self) -> Time {
        self.hold
    }

    /// How far it moved on the last advance: the last tick's share of this
    /// clock, zero before its first tick and while paused or held.
    pub fn last_advance(&self) -> Time {
        self.last
    }

    pub(crate) fn set_rate(&mut self, rate: Rate) {
        self.ramp = None;
        self.rate = rate;
    }

    pub(crate) fn ramp_to(&mut self, to: Rate, over: Time) {
        if over <= Time::ZERO {
            return self.set_rate(to);
        }
        // From wherever it is now, mid-ramp included.
        let from = match self.ramp {
            Some(ramp) => ramp.rate_at(ramp.elapsed),
            None => self.rate,
        };
        self.ramp = Some(Ramp { from, to, over, elapsed: Time::ZERO });
    }

    pub(crate) fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub(crate) fn hit_stop(&mut self, duration: Time) {
        self.hold = self.hold.max(duration);
    }

    /// Moves by `source` of the parent's time; returns how far it moved
    /// (and remembers it as `last`).
    fn advance(&mut self, source: Time) -> Time {
        self.last = self.step(source);
        self.last
    }

    fn step(&mut self, mut source: Time) -> Time {
        let held = self.hold.min(source);
        self.hold -= held;
        source -= held;
        if self.paused || source <= Time::ZERO {
            return Time::ZERO;
        }
        let delta = match self.ramp {
            None => self.acc.scale(source, self.rate),
            Some(mut ramp) => {
                let left = ramp.over - ramp.elapsed;
                let during = source.min(left);
                let rate = ramp.average(ramp.elapsed, during);
                let mut delta = self.acc.scale(during, rate);
                ramp.elapsed += during;
                if ramp.elapsed >= ramp.over {
                    self.ramp = None;
                    self.rate = ramp.to;
                    delta += self.acc.scale(source - during, ramp.to);
                } else {
                    self.ramp = Some(ramp);
                }
                delta
            }
        };
        // Nothing past the end of time, so what runs on it stops there too.
        let before = self.now;
        self.now += delta;
        self.now - before
    }
}

impl Ramp {
    /// The rate `t` into the ramp, quantized.
    fn rate_at(&self, t: Time) -> Rate {
        self.quantize(2 * t.flicks() as i128, 2)
    }

    /// The average rate over `span` from `start`: exact for a linear ramp,
    /// as the rate at the span's midpoint. Quantized.
    fn average(&self, start: Time, span: Time) -> Rate {
        self.quantize(2 * start.flicks() as i128 + span.flicks() as i128, 2)
    }

    /// The rate at `t2 / scale` into the ramp, rounded to the nearest
    /// `1 / RAMP_DENOMINATOR`. Exact, unless the rates' terms or the
    /// ramp's length are too large to multiply: then it's as close as `f64`.
    fn quantize(&self, t2: i128, scale: i128) -> Rate {
        let (a, b) = (self.from.num() as i128, self.from.den() as i128);
        let (c, d) = (self.to.num() as i128, self.to.den() as i128);
        let over = self.over.flicks() as i128;
        let q = RAMP_DENOMINATOR as i128;
        // a/b + (c/d - a/b) · t/over, with t = t2/scale.
        let exact = || {
            let length = over.checked_mul(scale)?;
            let num = (a * d).checked_mul(length)?.checked_add((c * b - a * d).checked_mul(t2)?)?;
            let den = (b * d).checked_mul(length)?;
            // Round half up; num is never negative.
            Some(num.checked_mul(2 * q)?.checked_add(den)? / den.checked_mul(2)?)
        };
        let scaled = exact().unwrap_or_else(|| {
            let (from, to) = (self.from.as_f64(), self.to.as_f64());
            let rate = from + (to - from) * (t2 as f64 / (over as f64 * scale as f64));
            (rate.clamp(0.0, Rate::MAX.as_f64()) * q as f64).round() as i128
        });
        Rate::new(scaled as i64, RAMP_DENOMINATOR).expect("a ramp between rates is a rate")
    }
}

/// The project's clocks at zero, at their authored rates.
pub(crate) fn from_project(project: &Project) -> BTreeMap<ClockId, ClockState> {
    project.clocks.iter().map(|(&id, def)| (id, ClockState::new(def.rate, def.parent))).collect()
}

/// Advances every clock by `dt` of real time and returns how far each
/// moved. A parent always moves first, and a child moves by its parent's
/// advance, so the arithmetic stays exact however deep the chain, and a
/// paused or held parent stops its children. A clock whose parent is
/// missing, or that is part of a cycle (a valid project has neither), runs
/// on real time.
pub(crate) fn advance(clocks: &mut BTreeMap<ClockId, ClockState>, dt: Time) -> BTreeMap<ClockId, Time> {
    let mut deltas = BTreeMap::new();
    let ids: Vec<ClockId> = clocks.keys().copied().collect();
    for id in ids {
        resolve(clocks, id, dt, &mut deltas, 0);
    }
    deltas
}

fn resolve(
    clocks: &mut BTreeMap<ClockId, ClockState>,
    id: ClockId,
    dt: Time,
    deltas: &mut BTreeMap<ClockId, Time>,
    depth: usize,
) -> Time {
    if let Some(&delta) = deltas.get(&id) {
        return delta;
    }
    let parent = clocks[&id].parent.filter(|p| clocks.contains_key(p));
    let source = match parent {
        Some(p) if depth < clocks.len() => resolve(clocks, p, dt, deltas, depth + 1),
        _ => dt,
    };
    // In a cycle, the walk up may have come back round and moved this one.
    if let Some(&delta) = deltas.get(&id) {
        return delta;
    }
    let delta = clocks.get_mut(&id).expect("resolved clocks exist").advance(source);
    deltas.insert(id, delta);
    delta
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::FLICKS_PER_SECOND;

    const TICK: Time = Time::from_flicks(FLICKS_PER_SECOND / 60);

    fn r(num: i64, den: i64) -> Rate {
        Rate::new(num, den).unwrap()
    }

    fn s(n: i64, d: i64) -> Time {
        Time::from_ratio(n, d)
    }

    fn ticks(clock: &mut ClockState, n: usize) -> Vec<Time> {
        (0..n).map(|_| clock.advance(TICK)).collect()
    }

    #[test]
    fn a_ramp_between_extremes_stays_between_them() {
        let (slow, fast) = (r(1, i64::MAX), r(i64::MAX, i64::MAX / 1_000_000));
        for (from, to) in [(slow, fast), (fast, slow)] {
            for over in [s(1, 2), Time::MAX] {
                let ramp = Ramp { from, to, over, elapsed: Time::ZERO };
                assert_eq!(ramp.rate_at(over).as_f64().round(), to.as_f64().round());
                let half = ramp.average(Time::ZERO, over).as_f64();
                assert!((half - fast.as_f64() / 2.0).abs() < 1e-3, "{half}");
            }
        }
    }

    #[test]
    fn a_clock_at_the_end_of_time_stays_there() {
        let mut clock = ClockState::new(Rate::whole(u32::MAX), None);
        let mut before = Time::ZERO;
        for _ in 0..4 {
            clock.advance(Time::from_secs(4));
            assert!(clock.now() >= before, "{:?} after {before:?}", clock.now());
            before = clock.now();
        }
        assert_eq!(before, Time::MAX);
        assert_eq!(clock.last_advance(), Time::ZERO, "stopped, so code on it stops too");
    }

    #[test]
    fn a_ramp_is_monotonic_and_lands_exactly_on_its_target() {
        let mut clock = ClockState::new(Rate::ONE, None);
        clock.ramp_to(r(1, 4), s(1, 2));
        let steps = ticks(&mut clock, 30);
        assert!(steps.windows(2).all(|w| w[1] <= w[0]), "slowing: {steps:?}");
        assert_eq!(clock.ramp, None, "done after 0.5 s");
        assert_eq!(clock.rate(), r(1, 4));
        // A linear ramp from 1 to 1/4 over 0.5 s covers its average, 5/8, of it.
        let covered: i64 = steps.iter().map(|t| t.flicks()).sum();
        let want = s(5, 16).flicks();
        assert!((covered - want).abs() <= 30, "{covered} vs {want}");
        assert_eq!(ticks(&mut clock, 1)[0], Time::from_flicks(TICK.flicks() / 4), "then the target");
    }

    #[test]
    fn a_ramp_ending_mid_tick_runs_the_rest_at_the_target() {
        let mut clock = ClockState::new(Rate::ONE, None);
        // Over a tick and a half: the second tick is half ramp, half target.
        clock.ramp_to(Rate::whole(3), Time::from_flicks(TICK.flicks() * 3 / 2));
        ticks(&mut clock, 2);
        assert_eq!((clock.ramp, clock.rate()), (None, Rate::whole(3)));
        // Ramp: 1.5 ticks at an average of 2; then half a tick at 3.
        assert_eq!(clock.now(), Time::from_flicks(TICK.flicks() * 3 + TICK.flicks() * 3 / 2));
    }

    #[test]
    fn ramping_again_starts_from_where_the_ramp_is() {
        let mut clock = ClockState::new(Rate::ONE, None);
        clock.ramp_to(Rate::ZERO, s(1, 1));
        ticks(&mut clock, 30);
        clock.ramp_to(Rate::ONE, s(1, 1));
        assert_eq!(clock.rate(), r(1, 2), "half way down");
        assert_eq!(clock.target(), Rate::ONE);
        clock.ramp_to(r(1, 3), Time::ZERO);
        assert_eq!((clock.ramp, clock.rate()), (None, r(1, 3)), "no duration: at once");
    }

    #[test]
    fn a_hit_stop_holds_for_its_duration_of_parent_time() {
        let mut clock = ClockState::new(Rate::ONE, None);
        // 2.5 ticks: two still ticks, then half of one.
        clock.hit_stop(Time::from_flicks(TICK.flicks() * 5 / 2));
        let steps = ticks(&mut clock, 4);
        assert_eq!(steps[..2], [Time::ZERO, Time::ZERO]);
        assert_eq!(steps[2], Time::from_flicks(TICK.flicks() / 2), "the tick it ends in runs its rest");
        assert_eq!(steps[3], TICK);
    }

    #[test]
    fn a_new_hit_stop_extends_to_the_later_end() {
        let mut clock = ClockState::new(Rate::ONE, None);
        clock.hit_stop(s(1, 10));
        clock.hit_stop(s(1, 20));
        assert_eq!(clock.hold(), s(1, 10), "the shorter one ends inside the longer");
        clock.hit_stop(s(1, 5));
        assert_eq!(clock.hold(), s(1, 5));
    }

    #[test]
    fn pausing_stops_a_clock_and_resuming_keeps_its_rate() {
        let mut clock = ClockState::new(r(1, 2), None);
        clock.set_paused(true);
        assert_eq!(ticks(&mut clock, 3), [Time::ZERO; 3]);
        clock.set_paused(false);
        assert_eq!(ticks(&mut clock, 1)[0], Time::from_flicks(TICK.flicks() / 2));
    }

    #[test]
    fn the_last_advance_is_what_the_last_tick_moved() {
        let mut clock = ClockState::new(r(1, 2), None);
        assert_eq!(clock.last_advance(), Time::ZERO, "before the first tick");
        ticks(&mut clock, 1);
        assert_eq!(clock.last_advance(), Time::from_flicks(TICK.flicks() / 2));
        clock.hit_stop(Time::from_flicks(TICK.flicks() * 3 / 2));
        ticks(&mut clock, 1);
        assert_eq!(clock.last_advance(), Time::ZERO, "held");
        ticks(&mut clock, 1);
        assert_eq!(
            clock.last_advance(),
            Time::from_flicks(TICK.flicks() / 4),
            "the rest of the tick it ends in"
        );
        clock.set_paused(true);
        ticks(&mut clock, 1);
        assert_eq!(clock.last_advance(), Time::ZERO, "paused");
    }

    #[test]
    fn clock_state_round_trips_through_ron() {
        let mut clock = ClockState::new(r(2, 3), Some(ClockId::from_raw(4)));
        clock.ramp_to(Rate::ONE, s(1, 1));
        clock.hit_stop(s(1, 10));
        ticks(&mut clock, 9);
        clock.set_paused(true);
        let text = ron::to_string(&clock).unwrap();
        assert_eq!(ron::from_str::<ClockState>(&text).unwrap(), clock);
    }
}
