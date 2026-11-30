//! Times `evaluate` over a big world (ADR 0008 asks that it stay fast with
//! hundreds of instances), e.g.
//! `cargo run --release -p backstage_core --example world_bench -- 500`
//!
//! The project is `sample::crowd(pairs)`: the bounce sample plus `pairs`
//! instances that each hold a free-running and a synced ball. Half of the
//! free balls are mid-crossfade, so they blend two animations.

use backstage_core::{Instance, NodeKind, Time, TimeMode, World, evaluate, sample};
use std::time::{Duration, Instant};

fn main() {
    let pairs: u32 = match std::env::args().nth(1).map(|a| a.parse()) {
        None => 500,
        Some(Ok(n)) => n,
        Some(Err(_)) => {
            eprintln!("usage: world_bench [pairs, default 500]");
            std::process::exit(2);
        }
    };
    let project = sample::crowd(pairs);
    let started = Instant::now();
    let mut world = World::load(&project, project.home());
    let load = started.elapsed();

    // Crossfade every other free ball to squash, so their fades overlap the run.
    let free: Vec<_> = world
        .iter()
        .filter(|(_, i)| {
            let (Some(parent), Some(node)) = (i.parent.and_then(|p| world.get(p)), i.node) else {
                return false;
            };
            matches!(
                &project.compositions[&parent.comp].nodes[&node].kind,
                NodeKind::Instance(Instance { time: TimeMode::Free { .. }, .. })
            )
        })
        .map(|(h, _)| h)
        .collect();
    let fade = Time::from_secs(10);
    for (n, h) in free.into_iter().enumerate() {
        if n % 2 == 0 {
            world.crossfade(&project, h, sample::ids::BALL_SQUASH, fade);
        }
    }

    let frames = 600;
    let tick = Time::from_ratio(1, 60);
    let mut times: Vec<Duration> = Vec::with_capacity(frames);
    let mut advances: Vec<Duration> = Vec::with_capacity(frames);
    let mut lookaheads: Vec<Duration> = Vec::with_capacity(frames);
    let mut items = 0;
    for frame in 0..frames {
        let now = tick * frame as i64;
        let t = Instant::now();
        let scene = evaluate(&project, &world, now);
        times.push(t.elapsed());
        items = std::hint::black_box(scene).items.len();
        let t = Instant::now();
        world.advance(tick);
        advances.push(t.elapsed());
        // What the player draws between ticks: a copy moved on a little.
        let t = Instant::now();
        std::hint::black_box(world.looking_ahead(&project, Time::from_ratio(1, 120)));
        lookaheads.push(t.elapsed());
    }
    times.sort();
    advances.sort();
    lookaheads.sort();
    let at = |times: &[Duration], q: f64| times[((times.len() - 1) as f64 * q) as usize];
    let ms = |d: Duration| d.as_secs_f64() * 1e3;
    println!(
        "{} instances, {items} items: load {:.3} ms; evaluate over {frames} frames: median {:.3} ms, p99 {:.3} ms, max {:.3} ms; advance: median {:.3} ms; look-ahead copy: median {:.3} ms",
        world.len(),
        ms(load),
        ms(at(&times, 0.5)),
        ms(at(&times, 0.99)),
        ms(at(&times, 1.0)),
        ms(at(&advances, 0.5)),
        ms(at(&lookaheads, 0.5)),
    );
}
