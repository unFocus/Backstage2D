//! The world: the live instances of compositions at runtime, in an arena
//! named by generational handles. See ADR 0008.
//!
//! Loading a scene spawns its composition and, recursively, an instance for
//! every `Instance` node in it, through the same `spawn` game code will use.
//! `evaluate` reads the world but tolerates a partial one: an `Instance` node
//! with no live instance bound to it plays its default animation, so an empty
//! world is valid (and is what the editor mostly uses).
//!
//! Time in the world is accumulated, never read from a global clock:
//! [`World::advance`] moves the project's named clocks and then every
//! instance's own `time`, each at its rate. Mixer layers and fades are timed
//! on their instance's `time`. See ADR 0008's addendum.

pub mod clocks;
pub mod mixer;

pub use clocks::ClockState;

pub use mixer::{Layer, Mixer, Weight};

use crate::id::{AnimId, ClockId, CompId, NodeId, StateId};
use crate::node::{NodeKind, TimeMode};
use crate::project::Project;
use crate::rate::{Accumulator, Rate};
use crate::time::Time;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

/// Deepest nesting `spawn` and `evaluate` follow; validation already rejects
/// compositions that contain themselves.
pub(crate) const MAX_DEPTH: usize = 64;

/// Names a live instance. A slot's generation bumps when it's freed, so a
/// handle to a despawned instance reads as gone, never as whatever reuses
/// the slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Handle {
    pub index: u32,
    pub generation: u32,
}

impl fmt::Display for Handle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}v{}", self.index, self.generation)
    }
}

/// A live instance of a composition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Instance {
    pub comp: CompId,
    pub parent: Option<Handle>,
    /// The `Instance` node in the parent's composition this was spawned for.
    pub node: Option<NodeId>,
    /// The live instance bound to each of this composition's `Instance` nodes.
    pub children: BTreeMap<NodeId, Handle>,
    /// What a free-running instance plays. `None` is its default animation
    /// at full weight from time zero. Synced instances ignore it.
    pub mixer: Option<Mixer>,
    /// This instance's own time: zero when spawned, then advanced by
    /// [`World::advance`]. Its mixer's layers and fades are timed on it.
    #[serde(default, skip_serializing_if = "is_zero_time")]
    pub time: Time,
    /// How fast `time` runs relative to what drives it, and so how fast
    /// everything under it runs too.
    #[serde(default, skip_serializing_if = "is_one")]
    pub rate: Rate,
    /// The clock that drives this instance, from its node. `None` follows
    /// its parent instance (or, for the root, real time).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clock: Option<ClockId>,
    #[serde(default, skip_serializing_if = "is_default_acc")]
    acc: Accumulator,
}

impl Instance {
    fn new(
        comp: CompId,
        parent: Option<(Handle, NodeId)>,
        clock: Option<ClockId>,
        mixer: Option<Mixer>,
    ) -> Self {
        Instance {
            comp,
            parent: parent.map(|(p, _)| p),
            node: parent.map(|(_, n)| n),
            children: BTreeMap::new(),
            mixer,
            time: Time::ZERO,
            rate: Rate::ONE,
            clock,
            acc: Accumulator::default(),
        }
    }
}

fn is_zero_time(t: &Time) -> bool {
    *t == Time::ZERO
}

fn is_one(r: &Rate) -> bool {
    *r == Rate::ONE
}

fn is_default_acc(a: &Accumulator) -> bool {
    *a == Accumulator::default()
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
struct Slot {
    generation: u32,
    instance: Option<Instance>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct World {
    slots: Vec<Slot>,
    /// Freed slot indices, reused last-freed first.
    free: Vec<u32>,
    root: Option<Handle>,
    /// The project's named clocks, as they run now.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    clocks: BTreeMap<ClockId, ClockState>,
    /// How many logic ticks `step` has run.
    #[serde(default, skip_serializing_if = "is_zero_ticks")]
    pub(crate) ticks: u64,
    /// The director's current scene, if this world runs one (`start`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) director: Option<DirectorState>,
    /// Events raised since the director last ran (`raise`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) events: Vec<String>,
}

/// Where the director is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DirectorState {
    pub scene: StateId,
    /// Real time (ticks) spent in it.
    pub since: Time,
}

fn is_zero_ticks(n: &u64) -> bool {
    *n == 0
}

impl World {
    /// A world with `comp` as its scene: the root and its authored tree.
    /// The project's clocks start at zero at their authored rates.
    pub fn load(project: &Project, comp: CompId) -> World {
        let mut world = World { clocks: clocks::from_project(project), ..World::default() };
        world.spawn(project, comp, None);
        world
    }

    /// The project's game, from its start: the director's start scene
    /// loaded and the clocks at zero. What the player runs.
    pub fn start(project: &Project) -> World {
        let mut world = World::load(project, project.home());
        world.director = Some(DirectorState { scene: project.director.start, since: Time::ZERO });
        world
    }

    /// The director's current scene; `None` for a world not started with
    /// [`World::start`].
    pub fn scene(&self) -> Option<StateId> {
        self.director.as_ref().map(|d| d.scene)
    }

    /// Changes scene at once: the current scene's tree is despawned and the
    /// new one's spawned, the way loading does. The clocks run on. False if
    /// the project has no such scene or this world runs no director.
    pub fn go_to(&mut self, project: &Project, scene: StateId) -> bool {
        let Some(comp) = project.director.states.get(&scene).map(|s| s.comp) else { return false };
        let Some(director) = self.director.as_mut() else { return false };
        *director = DirectorState { scene, since: Time::ZERO };
        self.spawn(project, comp, None).is_some()
    }

    /// Raises a named event for the director's `Event` transitions. The
    /// director sees it once, on the next `step` (game code runs after the
    /// director within a tick, so what it raises counts from the next).
    pub fn raise(&mut self, event: impl Into<String>) {
        self.events.push(event.into());
    }

    /// Only a root instance of `comp` at `time`, with nothing spawned under
    /// it, so everything inside plays its defaults on the root's time. What
    /// the editor needs to show an animation at its playhead.
    pub fn with_root(comp: CompId, mixer: Option<Mixer>, time: Time) -> World {
        let mut world = World::default();
        let root = world.insert(Instance { time, ..Instance::new(comp, None, None, mixer) });
        world.root = Some(root);
        world
    }

    /// Spawns an instance of `comp` and its authored tree. With no parent it
    /// becomes the root, replacing (and despawning) any old one. With a
    /// parent, it binds to `node`, which must be an `Instance` node of
    /// `comp` in the parent's composition with nothing bound to it yet.
    pub fn spawn(
        &mut self,
        project: &Project,
        comp: CompId,
        parent: Option<(Handle, NodeId)>,
    ) -> Option<Handle> {
        project.compositions.get(&comp)?;
        match parent {
            None => {
                if let Some(old) = self.root {
                    self.despawn(old);
                }
                let root = self.spawn_tree(project, comp, None, 0);
                self.root = Some(root);
                Some(root)
            }
            Some((parent, node)) => {
                let owner = self.get(parent)?;
                if owner.children.contains_key(&node) {
                    return None;
                }
                let NodeKind::Instance(i) = &project.compositions.get(&owner.comp)?.nodes.get(&node)?.kind
                else {
                    return None;
                };
                if i.comp != comp {
                    return None;
                }
                let depth = self.depth(parent) + 1;
                if depth > MAX_DEPTH {
                    return None;
                }
                Some(self.spawn_tree(project, comp, Some((parent, node)), depth))
            }
        }
    }

    fn spawn_tree(
        &mut self,
        project: &Project,
        comp: CompId,
        parent: Option<(Handle, NodeId)>,
        depth: usize,
    ) -> Handle {
        let clock = parent.and_then(|(p, n)| {
            let owner = self.get(p)?;
            match &project.compositions.get(&owner.comp)?.nodes.get(&n)?.kind {
                NodeKind::Instance(i) => i.clock,
                _ => None,
            }
        });
        let handle = self.insert(Instance::new(comp, parent, clock, None));
        if let Some((p, n)) = parent {
            self.get_mut(p).expect("parent is live").children.insert(n, handle);
        }
        if depth < MAX_DEPTH {
            // Node-ID order, so the same project always gives the same world.
            let nested: Vec<(NodeId, CompId)> = project.compositions[&comp]
                .nodes
                .iter()
                .filter_map(|(id, node)| match &node.kind {
                    NodeKind::Instance(i) if project.compositions.contains_key(&i.comp) => {
                        Some((*id, i.comp))
                    }
                    _ => None,
                })
                .collect();
            for (node, child) in nested {
                self.spawn_tree(project, child, Some((handle, node)), depth + 1);
            }
        }
        handle
    }

    fn insert(&mut self, instance: Instance) -> Handle {
        match self.free.pop() {
            Some(index) => {
                let slot = &mut self.slots[index as usize];
                slot.instance = Some(instance);
                Handle { index, generation: slot.generation }
            }
            None => {
                self.slots.push(Slot { generation: 0, instance: Some(instance) });
                Handle { index: self.slots.len() as u32 - 1, generation: 0 }
            }
        }
    }

    /// Removes an instance and everything under it. False if it was gone.
    pub fn despawn(&mut self, handle: Handle) -> bool {
        let Some(instance) = self.get(handle).cloned() else { return false };
        for child in instance.children.values() {
            self.despawn(*child);
        }
        if let (Some(parent), Some(node)) = (instance.parent, instance.node)
            && let Some(p) = self.get_mut(parent)
        {
            p.children.remove(&node);
        }
        if self.root == Some(handle) {
            self.root = None;
        }
        let slot = &mut self.slots[handle.index as usize];
        slot.instance = None;
        slot.generation = slot.generation.wrapping_add(1);
        self.free.push(handle.index);
        true
    }

    pub fn get(&self, handle: Handle) -> Option<&Instance> {
        let slot = self.slots.get(handle.index as usize)?;
        (slot.generation == handle.generation).then_some(slot.instance.as_ref()).flatten()
    }

    pub fn get_mut(&mut self, handle: Handle) -> Option<&mut Instance> {
        let slot = self.slots.get_mut(handle.index as usize)?;
        (slot.generation == handle.generation).then_some(slot.instance.as_mut()).flatten()
    }

    /// The scene's root instance.
    pub fn root(&self) -> Option<Handle> {
        self.root
    }

    /// The live instance bound to `node` inside `parent`.
    pub fn child(&self, parent: Handle, node: NodeId) -> Option<Handle> {
        self.get(parent)?.children.get(&node).copied()
    }

    /// How many instances are live.
    pub fn len(&self) -> usize {
        self.slots.len() - self.free.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Every live instance, by slot.
    pub fn iter(&self) -> impl Iterator<Item = (Handle, &Instance)> {
        self.slots.iter().enumerate().filter_map(|(index, slot)| {
            let handle = Handle { index: index as u32, generation: slot.generation };
            slot.instance.as_ref().map(|i| (handle, i))
        })
    }

    /// The chain of `Instance` nodes from the root to `handle`, as the
    /// document names it. Empty for the root, `None` if gone.
    pub fn node_path(&self, handle: Handle) -> Option<Vec<NodeId>> {
        let mut path = Vec::new();
        let mut at = self.get(handle)?;
        while let (Some(parent), Some(node)) = (at.parent, at.node) {
            path.push(node);
            at = self.get(parent)?;
        }
        path.reverse();
        Some(path)
    }

    fn depth(&self, handle: Handle) -> usize {
        let mut depth = 0;
        let mut at = self.get(handle).and_then(|i| i.parent);
        while let Some(h) = at {
            depth += 1;
            at = self.get(h).and_then(|i| i.parent);
        }
        depth
    }

    /// The animation an instance plays by default: the one its node
    /// configures, else its composition's default.
    pub fn default_animation(&self, project: &Project, handle: Handle) -> Option<AnimId> {
        let instance = self.get(handle)?;
        let comp = project.compositions.get(&instance.comp)?;
        let configured = match (instance.parent.and_then(|p| self.get(p)), instance.node) {
            (Some(parent), Some(node)) => {
                match &project.compositions.get(&parent.comp)?.nodes.get(&node)?.kind {
                    NodeKind::Instance(i) => match i.time {
                        TimeMode::Free { animation } => animation,
                        TimeMode::Synced { animation, .. } => Some(animation),
                    },
                    _ => None,
                }
            }
            _ => None,
        };
        configured.or(comp.default_animation)
    }

    /// Switches an instance to `anim` immediately, from its start. False if
    /// the instance is gone.
    pub fn play(&mut self, handle: Handle, anim: AnimId) -> bool {
        let Some(instance) = self.get_mut(handle) else { return false };
        instance.mixer = Some(Mixer::playing(anim, instance.time));
        true
    }

    /// Fades an instance over to `anim` across `duration` of its own time
    /// (see `Mixer::crossfade`), starting from its default if it has no
    /// mixer yet. False if the instance is gone.
    pub fn crossfade(&mut self, project: &Project, handle: Handle, anim: AnimId, duration: Time) -> bool {
        let default = self.default_animation(project, handle);
        let Some(instance) = self.get_mut(handle) else { return false };
        let now = instance.time;
        instance.mixer.get_or_insert_with(|| Mixer::implicit(default)).crossfade(anim, now, duration);
        true
    }

    /// Drops mixer layers that have faded out for good.
    pub fn prune(&mut self) {
        for slot in &mut self.slots {
            if let Some(instance) = slot.instance.as_mut()
                && let Some(mixer) = instance.mixer.as_mut()
            {
                mixer.prune(instance.time);
            }
        }
    }

    /// Moves time forward by `dt` of real time: first the clocks, each by
    /// its parent's advance (or `dt`) at its rate, then every instance from
    /// the root down, each by its clock's advance (or else its parent
    /// instance's, or `dt` for the root) at its own rate. Exact: rates are
    /// rational and what doesn't divide out carries to the next call.
    pub fn advance(&mut self, dt: Time) {
        let deltas = clocks::advance(&mut self.clocks, dt);
        if let Some(root) = self.root {
            self.advance_instance(root, dt, &deltas);
        }
    }

    /// A copy of this world moved on by `dt`: what to draw `dt` after the
    /// last tick. Only time moves in it (no `step`), so drawing it never
    /// runs logic ahead, and it never feeds back into the world.
    pub fn looking_ahead(&self, dt: Time) -> World {
        let mut ahead = self.clone();
        ahead.advance(dt);
        ahead
    }

    /// How many logic ticks `step` has run on this world.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    fn advance_instance(&mut self, handle: Handle, parent_delta: Time, clocks: &BTreeMap<ClockId, Time>) {
        let Some(instance) = self.get_mut(handle) else { return };
        let source = instance.clock.and_then(|c| clocks.get(&c).copied()).unwrap_or(parent_delta);
        let rate = instance.rate;
        let delta = instance.acc.scale(source, rate);
        instance.time += delta;
        let children: Vec<Handle> = instance.children.values().copied().collect();
        for child in children {
            self.advance_instance(child, delta, clocks);
        }
    }

    /// A clock's state, if the world has it.
    pub fn clock(&self, id: ClockId) -> Option<&ClockState> {
        self.clocks.get(&id)
    }

    /// How much time a clock has run.
    pub fn clock_now(&self, id: ClockId) -> Option<Time> {
        self.clock(id).map(ClockState::now)
    }

    /// An instance's own time.
    pub fn instance_time(&self, handle: Handle) -> Option<Time> {
        self.get(handle).map(|i| i.time)
    }

    /// Sets a clock's rate from now on, ending any ramp. False if the world
    /// has no such clock.
    pub fn set_clock_rate(&mut self, id: ClockId, rate: Rate) -> bool {
        self.clocks.get_mut(&id).map(|c| c.set_rate(rate)).is_some()
    }

    /// Changes a clock's rate to `to` linearly over `over` of its parent's
    /// time (real time for a clock with no parent), from wherever it is now,
    /// mid-ramp included. Over no time, it's `set_clock_rate`.
    pub fn ramp_clock_rate(&mut self, id: ClockId, to: Rate, over: Time) -> bool {
        self.clocks.get_mut(&id).map(|c| c.ramp_to(to, over)).is_some()
    }

    /// Stops a clock, and everything on it, until `resume_clock`. Its rate
    /// is kept.
    pub fn pause_clock(&mut self, id: ClockId) -> bool {
        self.clocks.get_mut(&id).map(|c| c.set_paused(true)).is_some()
    }

    pub fn resume_clock(&mut self, id: ClockId) -> bool {
        self.clocks.get_mut(&id).map(|c| c.set_paused(false)).is_some()
    }

    /// Holds a clock still for `duration` of its parent's time (so the hold
    /// itself runs out, unlike a pause of the same clock), then lets it run
    /// on. A hit-stop already running ends at whichever end is later.
    pub fn hit_stop(&mut self, id: ClockId, duration: Time) -> bool {
        self.clocks.get_mut(&id).map(|c| c.hit_stop(duration)).is_some()
    }

    /// Sets how fast an instance (and everything under it on no clock of
    /// its own) runs relative to what drives it. False if it's gone.
    pub fn set_rate(&mut self, handle: Handle, rate: Rate) -> bool {
        self.get_mut(handle).map(|i| i.rate = rate).is_some()
    }

    /// Every clock, by ID.
    pub fn clocks(&self) -> &BTreeMap<ClockId, ClockState> {
        &self.clocks
    }
}

#[cfg(test)]
mod tests;
