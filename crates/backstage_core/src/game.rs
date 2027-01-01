//! Game code: the [`Game`] trait that `step` runs each tick, and [`Cx`],
//! the engine API it calls. See ADR 0008 ("Code parity") and ADR 0009.
//!
//! A game is a plain value (its own state) with three hooks: `start` once,
//! `scene_started` whenever the director enters a scene (the start scene
//! included), and `tick` every logic tick. Waiting is done in game state
//! (count ticks, remember a phase), not with coroutines. Game code reaches
//! the world only through `cx: &mut Cx`, a parameter, so it follows ADR
//! 0009's rule: borrows only as parameters, handles for everything shared.
//!
//! `Cx` takes names (of nodes, clips, clocks, scenes, actions) and gives out
//! handles, so game code never holds the document's IDs.

use crate::animation::{Property, Value};
use crate::id::NodeId;
use crate::input::InputFrame;
use crate::node::{Node, NodeKind};
use crate::project::{Composition, Project};
use crate::rate::Rate;
use crate::sound::MusicId;
use crate::time::Time;
use crate::world::{Handle, World};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// A game's code and state. State is a value: it clones, serializes, and
/// (with the world) is everything a replay or a save needs.
pub trait Game: Clone + Serialize + DeserializeOwned {
    /// Once, when the game starts, before the start scene's `scene_started`.
    fn start(&mut self, _cx: &mut Cx) {}
    /// After the director enters a scene (its tree is already spawned).
    fn scene_started(&mut self, _cx: &mut Cx) {}
    /// Every logic tick, after the director and before the clocks move.
    fn tick(&mut self, cx: &mut Cx);
}

/// No game code: what a movie without code runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct NoGame;

impl Game for NoGame {
    fn tick(&mut self, _cx: &mut Cx) {}
}

/// The project's game from its start: the start scene loaded, then the
/// game's `start` and `scene_started` hooks, with no input.
pub fn start(project: &Project, game: &mut impl Game) -> World {
    let mut world = World::start(project);
    let input = InputFrame::default();
    let mut cx = Cx::new(project, &mut world, &input);
    game.start(&mut cx);
    game.scene_started(&mut cx);
    world
}

/// What game code gets each hook: the project, the world, and this tick's
/// input, behind the engine API.
pub struct Cx<'a> {
    project: &'a Project,
    world: &'a mut World,
    input: &'a InputFrame,
}

impl<'a> Cx<'a> {
    pub fn new(project: &'a Project, world: &'a mut World, input: &'a InputFrame) -> Self {
        Cx { project, world, input }
    }

    pub fn project(&self) -> &Project {
        self.project
    }

    /// The world, read only. Changes go through `Cx`'s methods.
    pub fn world(&self) -> &World {
        self.world
    }

    // Time and input.

    /// How much time this tick covers: the project's tick.
    pub fn dt(&self) -> Time {
        self.project.tick()
    }

    /// How much time the clock named `clock` moved on the last tick: what
    /// code moving things on that clock should move them by, so they slow,
    /// pause, and stop for a hit-stop with it. Game code runs before the
    /// tick's clocks advance, so a change made now (a rate, a pause, a
    /// hit-stop) shows from the next tick on. Zero before the first tick;
    /// `None` if there's no such clock.
    pub fn clock_dt(&self, clock: &str) -> Option<Time> {
        self.project.clock_named(clock).and_then(|id| self.world.clock_advance(id))
    }

    /// Ticks run before this one.
    pub fn ticks(&self) -> u64 {
        self.world.ticks()
    }

    pub fn input(&self) -> &InputFrame {
        self.input
    }

    /// Whether the named action is held at the end of this tick.
    pub fn held(&self, action: &str) -> bool {
        self.input.held(self.project, action)
    }

    /// Whether the named action was pressed during this tick.
    pub fn pressed(&self, action: &str) -> bool {
        self.input.pressed(self.project, action)
    }

    pub fn released(&self, action: &str) -> bool {
        self.input.released(self.project, action)
    }

    // Scenes and events.

    /// The current scene's name.
    pub fn scene(&self) -> Option<&str> {
        let id = self.world.scene()?;
        self.project.director.states.get(&id).map(|s| s.name.as_str())
    }

    /// Changes scene now (the director's way: the old tree goes, the new one
    /// is spawned). `scene_started` runs at the start of the next tick.
    /// False if there's no such scene.
    pub fn go_to(&mut self, scene: &str) -> bool {
        match self.project.scene_named(scene) {
            Some(id) => self.world.go_to(self.project, id),
            None => false,
        }
    }

    /// Raises an event for the director's `Event` transitions; it sees it
    /// next tick.
    pub fn raise(&mut self, event: &str) {
        self.world.raise(event);
    }

    // Instances.

    /// The scene's root instance.
    pub fn root(&self) -> Option<Handle> {
        self.world.root()
    }

    /// An instance by its path of node names from the root (`"hud/score"`).
    pub fn find(&self, path: &str) -> Option<Handle> {
        self.world.find(self.project, self.world.root()?, path)
    }

    /// An instance by its path of node names under `from`.
    pub fn find_in(&self, from: Handle, path: &str) -> Option<Handle> {
        self.world.find(self.project, from, path)
    }

    /// Whether the instance is still live.
    pub fn exists(&self, handle: Handle) -> bool {
        self.world.get(handle).is_some()
    }

    /// Live child instance handles of `handle` in deterministic composition
    /// DFS/z-order. Returns an empty `Vec` for a stale handle.
    pub fn children(&self, handle: Handle) -> Vec<Handle> {
        let Some(inst) = self.world.get(handle) else { return Vec::new() };
        let Some(comp) = self.project.compositions.get(&inst.comp) else { return Vec::new() };
        self.collect_children(comp, inst, comp.root)
    }

    /// Live child instance handles nested under the named `Group` node inside
    /// `handle`'s composition in DFS/z-order. Returns an empty `Vec` if
    /// `handle` is stale or no matching `Group` is found.
    pub fn children_in(&self, handle: Handle, group: &str) -> Vec<Handle> {
        let Some(inst) = self.world.get(handle) else { return Vec::new() };
        let Some(comp) = self.project.compositions.get(&inst.comp) else { return Vec::new() };
        let direct = comp.nodes.get(&comp.root).and_then(|root| {
            root.children.iter().copied().find(|id| {
                comp.nodes.get(id).is_some_and(|n| n.name == group && matches!(n.kind, NodeKind::Group))
            })
        });
        let group_id = direct.or_else(|| {
            let mut stack = vec![comp.root];
            while let Some(id) = stack.pop() {
                let Some(node) = comp.nodes.get(&id) else { continue };
                if node.name == group && matches!(node.kind, NodeKind::Group) {
                    return Some(id);
                }
                stack.extend(node.children.iter().rev());
            }
            None
        });
        let Some(group_id) = group_id else { return Vec::new() };
        self.collect_children(comp, inst, group_id)
    }

    /// The placement node's name in its parent composition, or the root node's
    /// name for the root instance. `None` for a stale handle.
    pub fn name(&self, handle: Handle) -> Option<&'a str> {
        let inst = self.world.get(handle)?;
        if inst.parent.is_some() {
            self.placement_node(handle).map(|n| n.name.as_str())
        } else {
            self.project.compositions.get(&inst.comp)?.root_node().map(|n| n.name.as_str())
        }
    }

    /// The name of `handle`'s composition. `None` for a stale handle.
    pub fn composition_name(&self, handle: Handle) -> Option<&'a str> {
        self.composition(handle).map(|c| c.name.as_str())
    }

    /// The tags on `handle`'s placement node, or `&[]` for the root instance
    /// or a stale handle.
    pub fn tags(&self, handle: Handle) -> &'a [String] {
        self.placement_node(handle).map_or(&[], |n| n.tags.as_slice())
    }

    /// Whether `handle`'s placement node has `tag`.
    pub fn has_tag(&self, handle: Handle, tag: &str) -> bool {
        self.tags(handle).iter().any(|t| t == tag)
    }

    /// Spawns the composition of the `Instance` node named `node` in
    /// `parent`'s composition, bound to it. `None` if there's no such node
    /// or something is already bound there.
    pub fn spawn(&mut self, parent: Handle, node: &str) -> Option<Handle> {
        let (id, comp) = {
            let composition = self.composition(parent)?;
            let id = composition.node_named(node)?;
            match &composition.nodes[&id].kind {
                NodeKind::Instance(i) => (id, i.comp),
                _ => return None,
            }
        };
        self.world.spawn(self.project, comp, Some((parent, id)))
    }

    /// Removes an instance and everything under it. False if it was gone.
    pub fn despawn(&mut self, handle: Handle) -> bool {
        self.world.despawn(handle)
    }

    // Properties.

    /// Sets a property of an instance's placement (its position, scale,
    /// visibility, …), over animation, until cleared. False for the root,
    /// a stale handle, or a value of the wrong kind.
    pub fn set(&mut self, handle: Handle, prop: Property, value: Value) -> bool {
        self.world.set(self.project, handle, prop, value)
    }

    /// Sets a number property (`X`, `Y`, `Rotation`, `Opacity`, …) of an
    /// instance's placement.
    pub fn set_number(&mut self, handle: Handle, prop: Property, value: f32) -> bool {
        self.set(handle, prop, Value::Number(value))
    }

    /// Moves an instance's placement to `(x, y)`.
    pub fn set_position(&mut self, handle: Handle, x: f32, y: f32) -> bool {
        self.set_number(handle, Property::X, x) && self.set_number(handle, Property::Y, y)
    }

    /// Shows an instance where code has put it on the frames until the
    /// next tick, without the in-between motion: call it after a teleport.
    pub fn snap(&mut self, handle: Handle) -> bool {
        self.world.snap(handle)
    }

    /// Hands a placement property back to animation and the rest value.
    pub fn clear(&mut self, handle: Handle, prop: Property) -> bool {
        self.world.clear(handle, prop)
    }

    /// A placement property as game code last set it, else its rest value.
    /// Animation isn't sampled here; game code that drives a property
    /// should own it.
    pub fn get(&self, handle: Handle, prop: Property) -> Option<Value> {
        if let Some(v) = self.world.placement_override(handle, prop) {
            return Some(v);
        }
        Some(self.placement_node(handle)?.rest.get(prop))
    }

    /// A number placement property (see [`Cx::get`]).
    pub fn number(&self, handle: Handle, prop: Property) -> Option<f32> {
        match self.get(handle, prop)? {
            Value::Number(n) => Some(n),
            _ => None,
        }
    }

    /// Sets a property of the node named `node` inside an instance's
    /// composition (a shape, a group), over animation, until cleared.
    pub fn set_node(&mut self, handle: Handle, node: &str, prop: Property, value: Value) -> bool {
        match self.node_id(handle, node) {
            Some(id) => self.world.set_node(self.project, handle, id, prop, value),
            None => false,
        }
    }

    pub fn clear_node(&mut self, handle: Handle, node: &str, prop: Property) -> bool {
        match self.node_id(handle, node) {
            Some(id) => self.world.clear_node(handle, id, prop),
            None => false,
        }
    }

    /// Shows `text` on the text node named `node` inside an instance's
    /// composition, in place of its own string, until cleared.
    pub fn set_text(&mut self, handle: Handle, node: &str, text: &str) -> bool {
        match self.node_id(handle, node) {
            Some(id) => self.world.set_text(self.project, handle, id, text),
            None => false,
        }
    }

    /// Shows a text node's own string again.
    pub fn clear_text(&mut self, handle: Handle, node: &str) -> bool {
        match self.node_id(handle, node) {
            Some(id) => self.world.clear_text(handle, id),
            None => false,
        }
    }

    // Clips.

    /// Plays the clip named `clip` on an instance from its start.
    pub fn play(&mut self, handle: Handle, clip: &str) -> bool {
        match self.composition(handle).and_then(|c| c.animation_named(clip)) {
            Some(anim) => self.world.play(handle, anim),
            None => false,
        }
    }

    /// Fades an instance over to the clip named `clip` across `duration` of
    /// its own time.
    pub fn crossfade(&mut self, handle: Handle, clip: &str, duration: Time) -> bool {
        match self.composition(handle).and_then(|c| c.animation_named(clip)) {
            Some(anim) => self.world.crossfade(self.project, handle, anim, duration),
            None => false,
        }
    }

    // Clocks.

    /// Sets how fast an instance (and what runs on it) goes.
    pub fn set_rate(&mut self, handle: Handle, rate: Rate) -> bool {
        self.world.set_rate(handle, rate)
    }

    pub fn set_clock_rate(&mut self, clock: &str, rate: Rate) -> bool {
        self.project.clock_named(clock).is_some_and(|id| self.world.set_clock_rate(id, rate))
    }

    pub fn ramp_clock_rate(&mut self, clock: &str, to: Rate, over: Time) -> bool {
        self.project.clock_named(clock).is_some_and(|id| self.world.ramp_clock_rate(id, to, over))
    }

    pub fn pause_clock(&mut self, clock: &str) -> bool {
        self.project.clock_named(clock).is_some_and(|id| self.world.pause_clock(id))
    }

    pub fn resume_clock(&mut self, clock: &str) -> bool {
        self.project.clock_named(clock).is_some_and(|id| self.world.resume_clock(id))
    }

    /// Holds a clock still for `duration` of its parent's time.
    pub fn hit_stop(&mut self, clock: &str, duration: Time) -> bool {
        self.project.clock_named(clock).is_some_and(|id| self.world.hit_stop(id, duration))
    }

    // The camera (a first slice; M8 brings following and bounds).

    /// Points the view at `(x, y)`: that stage point is drawn at the
    /// stage's origin. Frames between ticks move there smoothly.
    pub fn set_camera(&mut self, x: f32, y: f32) {
        self.world.set_camera(crate::geom::Vec2::new(x, y));
    }

    /// Cuts the view to where it is now, with no motion between ticks.
    pub fn snap_camera(&mut self) {
        self.world.snap_camera();
    }

    /// Shakes the view up to `amplitude` stage pixels, fading out over
    /// `duration` of real time, so it runs through a hit-stop. A stronger
    /// shake already running wins.
    pub fn shake(&mut self, amplitude: f32, duration: Time) {
        self.world.shake(amplitude, duration, None);
    }

    /// Shakes the view on a named clock instead: it slows, pauses, and
    /// holds with it. False if there's no such clock.
    pub fn shake_on(&mut self, clock: &str, amplitude: f32, duration: Time) -> bool {
        self.project.clock_named(clock).is_some_and(|id| self.world.shake(amplitude, duration, Some(id)))
    }

    // Sound (ADR 0012).

    /// Plays the sound named `name` once, fire and forget. False if there's
    /// no such sound.
    pub fn play_sound(&mut self, name: &str) -> bool {
        self.project.sound_named(name).map(|id| self.world.play_sound(id)).is_some()
    }

    /// Starts the sound named `name` as music (it loops if the sound does),
    /// and gives its handle to keep. `None` if there's no such sound.
    pub fn play_music(&mut self, name: &str) -> Option<MusicId> {
        let id = self.project.sound_named(name)?;
        Some(self.world.play_music(id))
    }

    /// Fades music out over `fade` of real time (zero stops it at once).
    /// False if it's gone or already stopping.
    pub fn stop_music(&mut self, music: MusicId, fade: Time) -> bool {
        self.world.stop_music(music, fade)
    }

    /// Whether music is still playing (or fading out).
    pub fn music_playing(&self, music: MusicId) -> bool {
        self.world.music().contains_key(&music)
    }

    fn placement_node(&self, handle: Handle) -> Option<&'a Node> {
        let inst = self.world.get(handle)?;
        let parent = self.world.get(inst.parent?)?;
        let comp = self.project.compositions.get(&parent.comp)?;
        comp.nodes.get(&inst.node?)
    }

    fn collect_children(
        &self,
        comp: &Composition,
        inst: &crate::world::Instance,
        start: NodeId,
    ) -> Vec<Handle> {
        let mut out = Vec::new();
        let mut stack = vec![start];
        while let Some(id) = stack.pop() {
            let Some(node) = comp.nodes.get(&id) else { continue };
            if let Some(&child) = inst.children.get(&id)
                && self.world.get(child).is_some()
            {
                out.push(child);
            }
            stack.extend(node.children.iter().rev());
        }
        out
    }

    fn composition(&self, handle: Handle) -> Option<&'a Composition> {
        self.project.compositions.get(&self.world.get(handle)?.comp)
    }

    fn node_id(&self, handle: Handle, node: &str) -> Option<NodeId> {
        self.composition(handle)?.node_named(node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::CompId;
    use crate::node::{Instance, Node, NodeKind, TimeMode};
    use crate::project::{Composition, Project, Scene};

    #[test]
    fn children_queries_respect_dfs_z_order_groups_and_stale_handles() {
        let mut project = Project::blank();
        let root_comp = project.home();
        let child_comp = CompId::from_raw(100);
        let child_root = NodeId::from_raw(101);
        project.compositions.insert(child_comp, Composition::new(child_comp, "Tile", child_root));

        let [g_bg, g_fg, g_sub, n_a, n_b, n_c, n_d, n_shape] =
            [200, 201, 202, 203, 204, 205, 206, 207].map(NodeId::from_raw);
        let comp = project.compositions.get_mut(&root_comp).unwrap();
        let comp_root = comp.root;
        // Root children z-order: g_bg -> n_c -> g_fg
        // g_bg children: n_a -> g_sub (containing n_b) -> n_shape
        // g_fg children: n_d
        comp.nodes.get_mut(&comp_root).unwrap().children = vec![g_bg, n_c, g_fg];
        comp.nodes.insert(g_bg, Node::new("bg", NodeKind::Group).with_children(vec![n_a, g_sub, n_shape]));
        comp.nodes.insert(g_sub, Node::new("sub", NodeKind::Group).with_children(vec![n_b]));
        comp.nodes.insert(g_fg, Node::new("fg", NodeKind::Group).with_children(vec![n_d]));
        comp.nodes.insert(n_shape, Node::new("plain", NodeKind::Group)); // empty group, not an instance
        for (id, name, tags) in [
            (n_a, "tile_a", vec!["solid", "wall"]),
            (n_b, "tile_b", vec!["hazard"]),
            (n_c, "tile_c", vec![]),
            (n_d, "tile_d", vec!["goal"]),
        ] {
            let mut node = Node::new(
                name,
                NodeKind::Instance(Instance::new(child_comp, TimeMode::Free { animation: None })),
            );
            node.tags = tags.into_iter().map(String::from).collect();
            comp.nodes.insert(id, node);
        }
        // Replace n_shape with a non-group non-instance node? No, Text/Mask/Light is simpler:
        comp.nodes.get_mut(&n_shape).unwrap().kind = NodeKind::Mask;
        let scene_id = project.director.start;
        project.director.states.insert(scene_id, Scene::new("Main", root_comp));
        project.validate().unwrap();

        let mut world = World::start(&project);
        let root = world.root().unwrap();
        let [ha, hb, hc, hd] = [n_a, n_b, n_c, n_d].map(|id| world.child(root, id).unwrap());

        {
            let input = InputFrame::default();
            let cx = Cx::new(&project, &mut world, &input);

            assert_eq!(cx.children(root), vec![ha, hb, hc, hd]);
            assert_eq!(cx.children_in(root, "bg"), vec![ha, hb]);
            assert_eq!(cx.children_in(root, "sub"), vec![hb]);
            assert_eq!(cx.children_in(root, "fg"), vec![hd]);
            assert!(cx.children_in(root, "missing").is_empty());
            assert!(cx.children_in(root, "plain").is_empty(), "non-Group node returns empty");
            assert!(cx.children_in(root, "tile_a").is_empty(), "Instance node is not a Group");

            assert_eq!(cx.name(root), Some("stage"));
            assert_eq!(cx.composition_name(root), Some("Stage"));
            assert_eq!(cx.tags(root), &[] as &[String]);
            assert!(!cx.has_tag(root, "solid"));

            assert_eq!(cx.name(ha), Some("tile_a"));
            assert_eq!(cx.composition_name(ha), Some("Tile"));
            assert_eq!(cx.tags(ha), ["solid", "wall"]);
            assert!(cx.has_tag(ha, "solid"));
            assert!(cx.has_tag(ha, "wall"));
            assert!(!cx.has_tag(ha, "hazard"));

            assert_eq!(cx.name(hc), Some("tile_c"));
            assert_eq!(cx.tags(hc), &[] as &[String]);
        }

        // Despawning hb removes it from children/children_in and makes hb stale.
        assert!(world.despawn(hb));
        let input = InputFrame::default();
        let cx = Cx::new(&project, &mut world, &input);
        assert_eq!(cx.children(root), vec![ha, hc, hd]);
        assert_eq!(cx.children_in(root, "bg"), vec![ha]);
        assert!(cx.children(hb).is_empty());
        assert!(cx.children_in(hb, "bg").is_empty());
        assert_eq!(cx.name(hb), None);
        assert_eq!(cx.composition_name(hb), None);
        assert_eq!(cx.tags(hb), &[] as &[String]);
        assert!(!cx.has_tag(hb, "hazard"));
    }

    #[test]
    fn children_in_skips_non_group_nodes_with_same_name() {
        let mut project = Project::blank();
        let root_comp = project.home();
        let tile_comp = CompId::from_raw(100);
        let tile_root = NodeId::from_raw(101);
        project.compositions.insert(tile_comp, Composition::new(tile_comp, "Brick", tile_root));

        let [decoy_root_child, decoy_nested, bricks_group, brick_a, nested_group, brick_b] =
            [200, 201, 202, 203, 204, 205].map(NodeId::from_raw);
        let comp = project.compositions.get_mut(&root_comp).unwrap();
        let comp_root = comp.root;
        comp.nodes.get_mut(&comp_root).unwrap().children = vec![decoy_root_child, nested_group, bricks_group];
        // Non-Group nodes named "bricks" earlier in z-order must not shadow the Group.
        comp.nodes.insert(decoy_root_child, Node::new("bricks", NodeKind::Mask));
        comp.nodes.insert(decoy_nested, Node::new("bricks", NodeKind::Mask));
        comp.nodes.insert(
            nested_group,
            Node::new("container", NodeKind::Group).with_children(vec![decoy_nested, brick_b]),
        );
        comp.nodes.insert(bricks_group, Node::new("bricks", NodeKind::Group).with_children(vec![brick_a]));
        for (id, name) in [(brick_a, "brick_a"), (brick_b, "brick_b")] {
            comp.nodes.insert(
                id,
                Node::new(
                    name,
                    NodeKind::Instance(Instance::new(tile_comp, TimeMode::Free { animation: None })),
                ),
            );
        }
        let scene_id = project.director.start;
        project.director.states.insert(scene_id, Scene::new("Main", root_comp));
        project.validate().unwrap();

        let mut world = World::start(&project);
        let root = world.root().unwrap();
        let ha = world.child(root, brick_a).unwrap();
        let hb = world.child(root, brick_b).unwrap();
        let input = InputFrame::default();
        {
            let cx = Cx::new(&project, &mut world, &input);
            assert_eq!(cx.children_in(root, "bricks"), vec![ha]);
            assert_eq!(cx.children_in(root, "container"), vec![hb]);
        }

        // Also test DFS fallback skipping non-Group nodes when "bricks" is nested.
        let nested_bricks = NodeId::from_raw(206);
        let comp = project.compositions.get_mut(&root_comp).unwrap();
        comp.nodes.get_mut(&comp_root).unwrap().children = vec![decoy_root_child, nested_group];
        comp.nodes.remove(&bricks_group);
        comp.nodes.remove(&brick_a);
        comp.nodes.insert(nested_bricks, Node::new("bricks", NodeKind::Group).with_children(vec![brick_b]));
        comp.nodes.get_mut(&nested_group).unwrap().children = vec![decoy_nested, nested_bricks];
        project.validate().unwrap();

        let mut world = World::start(&project);
        let root = world.root().unwrap();
        let hb = world.child(root, brick_b).unwrap();
        let cx = Cx::new(&project, &mut world, &input);
        assert_eq!(cx.children_in(root, "bricks"), vec![hb]);
    }
}
