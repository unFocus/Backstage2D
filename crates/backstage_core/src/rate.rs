//! Exact playback rates, and accumulating time at a rate in integer flicks.
//! See ADR 0008's addendum and its "Clocks (M6)" implementation note.
//!
//! In files, a rate is a string: a whole number (`"2"`), a fraction
//! (`"1/3"`), or a decimal (`"0.25"`).

use crate::time::Time;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::fmt;
use std::str::FromStr;

/// A non-negative rate, `num / den` of the time it runs on. Always reduced,
/// with `den > 0`, so equal rates compare equal. At most [`Rate::MAX`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rate {
    num: i64,
    den: i64,
}

impl Rate {
    pub const ONE: Rate = Rate { num: 1, den: 1 };
    pub const ZERO: Rate = Rate { num: 0, den: 1 };

    /// The largest rate, about 4.3 billion: far past any real use, and low
    /// enough that no tick (a second at most) overflows a [`Time`] at it.
    pub const MAX: Rate = Rate::whole(u32::MAX);

    /// `num / den`, reduced. `None` if `den` is zero, or the rate is negative
    /// or over [`Rate::MAX`].
    pub fn new(num: i64, den: i64) -> Option<Self> {
        if den == 0 || (num != 0 && (num < 0) != (den < 0)) {
            return None;
        }
        let (num, den) = (num.unsigned_abs(), den.unsigned_abs());
        let g = gcd(num, den).max(1);
        // `i64::MIN` has no positive counterpart, so these may not fit.
        let (num, den) = (i64::try_from(num / g).ok()?, i64::try_from(den / g).ok()?);
        (num as i128 <= den as i128 * Self::MAX.num as i128).then_some(Self { num, den })
    }

    pub const fn whole(n: u32) -> Self {
        Self { num: n as i64, den: 1 }
    }

    pub const fn num(self) -> i64 {
        self.num
    }

    pub const fn den(self) -> i64 {
        self.den
    }

    pub fn as_f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }
}

impl Default for Rate {
    fn default() -> Self {
        Self::ONE
    }
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Turns elapsed time into elapsed time at a rate, exactly: the flicks
/// that don't divide out are carried to the next call, so a slow rate loses
/// nothing however small the steps.
///
/// The rate can differ from call to call. The carried part is kept in units
/// of the last rate's denominator and rescaled when it changes, so changing
/// rate never jumps; what a new denominator can't express (under one flick)
/// is dropped, deterministically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Accumulator {
    /// Flicks × `rate.num` not yet turned into whole flicks, in units of
    /// `1 / den` flicks. In `0..den` for forward time.
    #[serde(default, skip_serializing_if = "is_zero")]
    remainder: i64,
    /// The denominator `remainder` is counted in. 0 (the default) means 1.
    #[serde(default, skip_serializing_if = "is_zero")]
    den: i64,
}

fn is_zero(v: &i64) -> bool {
    *v == 0
}

impl Accumulator {
    /// `delta × rate`, plus what earlier calls carried. Past the end of
    /// [`Time`]'s range, it's the end.
    pub fn scale(&mut self, delta: Time, rate: Rate) -> Time {
        let old = self.den.max(1) as i128;
        let den = rate.den as i128;
        let carried = if old == den { self.remainder as i128 } else { self.remainder as i128 * den / old };
        let scaled = delta.flicks() as i128 * rate.num as i128 + carried;
        self.remainder = scaled.rem_euclid(den) as i64;
        self.den = if rate.den == 1 { 0 } else { rate.den };
        Time::saturated(scaled.div_euclid(den))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid rate {0:?} (expected e.g. \"1\", \"1/3\", or \"0.5\", up to 4294967295)")]
pub struct ParseRateError(String);

impl FromStr for Rate {
    type Err = ParseRateError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseRateError(s.to_owned());
        let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
        if let Some((n, d)) = s.split_once('/') {
            if !digits(n) || !digits(d) {
                return Err(err());
            }
            let (n, d) = (n.parse().map_err(|_| err())?, d.parse().map_err(|_| err())?);
            return Rate::new(n, d).ok_or_else(err);
        }
        if let Some((whole, frac)) = s.split_once('.') {
            if !digits(whole) || !digits(frac) || frac.len() > 9 {
                return Err(err());
            }
            let den = 10i64.pow(frac.len() as u32);
            let whole: i64 = whole.parse().map_err(|_| err())?;
            let frac: i64 = frac.parse().map_err(|_| err())?;
            let num = whole.checked_mul(den).and_then(|w| w.checked_add(frac)).ok_or_else(err)?;
            return Rate::new(num, den).ok_or_else(err);
        }
        if !digits(s) {
            return Err(err());
        }
        Rate::new(s.parse().map_err(|_| err())?, 1).ok_or_else(err)
    }
}

impl fmt::Display for Rate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.den == 1 {
            return write!(f, "{}", self.num);
        }
        // A short decimal when exact to three places (halves, quarters,
        // eighths, tenths, ...), else a fraction.
        let (mut den, mut twos, mut fives) = (self.den, 0u32, 0u32);
        while den % 2 == 0 {
            den /= 2;
            twos += 1;
        }
        while den % 5 == 0 {
            den /= 5;
            fives += 1;
        }
        let digits = twos.max(fives);
        if den == 1 && digits <= 3 {
            let scale = 10i64.pow(digits);
            let scaled = self.num * (scale / self.den);
            let frac = format!("{:0width$}", scaled % scale, width = digits as usize);
            return write!(f, "{}.{}", scaled / scale, frac);
        }
        write!(f, "{}/{}", self.num, self.den)
    }
}

impl fmt::Debug for Rate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Rate({self})")
    }
}

impl Serialize for Rate {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Rate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::FLICKS_PER_SECOND;
    use proptest::prelude::*;

    const TICK: Time = Time::from_flicks(FLICKS_PER_SECOND / 60);

    fn r(num: i64, den: i64) -> Rate {
        Rate::new(num, den).unwrap()
    }

    fn run(rate: Rate, ticks: i64) -> Time {
        let mut acc = Accumulator::default();
        (0..ticks).map(|_| acc.scale(TICK, rate)).fold(Time::ZERO, |a, b| a + b)
    }

    #[test]
    fn rates_are_reduced_and_never_negative() {
        assert_eq!(r(2, 6), r(1, 3));
        assert_eq!((r(-2, -4).num(), r(-2, -4).den()), (1, 2));
        assert_eq!(r(0, 5), Rate::ZERO);
        assert_eq!(Rate::new(1, 0), None);
        assert_eq!(Rate::new(-1, 2), None);
        assert_eq!(Rate::new(1, -2), None);
    }

    #[test]
    fn rates_parse_and_print_canonically() {
        for (text, rate, canonical) in [
            ("1", Rate::ONE, "1"),
            ("0", Rate::ZERO, "0"),
            ("64", Rate::whole(64), "64"),
            ("1/3", r(1, 3), "1/3"),
            ("2/4", r(1, 2), "0.5"),
            ("0.25", r(1, 4), "0.25"),
            ("1.5", r(3, 2), "1.5"),
            ("1/8", r(1, 8), "0.125"),
            ("0.0625", r(1, 16), "1/16"),
            ("0.10", r(1, 10), "0.1"),
            ("1/7", r(1, 7), "1/7"),
            ("3/64", r(3, 64), "3/64"),
        ] {
            let parsed: Rate = text.parse().unwrap();
            assert_eq!(parsed, rate, "{text}");
            assert_eq!(rate.to_string(), canonical, "{text}");
            assert_eq!(canonical.parse::<Rate>().unwrap(), rate, "{canonical} reads back");
        }
        for bad in ["", "-1", "1/0", "1/", "/2", "x", "1.2.3", ".5", "5.", "+1", "1 /2", "0.0000000001"] {
            assert!(bad.parse::<Rate>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn rates_have_a_largest_value() {
        let max = u32::MAX as i64;
        assert_eq!(Rate::new(max, 1), Some(Rate::whole(u32::MAX)));
        assert_eq!(Rate::new(max + 1, 1), None);
        assert_eq!(Rate::new(max * 2 + 1, 2), None, "a half over");
        assert_eq!(Rate::new(i64::MIN, -1), None, "once came out negative");
        assert_eq!(Rate::new(-1, i64::MIN), None, "its denominator doesn't fit");
        assert_eq!(Rate::new(i64::MIN, i64::MIN), Some(Rate::ONE));
        for bad in ["4294967296", "9000000000000", "9223372036854775807/2", "4294967295.5"] {
            assert!(bad.parse::<Rate>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_clock_stops_at_the_end_of_time() {
        let mut acc = Accumulator::default();
        assert_eq!(acc.scale(Time::MAX, Rate::whole(2)), Time::MAX);
    }

    proptest! {
        #[test]
        fn any_rate_is_canonical_and_round_trips(num in any::<i64>(), den in any::<i64>(), by in 0u32..63) {
            // Shifted, so that small rates with large terms come up too.
            if let Some(rate) = Rate::new(num >> by, den) {
                prop_assert!(rate.num >= 0 && rate.den > 0 && rate.num as i128 <= rate.den as i128 * u32::MAX as i128);
                prop_assert_eq!(gcd(rate.num as u64, rate.den as u64), 1);
                prop_assert_eq!(rate.to_string().parse::<Rate>().unwrap(), rate);
            }
        }

        #[test]
        fn scaled_time_never_runs_backwards(
            steps in prop::collection::vec((0..=i64::MAX, 0..=i64::MAX, 1..=i64::MAX, 0u32..63), 1..8),
        ) {
            let mut acc = Accumulator::default();
            for (delta, num, den, by) in steps {
                let Some(rate) = Rate::new(num >> by, den) else { continue };
                prop_assert!(acc.scale(Time::from_flicks(delta), rate) >= Time::ZERO);
            }
        }

        /// One tick, however long, at any rate: exact, never cut short.
        #[test]
        fn one_tick_at_any_rate_is_exact(tick in 1..=FLICKS_PER_SECOND, n in any::<u32>()) {
            let step = Accumulator::default().scale(Time::from_flicks(tick), Rate::whole(n));
            prop_assert_eq!(step.flicks() as i128, tick as i128 * n as i128);
        }
    }

    #[test]
    fn rates_round_trip_through_ron() {
        let text = ron::to_string(&r(1, 3)).unwrap();
        assert_eq!(text, "\"1/3\"");
        assert_eq!(ron::from_str::<Rate>(&text).unwrap(), r(1, 3));
    }

    #[test]
    fn accumulation_is_exact_over_an_hour() {
        let hour = 60 * 60 * 60;
        let fps = FLICKS_PER_SECOND;
        for (rate, flicks) in [
            (Rate::ONE, 3600 * fps),
            (Rate::whole(64), 3600 * 64 * fps),
            (r(1, 4), 900 * fps),
            (r(1, 7), 3600 * fps / 7),
            // A tick (2⁷·3·5⁴·7² flicks) doesn't divide by 11, so every step
            // leaves a remainder; carried, the hour comes out whole (to the
            // flick below, as an hour is not a whole number of flicks / 11).
            (r(1, 11), 3600 * fps / 11),
            (r(3, 13), 3600 * 3 * fps / 13),
        ] {
            assert_eq!(run(rate, hour), Time::from_flicks(flicks), "{rate:?}");
        }
    }

    #[test]
    fn slow_rates_carry_what_a_step_cannot_hold() {
        // One flick at a time, a seventh of a flick per step: every seventh
        // step yields one.
        let mut acc = Accumulator::default();
        let out: Vec<i64> = (0..14).map(|_| acc.scale(Time::from_flicks(1), r(1, 7)).flicks()).collect();
        assert_eq!(out.iter().sum::<i64>(), 2);
        assert_eq!(out[6], 1);
    }

    #[test]
    fn changing_rate_never_jumps() {
        let mut acc = Accumulator::default();
        let mut now = Time::ZERO;
        for _ in 0..100 {
            now += acc.scale(TICK, r(1, 3));
        }
        let step = acc.scale(TICK, Rate::whole(64));
        assert!((step.flicks() - 64 * TICK.flicks()).abs() <= 1, "one tick at the new rate: {step:?}");
        let back = acc.scale(TICK, r(1, 3)).flicks();
        assert!((back - TICK.flicks() / 3).abs() <= 1, "and back: {back}");
        // Across many changes, the carried part never adds up to a jump.
        let mut acc = Accumulator::default();
        let rates = [r(1, 11), r(2, 13), r(3, 7), r(5, 17)];
        let total: i64 = (0..400).map(|i| acc.scale(TICK, rates[i % 4]).flicks()).sum();
        let exact: f64 = (0..400).map(|i| TICK.flicks() as f64 * rates[i % 4].as_f64()).sum();
        assert!((total as f64 - exact).abs() <= 400.0, "under a flick lost per change: {total} vs {exact}");
    }

    #[test]
    fn rate_zero_holds_still() {
        assert_eq!(run(Rate::ZERO, 600), Time::ZERO);
    }
}

/// Proved by Kani for every input (docs/testing.md, "Proofs"). `Rate::new`
/// isn't here: its `gcd` loop is too much for Kani, so [`any_rate`] assumes
/// what the proptests above check.
#[cfg(kani)]
mod proofs {
    use super::*;

    fn any_rate() -> Rate {
        let (num, den): (i64, i64) = (kani::any(), kani::any());
        kani::assume(num >= 0 && den > 0 && num as i128 <= den as i128 * Rate::MAX.num as i128);
        Rate { num, den }
    }

    /// An accumulator as `scale` leaves it.
    fn any_accumulator() -> Accumulator {
        let (remainder, den): (i64, i64) = (kani::any(), kani::any());
        kani::assume(den >= 0 && remainder >= 0 && remainder < den.max(1));
        Accumulator { remainder, den }
    }

    /// Even one from a damaged file.
    #[kani::proof]
    fn scaling_never_panics() {
        let mut acc = Accumulator { remainder: kani::any(), den: kani::any() };
        acc.scale(Time::from_flicks(kani::any()), any_rate());
    }

    #[kani::proof]
    fn the_carried_part_stays_under_a_flick() {
        let mut acc = any_accumulator();
        acc.scale(Time::from_flicks(kani::any()), any_rate());
        assert!(acc.den >= 0 && acc.remainder >= 0 && acc.remainder < acc.den.max(1));
    }

    #[kani::proof]
    fn forward_time_never_runs_backwards() {
        let delta: i64 = kani::any();
        kani::assume(delta >= 0);
        assert!(any_accumulator().scale(Time::from_flicks(delta), any_rate()) >= Time::ZERO);
    }
}
