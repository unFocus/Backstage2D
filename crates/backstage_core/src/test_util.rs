//! Helpers shared by unit tests.

use crate::node::NodeKind;
use crate::project::Project;
use crate::time::Time;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

/// A fresh, empty directory under the system temp dir.
pub fn tempdir(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "backstage-core-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The logic tick tests advance worlds by.
pub const TICK: Time = Time::from_flicks(crate::time::FLICKS_PER_SECOND / 60);

/// Advances `world` by `span` of real time in 60 Hz ticks, the last one
/// partial if `span` isn't a whole number of them.
pub fn run(world: &mut crate::world::World, mut span: Time) {
    while span > Time::ZERO {
        let dt = span.min(TICK);
        world.advance(dt);
        span -= dt;
    }
}

/// Advances `world` until its root (on real time) reads `t`.
pub fn run_until(world: &mut crate::world::World, t: Time) {
    let now = world.get(world.root().expect("a root")).expect("a live root").time;
    assert!(t >= now, "worlds don't run backwards: {now:?} to {t:?}");
    run(world, t - now);
}

/// Clocks in [`clocked_sample`].
pub mod clocks {
    use crate::id::ClockId;
    pub const WORLD: ClockId = ClockId::from_raw(1);
    pub const PLANTS: ClockId = ClockId::from_raw(2);
    pub const UI: ClockId = ClockId::from_raw(3);
}

/// The sample with three clocks: `world` at half speed, `plants` under it at
/// half again, and `ui` on real time. The free ball runs on `plants`.
pub fn clocked_sample() -> Project {
    use crate::project::ClockDef;
    use crate::rate::Rate;
    use crate::sample::ids::{FREE_BALL, STAGE};
    use clocks::*;
    let half = Rate::new(1, 2).unwrap();
    let mut p = crate::sample::bounce();
    p.clocks.insert(WORLD, ClockDef::new("world").with_rate(half));
    p.clocks.insert(PLANTS, ClockDef::new("plants").with_rate(half).under(WORLD));
    p.clocks.insert(UI, ClockDef::new("ui"));
    let node = p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap();
    let NodeKind::Instance(i) = &mut node.kind else { unreachable!() };
    i.clock = Some(PLANTS);
    p.validate().unwrap();
    p
}
