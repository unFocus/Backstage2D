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

pub mod camera;
pub mod clocks;
pub mod mixer;

pub use camera::{Camera, Shake};
pub use clocks::ClockState;

pub use mixer::{Layer, Mixer, Weight};

use crate::animation::{Property, Value};
use crate::id::{AnimId, ClockId, CompId, NodeId, SoundId, StateId};
use crate::node::{NodeKind, TimeMode};
use crate::project::Project;
use crate::rate::{Accumulator, Rate};
use crate::sound::{Music, MusicId};
use crate::time::Time;
use glam::Vec2;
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
    /// Values game code set on nodes of this instance's composition. They
    /// beat animation, which beats rest values (ADR 0008's precedence).
    /// Set through [`World::set_node`], which checks them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<NodeId, BTreeMap<Property, Value>>,
    /// The overrides as they stood when this tick's game code began, so
    /// frames between ticks can show code-driven motion moving smoothly
    /// from there (see [`World::looking_ahead`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub previous: BTreeMap<NodeId, BTreeMap<Property, Value>>,
    /// Strings game code shows on text nodes of this instance's
    /// composition, in place of their own. Set through [`World::set_text`].
    /// Strings don't interpolate: frames between ticks show them as set.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub texts: BTreeMap<NodeId, String>,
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
            overrides: BTreeMap::new(),
            previous: BTreeMap::new(),
            texts: BTreeMap::new(),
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
    /// A scene was entered (`go_to`) that game code hasn't yet been told
    /// about; `step` calls `Game::scene_started` and clears it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub(crate) entered: bool,
    /// The one-shot sounds this tick played, in order: `step` clears them as
    /// a tick starts, so after it they are that tick's sound events.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) played: Vec<SoundId>,
    /// Music game code started and hasn't finished stopping.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    music: BTreeMap<MusicId, Music>,
    #[serde(default, skip_serializing_if = "is_zero_count")]
    next_music: u32,
    /// Where the view looks, and any shake. Scene changes leave it as it is.
    #[serde(default, skip_serializing_if = "is_default_camera")]
    camera: Camera,
}

fn is_default_camera(c: &Camera) -> bool {
    *c == Camera::default()
}

fn is_zero_count(n: &u32) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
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
        self.entered = true;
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
    ///
    /// Clocks, and so clips, are exact at `dt`. Game code's overrides are
    /// interpolated instead: a number or colour shows `dt / tick` of the way
    /// from where the last tick's code began to where it left it, so code
    /// motion runs up to one tick behind and never overshoots. Discrete
    /// values, and ones with nothing to come from (just set, or `snap`ped),
    /// show as they are. Angles interpolate as plain numbers.
    pub fn looking_ahead(&self, project: &Project, dt: Time) -> World {
        let mut ahead = self.clone();
        // It plays nothing: sound comes from ticks only.
        ahead.played.clear();
        ahead.advance(dt);
        let tick = project.tick().flicks();
        let w = if tick > 0 { (dt.flicks() as f64 / tick as f64).clamp(0.0, 1.0) as f32 } else { 1.0 };
        for slot in &mut ahead.slots {
            let Some(instance) = slot.instance.as_mut() else { continue };
            for (node, props) in &mut instance.overrides {
                let Some(before) = instance.previous.get(node) else { continue };
                for (prop, value) in props.iter_mut() {
                    if let Some(&from) = before.get(prop)
                        && !prop.is_discrete()
                    {
                        *value = crate::eval::track::interpolate(from, *value, w);
                    }
                }
            }
        }
        // The view moves the same way, and the copy shows it as it stands.
        ahead.camera = Camera { position: self.camera.view_at(w), ..Camera::default() };
        ahead
    }

    /// Starts a tick's game code: each instance remembers its overrides as
    /// they are now, for [`World::looking_ahead`].
    pub(crate) fn remember_overrides(&mut self) {
        self.camera.remember();
        for slot in &mut self.slots {
            if let Some(i) = slot.instance.as_mut()
                && (!i.overrides.is_empty() || !i.previous.is_empty())
            {
                i.previous.clone_from(&i.overrides);
            }
        }
    }

    /// Shows an instance's placement and its nodes' overrides where they
    /// are now on the frames until the next tick, without moving there from
    /// where they were: for a teleport. False if it's gone.
    pub fn snap(&mut self, handle: Handle) -> bool {
        let Some(instance) = self.get(handle) else { return false };
        let placement = instance.parent.zip(instance.node);
        let own = instance.overrides.clone();
        self.get_mut(handle).expect("live").previous = own;
        if let Some((parent, node)) = placement
            && let Some(p) = self.get_mut(parent)
        {
            match p.overrides.get(&node).cloned() {
                Some(now) => p.previous.insert(node, now),
                None => p.previous.remove(&node),
            };
        }
        true
    }

    // Sound (ADR 0012).

    /// Plays a sound once, as this tick's event.
    pub fn play_sound(&mut self, sound: SoundId) {
        self.played.push(sound);
    }

    /// The one-shot sounds the last tick played, in order.
    pub fn sounds_played(&self) -> &[SoundId] {
        &self.played
    }

    /// Starts a sound as music: world state until stopped.
    pub fn play_music(&mut self, sound: SoundId) -> MusicId {
        let id = MusicId(self.next_music);
        self.next_music += 1;
        self.music.insert(id, Music { sound, started: self.ticks, stopping: None });
        id
    }

    /// Fades music out over `fade` of real time from this tick; the world
    /// forgets it when the fade is over (at the end of this tick for no
    /// fade). False if it's gone or already stopping.
    pub fn stop_music(&mut self, id: MusicId, fade: Time) -> bool {
        match self.music.get_mut(&id) {
            Some(music) if music.stopping.is_none() => {
                music.stopping = Some((self.ticks, fade.max(Time::ZERO)));
                true
            }
            _ => false,
        }
    }

    /// The music playing (or fading out), by its handle.
    pub fn music(&self) -> &BTreeMap<MusicId, Music> {
        &self.music
    }

    /// Ends a tick's sound: drops music whose fade-out is over by the end
    /// of the tick `tick` long.
    pub(crate) fn finish_music(&mut self, tick: Time) {
        let end = self.ticks + 1;
        self.music.retain(|_, music| match music.stopping {
            Some((since, fade)) => tick * ((end - since) as i64) < fade,
            None => true,
        });
    }

    // The camera.

    /// The camera: its position, any shake, and the view they make.
    pub fn camera(&self) -> &Camera {
        &self.camera
    }

    /// Points the view at `position`: that stage point is drawn at the
    /// stage's origin. Frames between ticks move there from where the view
    /// was; [`World::snap_camera`] cuts instead.
    pub fn set_camera(&mut self, position: Vec2) {
        self.camera.position = position;
    }

    /// Shows the view where it is now on the frames until the next tick,
    /// without moving there: for a cut.
    pub fn snap_camera(&mut self) {
        self.camera.snap();
    }

    /// Shakes the view: a jitter up to `amplitude` stage pixels that fades
    /// to nothing over `duration` of `clock` (real time for `None`, so it
    /// runs through a hit-stop on any clock). A stronger shake already
    /// running wins. False, starting nothing, for a clock the world lacks.
    pub fn shake(&mut self, amplitude: f32, duration: Time, clock: Option<ClockId>) -> bool {
        if clock.is_some_and(|c| !self.clocks.contains_key(&c)) {
            return false;
        }
        self.camera.shake(amplitude, duration, clock);
        true
    }

    /// Ends a tick's camera: any shake runs its clock's advance (`tick` of
    /// real time for none) and takes this tick's displacement.
    pub(crate) fn settle_camera(&mut self, tick: Time) {
        let advance = match self.camera.shake.and_then(|s| s.clock) {
            Some(clock) => self.clock_advance(clock).unwrap_or(Time::ZERO),
            None => tick,
        };
        self.camera.settle(advance, self.ticks);
    }

    /// How many logic ticks `step` has run on this world.
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    fn advance_instance(&mut self, handle: Handle, parent_delta: Time, clocks: &BTreeMap<ClockId, Time>) {
        let Some(instance) = self.get_mut(handle) else { return };
        let source = instance.clock.and_then(|c| clocks.get(&c).copied()).unwrap_or(parent_delta);
        let rate = instance.rate;
        let before = instance.time;
        instance.time += instance.acc.scale(source, rate);
        // Nothing past the end of time, so its children stop there too.
        let delta = instance.time - before;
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

    /// How far a clock moved on the last tick's advance: zero before the
    /// first, and while it's paused or held by a hit-stop.
    pub fn clock_advance(&self, id: ClockId) -> Option<Time> {
        self.clock(id).map(ClockState::last_advance)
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

    /// Overrides `prop` on `node` of an instance's composition until it's
    /// cleared: the value wins over animation and the rest value. False,
    /// changing nothing, if the instance is gone, the node isn't in its
    /// composition or lacks the property, the value is the wrong kind, or
    /// the property is `TimeOffset` (a synced instance follows its parent's
    /// clip; set its rate or play something instead).
    pub fn set_node(
        &mut self,
        project: &Project,
        handle: Handle,
        node: NodeId,
        prop: Property,
        value: Value,
    ) -> bool {
        let Some(instance) = self.get(handle) else { return false };
        let Some(n) = project.compositions.get(&instance.comp).and_then(|c| c.nodes.get(&node)) else {
            return false;
        };
        if prop == Property::TimeOffset || !prop.applies_to(&n.kind) || value.kind() != prop.value_kind() {
            return false;
        }
        let instance = self.get_mut(handle).expect("checked above");
        instance.overrides.entry(node).or_default().insert(prop, value);
        true
    }

    /// Drops an override, so animation (or the rest value) shows again.
    /// False if there was none.
    pub fn clear_node(&mut self, handle: Handle, node: NodeId, prop: Property) -> bool {
        let Some(instance) = self.get_mut(handle) else { return false };
        let Some(props) = instance.overrides.get_mut(&node) else { return false };
        let had = props.remove(&prop).is_some();
        if props.is_empty() {
            instance.overrides.remove(&node);
        }
        had
    }

    /// Shows `text` on the text node `node` of an instance's composition, in
    /// place of the node's own string, until cleared. False, changing
    /// nothing, if the instance is gone or the node isn't a text node of its
    /// composition.
    pub fn set_text(&mut self, project: &Project, handle: Handle, node: NodeId, text: &str) -> bool {
        let Some(instance) = self.get(handle) else { return false };
        let is_text = project
            .compositions
            .get(&instance.comp)
            .and_then(|c| c.nodes.get(&node))
            .is_some_and(|n| matches!(n.kind, crate::node::NodeKind::Text(_)));
        if !is_text {
            return false;
        }
        let texts = &mut self.get_mut(handle).expect("checked above").texts;
        match texts.get_mut(&node) {
            Some(old) if old == text => {}
            Some(old) => text.clone_into(old),
            None => {
                texts.insert(node, text.to_owned());
            }
        }
        true
    }

    /// Shows a text node's own string again. False if code set none.
    pub fn clear_text(&mut self, handle: Handle, node: NodeId) -> bool {
        self.get_mut(handle).is_some_and(|i| i.texts.remove(&node).is_some())
    }

    /// The string game code set on `node`, if any.
    pub fn text_override(&self, handle: Handle, node: NodeId) -> Option<&str> {
        self.get(handle)?.texts.get(&node).map(String::as_str)
    }

    /// The override on `node`'s `prop`, if game code set one. What the node
    /// shows (animation included) is `evaluate`'s to say: its `NodeState`s.
    pub fn node_override(&self, handle: Handle, node: NodeId, prop: Property) -> Option<Value> {
        self.get(handle)?.overrides.get(&node)?.get(&prop).copied()
    }

    /// Overrides a property of an instance's own placement, which lives on
    /// the `Instance` node its parent spawned it for: `set_node` there.
    /// False for the root, which has no placement.
    pub fn set(&mut self, project: &Project, handle: Handle, prop: Property, value: Value) -> bool {
        match self.placement(handle) {
            Some((parent, node)) => self.set_node(project, parent, node, prop, value),
            None => false,
        }
    }

    /// Drops an override of an instance's placement (see [`World::set`]).
    pub fn clear(&mut self, handle: Handle, prop: Property) -> bool {
        match self.placement(handle) {
            Some((parent, node)) => self.clear_node(parent, node, prop),
            None => false,
        }
    }

    /// The override of an instance's placement, if any (see [`World::set`]).
    pub fn placement_override(&self, handle: Handle, prop: Property) -> Option<Value> {
        let (parent, node) = self.placement(handle)?;
        self.node_override(parent, node, prop)
    }

    /// The parent and the `Instance` node an instance was spawned for.
    fn placement(&self, handle: Handle) -> Option<(Handle, NodeId)> {
        let instance = self.get(handle)?;
        Some((instance.parent?, instance.node?))
    }

    /// The instance at a `/`-separated path of node names under `from`, as
    /// game code finds things: `"hud/score"` is the instance on the node
    /// named `score` inside the one on `hud`. Each name is the first node of
    /// that name in its composition's tree order (see
    /// [`Composition::node_named`](crate::Composition::node_named)).
    pub fn find(&self, project: &Project, from: Handle, path: &str) -> Option<Handle> {
        let mut at = from;
        for name in path.split('/') {
            let comp = project.compositions.get(&self.get(at)?.comp)?;
            at = self.child(at, comp.node_named(name)?)?;
        }
        Some(at)
    }

    /// Every clock, by ID.
    pub fn clocks(&self) -> &BTreeMap<ClockId, ClockState> {
        &self.clocks
    }
}

#[cfg(test)]
mod tests;
