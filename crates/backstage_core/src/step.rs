//! `step`: one fixed logic tick of the world, and the [`Ticker`] that turns
//! real time into whole ticks. See ADR 0008 ("`step` and `evaluate`") and
//! its "The fixed tick and input (M6)" implementation note.
//!
//! The world only ever moves in whole ticks, so the same project and inputs
//! give the same world at any frame rate. Rendering between ticks evaluates
//! a look-ahead copy ([`World::looking_ahead`]) and never feeds back.

use crate::input::InputFrame;
use crate::project::Project;
use crate::time::Time;
use crate::world::World;

/// Most ticks one frame runs. Real time beyond that (a stall, a breakpoint,
/// a suspended laptop) is dropped, so the game slows down rather than
/// spending ever longer catching up.
pub const MAX_TICKS_PER_FRAME: u32 = 8;

/// Runs one logic tick of `project.tick()`, in ADR 0008's order:
/// input, the director, state machines, game code, collision, then the
/// clocks. Only the first and last exist yet.
pub fn step(project: &Project, world: &mut World, input: &InputFrame) {
    // 1. Input: game code will read `input` here.
    let _ = input;
    // 2–5. The director, state machines, game code, and collision come with
    //      their roadmap items.
    // 6. Clocks, and with them every instance's time.
    world.advance(project.tick());
    world.ticks += 1;
}

/// How much of a frame's real time became ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed {
    /// Whole ticks to run now.
    pub ticks: u32,
    /// Real time dropped because the frame would have run more than
    /// [`MAX_TICKS_PER_FRAME`].
    pub dropped: Time,
}

/// Turns real time, a frame at a time, into whole ticks, keeping the
/// remainder for the next frame. Exact: a second of frames of any length is
/// always a second of ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticker {
    tick: Time,
    /// Real time not yet run as a tick, in `0..tick`.
    leftover: Time,
}

impl Ticker {
    pub fn new(tick: Time) -> Self {
        assert!(tick > Time::ZERO, "a tick takes time");
        Self { tick, leftover: Time::ZERO }
    }

    /// Adds `real` time (negative counts as none) and says how many ticks
    /// are due.
    pub fn elapse(&mut self, real: Time) -> Elapsed {
        let total = self.leftover + real.max(Time::ZERO);
        let due = total.flicks() / self.tick.flicks();
        let ticks = due.min(MAX_TICKS_PER_FRAME as i64);
        let dropped = self.tick * (due - ticks);
        self.leftover = total - self.tick * due;
        Elapsed { ticks: ticks as u32, dropped }
    }

    /// Real time since the last tick: how far to look ahead when rendering.
    pub fn leftover(&self) -> Time {
        self.leftover
    }

    pub fn tick(&self) -> Time {
        self.tick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample;
    use crate::time::FLICKS_PER_SECOND;

    const TICK: Time = Time::from_flicks(FLICKS_PER_SECOND / 60);

    fn ms(n: i64) -> Time {
        Time::from_ratio(n, 1000)
    }

    #[test]
    fn whole_ticks_and_the_remainder() {
        let mut t = Ticker::new(TICK);
        assert_eq!(t.elapse(ms(10)), Elapsed { ticks: 0, dropped: Time::ZERO });
        assert_eq!(t.leftover(), ms(10));
        assert_eq!(t.elapse(ms(10)).ticks, 1, "20 ms is one 16.7 ms tick");
        assert_eq!(t.leftover(), ms(20) - TICK);
        assert_eq!(t.elapse(TICK * 3).ticks, 3);
        assert_eq!(t.elapse(Time::ZERO).ticks, 0);
        assert_eq!(t.elapse(-ms(5)).ticks, 0, "time never runs backwards");
        assert_eq!(t.leftover(), ms(20) - TICK);
    }

    #[test]
    fn an_hour_of_irregular_frames_is_an_hour_of_ticks() {
        let mut t = Ticker::new(TICK);
        let frames = [ms(7), Time::from_ratio(1, 60), ms(33), Time::from_ratio(1, 144), ms(16)];
        let (mut real, mut ticks) = (Time::ZERO, 0i64);
        let mut i = 0;
        while real < Time::from_secs(3600) {
            let frame = frames[i % frames.len()];
            real += frame;
            ticks += t.elapse(frame).ticks as i64;
            i += 1;
        }
        assert_eq!(TICK * ticks + t.leftover(), real, "nothing lost or invented");
    }

    #[test]
    fn a_stall_runs_at_most_the_cap_and_drops_the_rest() {
        let mut t = Ticker::new(TICK);
        let e = t.elapse(Time::from_secs(2) + ms(5));
        assert_eq!(e.ticks, MAX_TICKS_PER_FRAME);
        assert_eq!(e.dropped, TICK * (120 - MAX_TICKS_PER_FRAME as i64));
        assert_eq!(t.leftover(), Time::from_secs(2) + ms(5) - TICK * 120, "the fraction is kept");
    }

    #[test]
    fn step_moves_one_tick_of_the_projects_rate() {
        let mut p = sample::bounce();
        let mut world = World::load(&p, p.home());
        step(&p, &mut world, &InputFrame::default());
        assert_eq!((world.ticks(), world.instance_time(world.root().unwrap())), (1, Some(TICK)));
        p.settings.tick_rate = 30;
        step(&p, &mut world, &InputFrame::default());
        assert_eq!(world.instance_time(world.root().unwrap()), Some(TICK + Time::from_ratio(1, 30)));
        assert_eq!(world.ticks(), 2);
    }

    /// Plays `world` for `seconds` with frames of `frame`, the way the
    /// player does, and returns the world and what the last frame drew from.
    fn play(project: &Project, frame: Time, seconds: i64) -> (World, World) {
        let mut world = World::load(project, project.home());
        let mut ticker = Ticker::new(project.tick());
        let mut real = Time::ZERO;
        let end = Time::from_secs(seconds);
        while real < end {
            let dt = frame.min(end - real);
            real += dt;
            for _ in 0..ticker.elapse(dt).ticks {
                step(project, &mut world, &InputFrame::default());
            }
        }
        let shown = world.looking_ahead(ticker.leftover());
        (world, shown)
    }

    #[test]
    fn the_world_is_the_same_at_any_frame_rate() {
        let p = crate::test_util::clocked_sample();
        let (want, _) = play(&p, TICK, 3);
        for frame in [Time::from_ratio(1, 30), Time::from_ratio(1, 144), ms(7), ms(41)] {
            let (world, _) = play(&p, frame, 3);
            assert_eq!(world, want, "{frame:?} frames");
        }
    }

    #[test]
    fn what_is_drawn_between_ticks_is_the_world_at_that_moment() {
        // Frames of 7 ms never line up with ticks; what each frame draws is
        // still exactly the world advanced by the real time so far.
        let p = crate::test_util::clocked_sample();
        let (_, shown) = play(&p, ms(7), 1);
        let mut exact = World::load(&p, p.home());
        exact.advance(Time::from_secs(1));
        let times = |w: &World| (w.iter().map(|(_, i)| i.time).collect::<Vec<_>>(), w.clocks().clone());
        let (shown_times, exact_times) = (times(&shown), times(&exact));
        assert_eq!(shown_times.0, exact_times.0);
        for (id, clock) in &exact_times.1 {
            assert_eq!(shown_times.1[id].now(), clock.now(), "{id:?}");
        }
        assert_eq!(
            crate::evaluate(&p, &shown, Time::ZERO),
            crate::evaluate(&p, &exact, Time::ZERO),
            "and so is what it draws"
        );
    }
}
