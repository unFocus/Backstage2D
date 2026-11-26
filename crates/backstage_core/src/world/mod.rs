//! The world: the live instances of compositions at runtime, in an arena
//! named by generational handles. See ADR 0008.
//!
//! Loading a scene spawns its composition and, recursively, an instance for
//! every `Instance` node in it, through the same `spawn` game code will use.
//! `evaluate` reads the world but tolerates a partial one: an `Instance` node
//! with no live instance bound to it plays its default animation, so an empty
//! world is valid (and is what the editor mostly uses).

pub mod mixer;

pub use mixer::{Layer, Mixer, Weight};

use crate::id::{AnimId, CompId, NodeId};
use crate::node::{NodeKind, TimeMode};
use crate::project::Project;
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
}

impl World {
    /// A world with `comp` as its scene: the root and its authored tree.
    pub fn load(project: &Project, comp: CompId) -> World {
        let mut world = World::default();
        world.spawn(project, comp, None);
        world
    }

    /// Only a root instance of `comp`, with nothing spawned under it, so
    /// everything inside plays its defaults. What the editor needs to show
    /// an animation on the composition it edits.
    pub fn with_root(comp: CompId, mixer: Option<Mixer>) -> World {
        let mut world = World::default();
        let root =
            world.insert(Instance { comp, parent: None, node: None, children: BTreeMap::new(), mixer });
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
        let handle = self.insert(Instance {
            comp,
            parent: parent.map(|(p, _)| p),
            node: parent.map(|(_, n)| n),
            children: BTreeMap::new(),
            mixer: None,
        });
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
    pub fn play(&mut self, handle: Handle, anim: AnimId, now: Time) -> bool {
        let Some(instance) = self.get_mut(handle) else { return false };
        instance.mixer = Some(Mixer::playing(anim, now));
        true
    }

    /// Fades an instance over to `anim` across `duration` (see
    /// `Mixer::crossfade`), starting from its default if it has no mixer
    /// yet. False if the instance is gone.
    pub fn crossfade(
        &mut self,
        project: &Project,
        handle: Handle,
        anim: AnimId,
        now: Time,
        duration: Time,
    ) -> bool {
        let default = self.default_animation(project, handle);
        let Some(instance) = self.get_mut(handle) else { return false };
        instance.mixer.get_or_insert_with(|| Mixer::implicit(default)).crossfade(anim, now, duration);
        true
    }

    /// Drops mixer layers that have faded out for good.
    pub fn prune(&mut self, now: Time) {
        for slot in &mut self.slots {
            if let Some(mixer) = slot.instance.as_mut().and_then(|i| i.mixer.as_mut()) {
                mixer.prune(now);
            }
        }
    }
}

#[cfg(test)]
mod tests;
