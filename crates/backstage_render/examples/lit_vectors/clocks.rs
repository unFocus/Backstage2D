//! Named clocks that accumulate on a fixed tick, in integer flicks, as ADR
//! 0008's addendum describes. Changing a rate changes only how the clock moves
//! from now on, so it can never jump.

use backstage_core::{FLICKS_PER_SECOND, Time};

/// The logic tick, 60 Hz.
pub const TICK: i64 = FLICKS_PER_SECOND / 60;

/// An exact rate: `num / den` of real time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    pub num: i64,
    pub den: i64,
}

impl Rate {
    pub const fn new(num: i64, den: i64) -> Self {
        Self { num, den }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clock {
    now: i64,
    /// Flicks over `rate.den` not yet added, so slow rates lose nothing.
    remainder: i64,
    rate: Rate,
}

impl Clock {
    pub fn new(start: Time, rate: Rate) -> Self {
        Self { now: start.flicks(), remainder: 0, rate }
    }

    pub fn now(&self) -> Time {
        Time::from_flicks(self.now)
    }

    pub fn set_rate(&mut self, rate: Rate) {
        // The remainder was in the old rate's units; rescale it so that it
        // keeps its value.
        self.remainder = self.remainder * rate.den / self.rate.den;
        self.rate = rate;
    }

    pub fn tick(&mut self) {
        let scaled = TICK * self.rate.num + self.remainder;
        self.now += scaled / self.rate.den;
        self.remainder = scaled % self.rate.den;
    }
}

/// The experiment's two clocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clocks {
    pub world: Clock,
    pub plants: Clock,
}

impl Clocks {
    pub fn new(plants_start: Time) -> Self {
        let real_time = Rate::new(1, 1);
        Self { world: Clock::new(Time::ZERO, real_time), plants: Clock::new(plants_start, real_time) }
    }

    pub fn tick(&mut self) {
        self.world.tick();
        self.plants.tick();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(clock: &mut Clock, ticks: i64) {
        for _ in 0..ticks {
            clock.tick();
        }
    }

    #[test]
    fn accumulation_is_exact_over_many_ticks() {
        for (rate, expected) in [
            (Rate::new(1, 1), 3600),
            (Rate::new(64, 1), 3600 * 64),
            (Rate::new(1, 4), 900),
            // A rate that doesn't divide the tick evenly loses nothing.
            (Rate::new(1, 7), 0),
        ] {
            let mut clock = Clock::new(Time::ZERO, rate);
            run(&mut clock, 60 * 3600);
            let flicks =
                if expected == 0 { 3600 * FLICKS_PER_SECOND / 7 } else { expected * FLICKS_PER_SECOND };
            assert_eq!(clock.now().flicks(), flicks, "{rate:?}");
        }
    }

    #[test]
    fn changing_a_rate_never_jumps_the_clock() {
        let mut clock = Clock::new(Time::ZERO, Rate::new(1, 3));
        run(&mut clock, 100);
        let before = clock.now();
        clock.set_rate(Rate::new(64, 1));
        assert_eq!(clock.now(), before);
        clock.tick();
        let step = clock.now().flicks() - before.flicks();
        assert!((step - 64 * TICK).abs() <= 1, "one tick at the new rate: {step}");
    }

    #[test]
    fn the_plants_clock_leaves_the_world_alone() {
        let mut fast = Clocks::new(Time::ZERO);
        fast.plants.set_rate(Rate::new(64, 1));
        let mut plain = Clocks::new(Time::ZERO);
        for _ in 0..600 {
            fast.tick();
            plain.tick();
        }
        assert_eq!(fast.world, plain.world);
        assert_eq!(fast.plants.now().flicks(), 64 * plain.plants.now().flicks());
    }
}
