//! Time in flicks: 705,600,000 per second, which divides exactly into every
//! common frame rate and audio sample rate. See ADR 0003.
//!
//! In files, times are exact, human-readable strings: `"2s"`, `"0.25s"`,
//! `"7/24s"`, or raw flicks such as `"123456f"`.

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use std::fmt;
use std::ops::{Add, AddAssign, Mul, Neg, Sub, SubAssign};
use std::str::FromStr;

/// Flicks per second.
pub const FLICKS_PER_SECOND: i64 = 705_600_000;

/// Denominators tried, in order, when writing a time as a fraction.
const FRACTION_DENOMINATORS: [i64; 8] = [24, 30, 48, 60, 90, 120, 144, 240];
/// Decimal digits tried when writing a time as decimal seconds.
const MAX_DECIMALS: u32 = 6;

/// A point in time or a duration, in flicks. Arithmetic stops at the ends of
/// the range (about 414 years either way) instead of wrapping, so time that
/// reaches the end stays there and never runs backwards.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Time(i64);

impl Time {
    pub const ZERO: Time = Time(0);
    pub const MAX: Time = Time(i64::MAX);

    pub const fn from_flicks(flicks: i64) -> Self {
        Self(flicks)
    }

    pub const fn from_secs(secs: i64) -> Self {
        Self(secs.saturating_mul(FLICKS_PER_SECOND))
    }

    /// `num / den` seconds, rounded to the nearest flick (exact whenever the
    /// ratio is a whole number of flicks, e.g. 1/24 s or 1/48000 s).
    pub fn from_ratio(num: i64, den: i64) -> Self {
        assert!(den != 0, "zero denominator");
        Self::saturated(div_round(num as i128 * FLICKS_PER_SECOND as i128, den as i128))
    }

    pub fn from_secs_f64(secs: f64) -> Self {
        Self((secs * FLICKS_PER_SECOND as f64).round() as i64)
    }

    /// `flicks`, or the end of the range it's past.
    pub(crate) fn saturated(flicks: i128) -> Self {
        Self(flicks.clamp(i64::MIN as i128, i64::MAX as i128) as i64)
    }

    pub const fn flicks(self) -> i64 {
        self.0
    }

    pub fn as_secs_f64(self) -> f64 {
        self.0 as f64 / FLICKS_PER_SECOND as f64
    }

    pub fn is_negative(self) -> bool {
        self.0 < 0
    }
}

/// Rounds `n / d` to the nearest integer, halves away from zero.
fn div_round(n: i128, d: i128) -> i128 {
    let (n, d) = if d < 0 { (-n, -d) } else { (n, d) };
    if n >= 0 { (n + d / 2) / d } else { (n - d / 2) / d }
}

impl Add for Time {
    type Output = Time;
    fn add(self, rhs: Time) -> Time {
        Time(self.0.saturating_add(rhs.0))
    }
}

impl Sub for Time {
    type Output = Time;
    fn sub(self, rhs: Time) -> Time {
        Time(self.0.saturating_sub(rhs.0))
    }
}

impl AddAssign for Time {
    fn add_assign(&mut self, rhs: Time) {
        *self = *self + rhs;
    }
}

impl SubAssign for Time {
    fn sub_assign(&mut self, rhs: Time) {
        *self = *self - rhs;
    }
}

impl Neg for Time {
    type Output = Time;
    fn neg(self) -> Time {
        Time(self.0.saturating_neg())
    }
}

impl Mul<i64> for Time {
    type Output = Time;
    fn mul(self, rhs: i64) -> Time {
        Time(self.0.saturating_mul(rhs))
    }
}

impl fmt::Display for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let flicks = self.0 as i128;
        let fps = FLICKS_PER_SECOND as i128;
        let sign = if flicks < 0 { "-" } else { "" };
        let abs = flicks.abs();

        // Whole or decimal seconds, if exact within MAX_DECIMALS digits.
        let scale = 10i128.pow(MAX_DECIMALS);
        if (abs * scale) % fps == 0 {
            let scaled = abs * scale / fps;
            let (whole, frac) = (scaled / scale, scaled % scale);
            if frac == 0 {
                return write!(f, "{sign}{whole}s");
            }
            let digits = format!("{frac:0width$}", width = MAX_DECIMALS as usize);
            return write!(f, "{sign}{whole}.{}s", digits.trim_end_matches('0'));
        }
        // A fraction with a common frame-rate denominator.
        for den in FRACTION_DENOMINATORS {
            let unit = fps / den as i128;
            if abs % unit == 0 {
                return write!(f, "{sign}{}/{den}s", abs / unit);
            }
        }
        write!(f, "{}f", self.0)
    }
}

impl fmt::Debug for Time {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid time {input:?}: {reason}")]
pub struct ParseTimeError {
    input: String,
    reason: &'static str,
}

impl FromStr for Time {
    type Err = ParseTimeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = |reason| ParseTimeError { input: s.to_owned(), reason };
        // `parse` alone would also take a `+`.
        let digits_ok = |d: &str| d.bytes().all(|b| b.is_ascii_digit());
        if let Some(flicks) = s.strip_suffix('f') {
            if flicks.starts_with('+') {
                return Err(err("bad flick count"));
            }
            return flicks.parse().map(Time).map_err(|_| err("bad flick count"));
        }
        let secs = s.strip_suffix('s').ok_or_else(|| err("expected an 's' or 'f' suffix"))?;
        let (negative, secs) = match secs.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, secs),
        };
        if secs.is_empty() || secs.starts_with(['+', '-']) {
            return Err(err("bad number"));
        }
        let fps = FLICKS_PER_SECOND as i128;
        let flicks: i128 = if let Some((num, den)) = secs.split_once('/') {
            if !digits_ok(num) || !digits_ok(den) {
                return Err(err("bad fraction"));
            }
            let num: i128 = num.parse().map_err(|_| err("bad numerator"))?;
            let den: i128 = den.parse().map_err(|_| err("bad denominator"))?;
            if den == 0 {
                return Err(err("bad fraction"));
            }
            let flicks = num.checked_mul(fps).ok_or_else(|| err("out of range"))?;
            if flicks % den != 0 {
                return Err(err("not a whole number of flicks"));
            }
            flicks / den
        } else {
            let (whole, frac) = secs.split_once('.').unwrap_or((secs, ""));
            if whole.is_empty() || !digits_ok(whole) || !digits_ok(frac) || frac.len() > 18 {
                return Err(err("bad number"));
            }
            let whole: i128 = whole.parse().map_err(|_| err("number too large"))?;
            let frac_value: i128 = if frac.is_empty() { 0 } else { frac.parse().unwrap() };
            let scale = 10i128.pow(frac.len() as u32);
            if (frac_value * fps) % scale != 0 {
                return Err(err("not a whole number of flicks"));
            }
            whole
                .checked_mul(fps)
                .and_then(|w| w.checked_add(frac_value * fps / scale))
                .ok_or_else(|| err("out of range"))?
        };
        let flicks = if negative { -flicks } else { flicks };
        i64::try_from(flicks).map(Time).map_err(|_| err("out of range"))
    }
}

impl Serialize for Time {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Time {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        s.parse().map_err(de::Error::custom)
    }
}

/// A snapping grid of `ticks_per_second` evenly spaced ticks. Only an editing
/// aid: it never affects playback speed. A file can hold 0, which is no grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TimeGrid {
    pub ticks_per_second: u32,
}

impl TimeGrid {
    pub const fn new(ticks_per_second: u32) -> Self {
        Self { ticks_per_second }
    }

    /// Duration of one tick. Panics if there's no grid.
    pub fn tick(self) -> Time {
        Time::from_ratio(1, self.ticks_per_second as i64)
    }

    /// The nearest tick to `t`, or `t` itself if there's no grid.
    pub fn snap(self, t: Time) -> Time {
        if self.ticks_per_second == 0 {
            return t;
        }
        let tps = self.ticks_per_second as i128;
        let fps = FLICKS_PER_SECOND as i128;
        let ticks = div_round(t.0 as i128 * tps, fps);
        Time::saturated(div_round(ticks * fps, tps))
    }
}

impl Default for TimeGrid {
    fn default() -> Self {
        Self::new(60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    /// Any `i64`, with the ends and small numbers common.
    fn extreme() -> impl Strategy<Value = i64> {
        prop_oneof![
            any::<i64>(),
            -3i64..=3,
            (0i64..=3).prop_map(|n| i64::MAX - n),
            (0i64..=3).prop_map(|n| i64::MIN + n)
        ]
    }

    #[test]
    fn common_rates_are_whole_flicks() {
        for rate in [24, 25, 30, 48, 50, 60, 90, 100, 120, 144, 240, 44_100, 48_000, 96_000] {
            assert_eq!(FLICKS_PER_SECOND % rate, 0, "1/{rate} s is not exact");
            assert_eq!(Time::from_ratio(1, rate) * rate, Time::from_secs(1));
        }
    }

    #[test]
    fn display_picks_the_most_readable_exact_form() {
        assert_eq!(Time::from_secs(2).to_string(), "2s");
        assert_eq!(Time::from_ratio(1, 4).to_string(), "0.25s");
        assert_eq!(Time::from_ratio(-3, 2).to_string(), "-1.5s");
        assert_eq!(Time::from_ratio(7, 24).to_string(), "7/24s");
        assert_eq!(Time::from_ratio(1, 60).to_string(), "1/60s");
        assert_eq!(Time::from_ratio(1, 30).to_string(), "1/30s");
        assert_eq!(Time::from_flicks(1).to_string(), "1f");
        assert_eq!(Time::ZERO.to_string(), "0s");
    }

    #[test]
    fn parse_accepts_all_forms() {
        assert_eq!("2s".parse(), Ok(Time::from_secs(2)));
        assert_eq!("0.5s".parse(), Ok(Time::from_ratio(1, 2)));
        assert_eq!("-0.5s".parse(), Ok(Time::from_ratio(-1, 2)));
        assert_eq!("7/24s".parse(), Ok(Time::from_ratio(7, 24)));
        assert_eq!("1/48000s".parse(), Ok(Time::from_ratio(1, 48_000)));
        assert_eq!("123f".parse(), Ok(Time::from_flicks(123)));
    }

    #[test]
    fn parse_rejects_malformed_or_inexact() {
        for bad in [
            "",
            "2",
            "s",
            "1.s5",
            "+1s",
            "--1s",
            "1/0s",
            "1/11s",
            "0.0000000001s",
            "x1s",
            "1e3s",
            "1/+2s",
            "+5f",
            "/2s",
            "1/s",
        ] {
            assert!(bad.parse::<Time>().is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn parse_refuses_times_out_of_range() {
        let (max, over) = (i64::MAX.to_string(), (i64::MAX as i128 + 1).to_string());
        assert_eq!(format!("{max}f").parse(), Ok(Time::MAX));
        let huge = i128::MAX.to_string();
        for bad in [
            format!("{over}f"),
            format!("{max}s"),
            format!("{huge}s"),
            format!("-{huge}s"),
            format!("{huge}.5s"),
            format!("{huge}/3s"),
            format!("{huge}0s"),
        ] {
            assert!(bad.parse::<Time>().is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn grid_snaps_to_nearest_tick() {
        let g60 = TimeGrid::new(60);
        assert_eq!(g60.snap(Time::from_ratio(1, 50)), Time::from_ratio(1, 60));
        assert_eq!(g60.snap(Time::from_ratio(1, 200)), Time::ZERO);
        let g30 = TimeGrid::new(30);
        assert_eq!(g30.snap(Time::from_ratio(1, 50)), Time::from_ratio(1, 30));
        assert_eq!(g30.snap(Time::from_secs(-1) - Time::from_ratio(1, 100)), Time::from_secs(-1));
        assert_eq!(g30.tick(), Time::from_ratio(1, 30));
    }

    #[test]
    fn no_grid_leaves_times_alone() {
        let none: TimeGrid = ron::from_str("0").unwrap();
        for t in [Time::ZERO, Time::from_flicks(-7), Time::MAX] {
            assert_eq!(none.snap(t), t);
        }
    }

    proptest! {
        #[test]
        fn string_form_round_trips(flicks in any::<i64>()) {
            let t = Time::from_flicks(flicks);
            prop_assert_eq!(t.to_string().parse::<Time>(), Ok(t));
        }

        #[test]
        fn arithmetic_stops_at_the_ends(a in extreme(), b in extreme()) {
            let clamp = |v: i128| Time(v.clamp(i64::MIN as i128, i64::MAX as i128) as i64);
            let (x, y) = (Time(a), Time(b));
            let (a, b) = (a as i128, b as i128);
            prop_assert_eq!(x + y, clamp(a + b));
            prop_assert_eq!(x - y, clamp(a - b));
            prop_assert_eq!(x * y.0, clamp(a * b));
            prop_assert_eq!(-x, clamp(-a));
            let (mut sum, mut difference) = (x, x);
            sum += y;
            difference -= y;
            prop_assert_eq!((sum, difference), (x + y, x - y));
            prop_assert_eq!(Time::from_secs(x.0), clamp(a * FLICKS_PER_SECOND as i128));
            prop_assert_eq!(Time::from_ratio(x.0, 1), Time::from_secs(x.0));
        }

        #[test]
        fn snapping_stays_within_half_a_tick(flicks in extreme(), tps in 1..=u32::MAX) {
            let grid = TimeGrid::new(tps);
            let snapped = grid.snap(Time(flicks));
            let off = (snapped.0 as i128 - flicks as i128).abs();
            prop_assert!(off <= FLICKS_PER_SECOND as i128 / (2 * tps as i128) + 1, "off by {}", off);
        }

        #[test]
        fn any_number_parses_or_is_refused(n in any::<i128>(), d in any::<i128>(), frac in "[0-9]{0,20}") {
            for text in [format!("{n}f"), format!("{n}s"), format!("{n}.{frac}s"), format!("{n}/{d}s")] {
                if let Ok(t) = text.parse::<Time>() {
                    prop_assert_eq!(t.to_string().parse::<Time>(), Ok(t));
                }
            }
        }

        #[test]
        fn frame_times_round_trip(n in -100_000i64..100_000, rate in prop::sample::select(vec![24i64, 30, 60, 120])) {
            let t = Time::from_ratio(n, rate);
            prop_assert_eq!(t.to_string().parse::<Time>(), Ok(t));
            prop_assert!(!t.to_string().ends_with('f'), "{} should be readable", t);
        }
    }
}

/// Proved by Kani for every input (docs/testing.md, "Proofs").
#[cfg(kani)]
mod proofs {
    use super::*;

    fn clamp(v: i128) -> Time {
        Time(v.clamp(i64::MIN as i128, i64::MAX as i128) as i64)
    }

    #[kani::proof]
    fn sums_stop_at_the_ends() {
        let (a, b): (i64, i64) = (kani::any(), kani::any());
        assert!(Time(a) + Time(b) == clamp(a as i128 + b as i128));
        assert!(Time(a) - Time(b) == clamp(a as i128 - b as i128));
        assert!(-Time(a) == clamp(-(a as i128)));
    }

    #[kani::proof]
    fn products_stop_at_the_ends() {
        let (a, b): (i64, i64) = (kani::any(), kani::any());
        assert!(Time(a) * b == clamp(a as i128 * b as i128));
    }

    #[kani::proof]
    fn any_ratio_is_a_time() {
        let (num, den): (i64, i64) = (kani::any(), kani::any());
        kani::assume(den != 0);
        Time::from_ratio(num, den);
    }

    #[kani::proof]
    fn any_grid_snaps_without_a_panic() {
        TimeGrid::new(kani::any()).snap(Time(kani::any()));
    }
}
