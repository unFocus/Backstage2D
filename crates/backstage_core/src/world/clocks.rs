//! The project's named clocks as they run: each one's reading and rate,
//! advanced by its parent's advance. See ADR 0008's addendum.

use crate::id::ClockId;
use crate::project::Project;
use crate::rate::{Accumulator, Rate};
use crate::time::Time;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One clock while the world runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClockState {
    /// How much time this clock has run.
    pub now: Time,
    /// Its rate relative to its parent (or real time).
    pub rate: Rate,
    pub parent: Option<ClockId>,
    #[serde(default)]
    acc: Accumulator,
}

impl ClockState {
    pub fn new(rate: Rate, parent: Option<ClockId>) -> Self {
        Self { now: Time::ZERO, rate, parent, acc: Accumulator::default() }
    }
}

/// The project's clocks at zero, at their authored rates.
pub(crate) fn from_project(project: &Project) -> BTreeMap<ClockId, ClockState> {
    project.clocks.iter().map(|(&id, def)| (id, ClockState::new(def.rate, def.parent))).collect()
}

/// Advances every clock by `dt` of real time and returns how far each
/// moved. A parent always moves first, and a child moves by its parent's
/// advance at its own rate, so the arithmetic stays exact however deep the
/// chain. A clock whose parent is missing, or that is part of a cycle (a
/// valid project has neither), runs on real time.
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
    let clock = clocks.get_mut(&id).expect("resolved clocks exist");
    let rate = clock.rate;
    let delta = clock.acc.scale(source, rate);
    clock.now += delta;
    deltas.insert(id, delta);
    delta
}
