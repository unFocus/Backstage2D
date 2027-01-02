//! Copying nodes, putting the copies back, and changing the order nodes are
//! drawn in (EP-26), and grouping them (EP-27). Each edit is one command.

use crate::command::Command;
use crate::edit::{At, batch, remove_nodes};
use backstage_core::animation::{Property, Track, Value};
use backstage_core::editor;
use backstage_core::eval::clock::local_time;
use backstage_core::eval::local_matrix;
use backstage_core::eval::track::sample_track;
use backstage_core::geom::{Transform, Vec2};
use backstage_core::id::{AnimId, CompId, NodeId};
use backstage_core::node::{Node, NodeKind, Props, Repeat, TimeMode};
use backstage_core::project::{Composition, Project};
use backstage_core::time::Time;
use glam::{Affine2, Mat2};
use std::collections::{BTreeMap, BTreeSet, HashSet};

mod group;
mod make;

pub use group::{Cost, Regrouped, Spot, group_nodes, rearrange_nodes, ungroup_nodes};
pub use make::{MadeIds, make_composition};

/// Why nodes can't be copied, pasted, grouped, or moved in the order, as the status
/// line says it (which has room for about 40 letters).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArrangeError {
    #[error("Nothing is selected")]
    Nothing,
    #[error("Locked: unlock it in the timeline first")]
    Locked,
    #[error("That group is locked: unlock it first")]
    LockedGroup,
    #[error("That's gone")]
    Missing,
    #[error("Already in front")]
    InFront,
    #[error("Already at the back")]
    AtBack,
    #[error("{0} can't go inside itself")]
    InsideItself(String),
    #[error("A group has no size at the playhead")]
    Flat,
    #[error("No group is selected")]
    NoGroup,
    #[error("More than one animation plays here")]
    SeveralAnimations,
    #[error("Make this animation the default first")]
    NotDefault,
    #[error("Something it uses is gone: copy it again")]
    Gone,
}

/// Which way [`restack`] moves nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Restack {
    Forward,
    Backward,
    ToFront,
    ToBack,
}

/// Copied nodes, as they were then: later edits don't change them. They only
/// make sense in the project they're from, whose materials, assets, and
/// compositions they name.
#[derive(Debug, Clone, PartialEq)]
pub struct Clip {
    comp: CompId,
    /// In the order they're drawn. None is inside another.
    items: Vec<Item>,
}

impl Clip {
    /// How many nodes were copied, not counting what's inside them.
    pub fn count(&self) -> usize {
        self.items.len()
    }
}

/// One copied node, with what's inside it.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    /// The node, then those in it, each after its parent. They keep the IDs
    /// they had.
    nodes: Vec<Copied>,
    /// The group it was in, and that group's place on the stage.
    parent: NodeId,
    parent_world: Affine2,
    /// The nodes under it in that group, from the bottom.
    under: Vec<NodeId>,
    tracks: Vec<(AnimId, Track)>,
}

#[derive(Debug, Clone, PartialEq)]
struct Copied {
    id: NodeId,
    node: Node,
    pose: Pose,
}

/// How a node looked at the playhead, animations included.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Pose {
    props: Props,
    time_offset: Option<Time>,
}

/// New nodes from a [`Clip`], and the command that adds them.
#[derive(Debug, Clone, PartialEq)]
pub struct Placed {
    pub command: Command,
    /// In the order they're drawn, without what's inside them.
    pub nodes: Vec<NodeId>,
}

/// Copies `nodes` as they are at playhead `at`. One inside another is copied
/// with it.
pub fn copy_nodes(project: &Project, comp: CompId, at: &At, nodes: &[NodeId]) -> Result<Clip, ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Nothing)?;
    let picked: Vec<Place> = tops(c, |id| nodes.contains(&id));
    if picked.is_empty() {
        return Err(ArrangeError::Nothing);
    }
    let poses = Poses::new(c, at);
    let mut tracks_of: BTreeMap<NodeId, Vec<(AnimId, &Track)>> = BTreeMap::new();
    for (&anim, a) in &c.animations {
        for track in &a.tracks {
            tracks_of.entry(track.node).or_default().push((anim, track));
        }
    }
    let item = |place: &Place| {
        let mut copied = Vec::new();
        let mut stack = vec![place.id];
        while let Some(id) = stack.pop() {
            let Some(node) = c.nodes.get(&id) else { continue };
            copied.push(Copied { id, node: node.clone(), pose: poses.pose(id) });
            stack.extend(node.children.iter().rev());
        }
        let tracks = copied
            .iter()
            .flat_map(|n| tracks_of.get(&n.id).into_iter().flatten())
            .map(|&(anim, t)| (anim, t.clone()))
            .collect();
        let siblings = &c.nodes[&place.parent].children;
        let under = siblings.iter().copied().take_while(|&n| n != place.id).collect();
        Item { nodes: copied, parent: place.parent, parent_world: poses.world(place.parent), under, tracks }
    };
    Ok(Clip { comp, items: picked.iter().map(item).collect() })
}

/// Copies `nodes` and removes them, except locked ones, which are neither
/// copied nor removed.
pub fn cut_nodes(
    project: &Project,
    comp: CompId,
    at: &At,
    nodes: &[NodeId],
) -> Result<(Clip, Command), ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Nothing)?;
    let unlocked = unlocked(c, nodes)?;
    let clip = copy_nodes(project, comp, at, &unlocked)?;
    let command = remove_nodes(project, comp, &unlocked).ok_or(ArrangeError::Nothing)?;
    Ok((clip, command))
}

/// Adds the nodes of `clip` to `comp`: above node `above`, in its group, or
/// on top of everything. They go where they were on the stage, moved by
/// `offset` stage units, and unlocked. A locked group takes no new nodes:
/// they go above it.
///
/// Back in the group they came from, they keep their keys, moved along.
/// In another group their own transform's keys go, since those were measured
/// in the old one, and in another composition all keys go; they then keep the
/// pose they were copied in.
pub fn paste_nodes(
    project: &Project,
    comp: CompId,
    at: &At,
    clip: &Clip,
    above: Option<NodeId>,
    offset: Vec2,
    new_id: &mut dyn FnMut() -> NodeId,
) -> Result<Placed, ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Gone)?;
    let parents = parents(c);
    let landing = above
        .and_then(|id| Landing::unlocked(c, &parents, *parents.get(&id)?, Some(id)))
        .unwrap_or_else(|| Landing::on_top(c));
    place(project, comp, at, clip, |_| landing, offset, new_id)
}

/// Puts the nodes of `clip`, which was cut, back where they were cut from:
/// each in its group, above what was under it. On top of everything if that
/// group is gone, or in another composition.
pub fn put_back_nodes(
    project: &Project,
    comp: CompId,
    at: &At,
    clip: &Clip,
    new_id: &mut dyn FnMut() -> NodeId,
) -> Result<Placed, ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Gone)?;
    let parents = parents(c);
    let landing = |item: &Item| {
        let group = c.nodes.get(&item.parent).filter(|_| clip.comp == comp)?;
        let here: HashSet<NodeId> = group.children.iter().copied().collect();
        let above = item.under.iter().rev().copied().find(|n| here.contains(n));
        Landing::unlocked(c, &parents, item.parent, above)
    };
    let landing = |item: &Item| landing(item).unwrap_or_else(|| Landing::on_top(c));
    place(project, comp, at, clip, landing, Vec2::ZERO, new_id)
}

/// Copies `nodes`, moved by `offset` stage units, above the topmost of them
/// in each group, so that copies of overlapping nodes stay together.
pub fn duplicate_nodes(
    project: &Project,
    comp: CompId,
    at: &At,
    nodes: &[NodeId],
    offset: Vec2,
    new_id: &mut dyn FnMut() -> NodeId,
) -> Result<Placed, ArrangeError> {
    let clip = copy_nodes(project, comp, at, nodes)?;
    let c = &project.compositions[&comp];
    let parents = parents(c);
    // Later ones are higher.
    let topmost: BTreeMap<NodeId, NodeId> = clip.items.iter().map(|i| (i.parent, i.nodes[0].id)).collect();
    let landings: BTreeMap<NodeId, Landing> = topmost
        .into_iter()
        .filter_map(|(parent, top)| Some((parent, Landing::unlocked(c, &parents, parent, Some(top))?)))
        .collect();
    place(project, comp, at, &clip, |item| landings[&item.parent], offset, new_id)
}

/// Moves `nodes` among the others in their groups. Several keep their order,
/// and locked ones stay.
pub fn restack(
    project: &Project,
    comp: CompId,
    nodes: &[NodeId],
    how: Restack,
) -> Result<Command, ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Nothing)?;
    let nodes = unlocked(c, nodes)?;
    let mut groups: BTreeMap<NodeId, HashSet<NodeId>> = BTreeMap::new();
    for place in tops(c, |id| nodes.contains(&id)) {
        groups.entry(place.parent).or_default().insert(place.id);
    }
    let up = matches!(how, Restack::Forward | Restack::ToFront);
    let mut commands = Vec::new();
    for (parent, picked) in groups {
        // Worked out from the end they move towards, for either way.
        let mut now = c.nodes[&parent].children.clone();
        if up {
            now.reverse();
        }
        let mut wanted = now.clone();
        match how {
            Restack::Forward | Restack::Backward => {
                for i in 1..wanted.len() {
                    if picked.contains(&wanted[i]) && !picked.contains(&wanted[i - 1]) {
                        wanted.swap(i - 1, i);
                    }
                }
            }
            // Stable, so each part keeps its order.
            Restack::ToFront | Restack::ToBack => wanted.sort_by_key(|id| !picked.contains(id)),
        }
        for (i, &node) in wanted.iter().enumerate() {
            if now[i] != node {
                now.retain(|&n| n != node);
                now.insert(i, node);
                let index = if up { now.len() - 1 - i } else { i };
                commands.push(Command::MoveNode { comp, node, parent, index });
            }
        }
    }
    batch(commands).ok_or(if up { ArrangeError::InFront } else { ArrangeError::AtBack })
}

/// What Select All selects: the nodes directly in `comp` that can be seen at
/// playhead `at` and aren't locked, in the order they're drawn.
pub fn selectable_nodes(project: &Project, comp: CompId, at: &At) -> Vec<NodeId> {
    let Some(c) = project.compositions.get(&comp) else { return Vec::new() };
    let flags = editor::effective(c);
    let poses = Poses::new(c, at);
    let selectable =
        |id: &NodeId| flags.get(id).is_some_and(|f| !f.locked && !f.hidden) && poses.pose(*id).props.visible;
    c.nodes
        .get(&c.root)
        .map_or_else(Vec::new, |root| root.children.iter().copied().filter(selectable).collect())
}

/// Where new nodes go: in `parent`, above its child `above`, or at the
/// bottom without one.
#[derive(Debug, Clone, Copy)]
struct Landing {
    parent: NodeId,
    above: Option<NodeId>,
}

impl Landing {
    fn on_top(c: &Composition) -> Self {
        Self { parent: c.root, above: c.nodes[&c.root].children.last().copied() }
    }

    /// In `parent` above `above`, or if that's in a locked group, above the
    /// outermost one. `None` if `parent` isn't in the composition.
    fn unlocked(
        c: &Composition,
        parents: &BTreeMap<NodeId, NodeId>,
        parent: NodeId,
        above: Option<NodeId>,
    ) -> Option<Self> {
        c.nodes.get(&parent)?;
        let mut landing = Self { parent, above };
        let mut group = parent;
        while let Some(&parent) = parents.get(&group) {
            if c.nodes[&group].editor.locked {
                landing = Self { parent, above: Some(group) };
            }
            group = parent;
        }
        Some(landing)
    }
}

fn place(
    project: &Project,
    comp: CompId,
    at: &At,
    clip: &Clip,
    landing: impl Fn(&Item) -> Landing,
    offset: Vec2,
    new_id: &mut dyn FnMut() -> NodeId,
) -> Result<Placed, ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Gone)?;
    let mut taken: HashSet<String> = c.nodes.values().map(|n| n.name.clone()).collect();
    // The groups added to, as they fill up, and the last node put above each
    // place, which the next goes above.
    let mut groups: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    let mut last: BTreeMap<(NodeId, Option<NodeId>), NodeId> = BTreeMap::new();
    let mut track_counts: BTreeMap<AnimId, usize> =
        c.animations.iter().map(|(&id, a)| (id, a.tracks.len())).collect();
    let poses = Poses::new(c, at);
    let (mut commands, mut tracks, mut placed) = (Vec::new(), Vec::new(), Vec::new());
    let mut inside: BTreeMap<CompId, bool> = BTreeMap::new();
    for item in &clip.items {
        for copied in &item.nodes {
            if let NodeKind::Instance(i) = &copied.node.kind
                && *inside.entry(i.comp).or_insert_with(|| shows(project, i.comp, comp))
            {
                return Err(ArrangeError::InsideItself(copied.node.name.clone()));
            }
        }
        let Landing { parent, above } = landing(item);
        let same_comp = clip.comp == comp;
        let same_group = same_comp && item.parent == parent;
        let into_parent = poses.world(parent);
        if into_parent.matrix2.determinant().abs() < 1e-12 {
            return Err(ArrangeError::Flat);
        }
        let shift = into_parent.matrix2.inverse() * offset;

        let ids: BTreeMap<NodeId, NodeId> = item.nodes.iter().map(|n| (n.id, new_id())).collect();
        let children = groups.entry(parent).or_insert_with(|| c.nodes[&parent].children.clone());
        let below = last.get(&(parent, above)).copied().or(above);
        let index = below.and_then(|b| children.iter().position(|&n| n == b)).map_or(0, |i| i + 1);
        let top = ids[&item.nodes[0].id];
        children.insert(index, top);
        last.insert((parent, above), top);
        placed.push(top);

        let mut places = BTreeMap::from([(item.nodes[0].id, (parent, index))]);
        for (i, copied) in item.nodes.iter().enumerate() {
            let mut node = copied.node.clone();
            for (index, child) in std::mem::take(&mut node.children).into_iter().enumerate() {
                places.insert(child, (ids[&copied.id], index));
            }
            if !same_comp {
                node.rest = copied.pose.props;
                if let NodeKind::Instance(instance) = &mut node.kind
                    && let TimeMode::Synced { offset, .. } = &mut instance.time
                {
                    *offset = copied.pose.time_offset.unwrap_or(*offset);
                }
            }
            if i == 0 {
                node.name = copy_name(&taken, &node.name);
                taken.insert(node.name.clone());
                node.editor.locked = false;
                if same_group {
                    node.rest.transform.position += shift;
                } else {
                    let to_group =
                        into_parent.inverse() * Affine2::from_translation(offset) * item.parent_world;
                    node.rest.transform = regrouped(&copied.pose.props.transform, to_group);
                }
            }
            let (parent, index) = places[&copied.id];
            commands.push(Command::AddNode {
                comp,
                parent,
                index,
                id: ids[&copied.id],
                node: Box::new(node),
            });
        }
        for (anim, track) in item.tracks.iter().filter(|_| same_comp) {
            let own = track.node == item.nodes[0].id;
            if own && !same_group && is_transform(track.property) {
                continue;
            }
            let Some(count) = track_counts.get_mut(anim) else { continue };
            let mut track = Track { node: ids[&track.node], ..track.clone() };
            let by = match track.property {
                Property::X if own => shift.x,
                Property::Y if own => shift.y,
                _ => 0.0,
            };
            for key in &mut track.keys {
                if let Value::Number(v) = &mut key.value {
                    *v += by;
                }
            }
            tracks.push(Command::InsertTrack { comp, anim: *anim, index: *count, track });
            *count += 1;
        }
    }
    commands.append(&mut tracks);
    let command = batch(commands).ok_or(ArrangeError::Nothing)?;
    // What the nodes name may have been removed since they were copied, or an
    // animation made shorter than their keys.
    command.apply(&mut project.clone()).map_err(|_| ArrangeError::Gone)?;
    Ok(Placed { command, nodes: placed })
}

/// `transform`, measured in another group: `to_group` takes the old group's
/// coordinates to the new one's. The pivot stays the same point of the node.
fn regrouped(t: &Transform, to_group: Affine2) -> Transform {
    let position = to_group.transform_point2(t.position);
    let whole = to_group.matrix2 * local_matrix(t).matrix2;
    // A group only moved leaves the node's numbers as they were typed; one
    // scaled to nothing has no other numbers to find.
    if only_moves(to_group) || whole.determinant().abs() < 1e-12 {
        return Transform { position, ..*t };
    }
    // Rotation, then skew along x, then scale. A flip along x stays one.
    let flip = 1f32.copysign(t.scale.x);
    let across = whole.x_axis * flip;
    let angle = across.y.atan2(across.x);
    let down = Mat2::from_angle(-angle) * whole.y_axis;
    let skew = (down.x / down.y).atan().to_degrees();
    Transform {
        position,
        rotation: angle.to_degrees(),
        scale: Vec2::new(across.length() * flip, down.y),
        skew: Vec2::new(if skew.abs() < 1e-3 { 0.0 } else { skew }, 0.0),
        pivot: t.pivot,
    }
}

/// Whether `m` neither turns, scales, nor skews.
fn only_moves(m: Affine2) -> bool {
    m.matrix2.abs_diff_eq(Mat2::IDENTITY, 1e-6)
}

fn is_transform(property: Property) -> bool {
    use Property::*;
    matches!(property, X | Y | Rotation | ScaleX | ScaleY | SkewX | SkewY | PivotX | PivotY)
}

/// The name a copy of `name` gets: the same if it's free, else "Eyes 2",
/// "Eyes 3", …, counting on from a number it has.
pub(crate) fn copy_name(taken: &HashSet<String>, name: &str) -> String {
    if !taken.contains(name) {
        return name.to_owned();
    }
    let numbered = name.rsplit_once(' ').and_then(|(base, n)| Some((base, n.parse::<u32>().ok()?)));
    let (base, n) = numbered.filter(|(base, _)| !base.is_empty()).unwrap_or((name, 1));
    (u64::from(n) + 1..)
        .map(|n| format!("{base} {n}"))
        .find(|name| !taken.contains(name))
        .expect("some name is free")
}

/// Whether composition `shown` is `comp`, or has it somewhere inside.
pub fn shows(project: &Project, shown: CompId, comp: CompId) -> bool {
    let mut seen = BTreeSet::new();
    let mut stack = vec![shown];
    while let Some(id) = stack.pop() {
        if id == comp {
            return true;
        }
        if seen.insert(id)
            && let Some(c) = project.compositions.get(&id)
        {
            stack.extend(c.nodes.values().filter_map(|n| match &n.kind {
                NodeKind::Instance(i) => Some(i.comp),
                _ => None,
            }));
        }
    }
    false
}

struct Place {
    id: NodeId,
    parent: NodeId,
}

/// The nodes `wanted` picks, less the root and those inside another picked
/// one, in the order they're drawn.
fn tops(c: &Composition, wanted: impl Fn(NodeId) -> bool) -> Vec<Place> {
    let mut out = Vec::new();
    let mut stack = vec![(c.root, None)];
    while let Some((id, parent)) = stack.pop() {
        match parent {
            Some(parent) if wanted(id) => out.push(Place { id, parent }),
            _ => {
                let children = c.nodes.get(&id).map_or(&[][..], |n| &n.children);
                stack.extend(children.iter().rev().map(|&child| (child, Some(id))));
            }
        }
    }
    out
}

/// Those of `nodes` that aren't locked, by themselves or by a group.
fn unlocked(c: &Composition, nodes: &[NodeId]) -> Result<Vec<NodeId>, ArrangeError> {
    let flags = editor::effective(c);
    let there: Vec<NodeId> =
        nodes.iter().copied().filter(|id| *id != c.root && flags.contains_key(id)).collect();
    if there.is_empty() {
        return Err(ArrangeError::Nothing);
    }
    let unlocked: Vec<NodeId> = there.into_iter().filter(|id| !flags[id].locked).collect();
    if unlocked.is_empty() { Err(ArrangeError::Locked) } else { Ok(unlocked) }
}

fn parents(c: &Composition) -> BTreeMap<NodeId, NodeId> {
    c.nodes.iter().flat_map(|(&id, n)| n.children.iter().map(move |&child| (child, id))).collect()
}

/// A composition's nodes at a playhead. Not from `evaluate`, which leaves out
/// what's inside an invisible node.
struct Poses<'c> {
    c: &'c Composition,
    parents: BTreeMap<NodeId, NodeId>,
    /// What the animation shown gives each node it moves.
    values: BTreeMap<NodeId, Vec<(Property, Value)>>,
}

impl<'c> Poses<'c> {
    fn new(c: &'c Composition, at: &At) -> Self {
        let mut values: BTreeMap<NodeId, Vec<(Property, Value)>> = BTreeMap::new();
        if let Some((_, anim)) = at.animation(c) {
            let local = local_time(anim, at.clock, Repeat::Natural);
            for track in &anim.tracks {
                if let Some(value) = sample_track(track, local) {
                    values.entry(track.node).or_default().push((track.property, value));
                }
            }
        }
        Self { c, parents: parents(c), values }
    }

    fn pose(&self, node: NodeId) -> Pose {
        let mut pose = Pose { props: self.c.nodes[&node].rest, time_offset: None };
        for &(property, value) in self.values.get(&node).into_iter().flatten() {
            match value {
                Value::Time(t) if property == Property::TimeOffset => pose.time_offset = Some(t),
                value => pose.props.set(property, value),
            }
        }
        pose
    }

    /// `node`'s coordinates to the stage's.
    fn world(&self, node: NodeId) -> Affine2 {
        let local = |node| local_matrix(&self.pose(node).props.transform);
        let mut world = local(node);
        let mut node = node;
        while let Some(&parent) = self.parents.get(&node) {
            world = local(parent) * world;
            node = parent;
        }
        world
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::animation::{Ease, Key};
    use backstage_core::eval::evaluate_from;
    use backstage_core::node::Instance;
    use backstage_core::sample::{self, ids::*};

    pub(super) const GROUP: NodeId = NodeId::from_raw(0x00aa_0001);
    const TEN: Vec2 = Vec2::splat(10.0);

    pub(super) fn at(secs: i64) -> At {
        At { anim: None, clock: Time::from_secs(secs) }
    }

    fn ids() -> impl FnMut() -> NodeId {
        let mut next = 0x00bb_0000;
        move || {
            next += 1;
            NodeId::from_raw(next)
        }
    }

    /// Applies `command` and checks that undoing it restores the project.
    pub(super) fn applied(project: &Project, command: &Command) -> Project {
        let mut edited = project.clone();
        let inverse = command.apply(&mut edited).unwrap();
        edited.validate().unwrap();
        let mut undone = edited.clone();
        inverse.apply(&mut undone).unwrap();
        assert_eq!(&undone, project, "undo restores it");
        edited
    }

    pub(super) fn node_mut(p: &mut Project, node: NodeId) -> &mut Node {
        p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&node).unwrap()
    }

    pub(super) fn node(p: &Project, comp: CompId, node: NodeId) -> &Node {
        &p.compositions[&comp].nodes[&node]
    }

    pub(super) fn children(p: &Project, parent: NodeId) -> &[NodeId] {
        &node(p, STAGE, parent).children
    }

    pub(super) fn track(p: &Project, node: NodeId, property: Property) -> Option<&Track> {
        p.compositions[&STAGE].animations.values().find_map(|a| a.track(node, property))
    }

    pub(super) fn world_of(p: &Project, comp: CompId, at: &At, node: NodeId) -> Affine2 {
        evaluate_from(p, &at.state(comp), comp, at.clock).nodes[&node].world
    }

    /// The sample with the eyes and the synced ball in a turned, scaled, and
    /// flipped group on top.
    pub(super) fn grouped() -> Project {
        let mut p = sample::bounce();
        let mut group = Node::new("group", NodeKind::Group).with_children(vec![EYES, SYNCED_BALL]);
        group.rest.transform = Transform {
            position: Vec2::new(50.0, 20.0),
            rotation: 30.0,
            scale: Vec2::new(-2.0, 2.0),
            ..Default::default()
        };
        p.compositions.get_mut(&STAGE).unwrap().nodes.insert(GROUP, group);
        node_mut(&mut p, STAGE_ROOT).children = vec![GROUND, FREE_BALL, GROUP];
        p.validate().unwrap();
        p
    }

    /// The sample with 2,000 more shapes, and all there is to select.
    pub(super) fn crowd() -> (Project, Vec<NodeId>) {
        let mut p = sample::bounce();
        let c = p.compositions.get_mut(&STAGE).unwrap();
        for i in 0..2000 {
            let id = NodeId::from_raw(0x00cc_0000 + i);
            c.nodes.insert(id, Node::new(format!("n{i}"), c.nodes[&GROUND].kind.clone()));
            c.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(id);
        }
        let all = selectable_nodes(&p, STAGE, &at(0));
        (p, all)
    }

    fn with_title(mut p: Project) -> Project {
        p.compositions.insert(TITLE, sample::scenes().compositions[&TITLE].clone());
        p
    }

    #[test]
    fn a_duplicate_goes_just_above_and_keeps_its_keys_moved_along() {
        let p = sample::bounce();
        // The eyes are under both balls; the synced ball's X is animated.
        let made = duplicate_nodes(&p, STAGE, &at(1), &[EYES], TEN, &mut ids()).unwrap();
        let edited = applied(&p, &made.command);
        assert_eq!(children(&edited, STAGE_ROOT), [GROUND, EYES, made.nodes[0], FREE_BALL, SYNCED_BALL]);
        let copy = node(&edited, STAGE, made.nodes[0]);
        assert_eq!((copy.name.as_str(), copy.rest.transform.position), ("eyes 2", Vec2::new(285.0, 100.0)));

        let made = duplicate_nodes(&p, STAGE, &at(1), &[SYNCED_BALL], TEN, &mut ids()).unwrap();
        let edited = applied(&p, &made.command);
        for t in 0..8 {
            let [was, is] = [SYNCED_BALL, made.nodes[0]].map(|n| world_of(&edited, STAGE, &at(t), n));
            assert!((is.translation - was.translation - TEN).length() < 1e-3, "at {t} s");
        }
        let keys = |n| track(&edited, n, Property::X).unwrap().keys.clone();
        for (was, is) in keys(SYNCED_BALL).iter().zip(keys(made.nodes[0])) {
            assert_eq!((is.at, is.ease), (was.at, was.ease));
        }
    }

    #[test]
    fn duplicates_of_several_stay_together_and_keep_their_order() {
        let p = sample::bounce();
        let picked = [FREE_BALL, GROUND, EYES];
        let made = duplicate_nodes(&p, STAGE, &at(0), &picked, TEN, &mut ids()).unwrap();
        let edited = applied(&p, &made.command);
        let [ground, eyes, ball] = made.nodes[..] else { panic!("{:?}", made.nodes) };
        assert_eq!(children(&edited, STAGE_ROOT), [GROUND, EYES, FREE_BALL, ground, eyes, ball, SYNCED_BALL]);
        let place = |n| node(&edited, STAGE, n).rest.transform.position;
        assert_eq!(place(ball) - place(eyes), place(FREE_BALL) - place(EYES), "the same gap");
    }

    #[test]
    fn a_duplicate_in_a_turned_group_moves_by_stage_units() {
        let p = grouped();
        for picked in [EYES, SYNCED_BALL] {
            let made = duplicate_nodes(&p, STAGE, &at(1), &[picked], TEN, &mut ids()).unwrap();
            let edited = applied(&p, &made.command);
            let [was, is] = [picked, made.nodes[0]].map(|n| world_of(&edited, STAGE, &at(1), n));
            let expected = Affine2::from_translation(TEN) * was;
            assert!(is.abs_diff_eq(expected, 1e-3), "{is:?} is not {expected:?}");
        }
    }

    #[test]
    fn a_group_is_copied_once_with_whats_in_it() {
        let p = grouped();
        let made = duplicate_nodes(&p, STAGE, &at(0), &[EYES, GROUP], TEN, &mut ids()).unwrap();
        let edited = applied(&p, &made.command);
        assert_eq!(edited.compositions[&STAGE].nodes.len(), p.compositions[&STAGE].nodes.len() + 3);
        assert_eq!(made.nodes.len(), 1);
        let [eyes, ball] = children(&edited, made.nodes[0])[..] else { panic!("two children") };
        assert_eq!(node(&edited, STAGE, eyes), node(&p, STAGE, EYES), "inside, nothing changes");
        assert_eq!(
            track(&edited, ball, Property::X).unwrap().keys,
            track(&p, SYNCED_BALL, Property::X).unwrap().keys,
        );
    }

    #[test]
    fn pasting_in_another_group_keeps_the_place_and_drops_the_nodes_own_transform_keys() {
        let mut p = grouped();
        let blink = Track {
            node: SYNCED_BALL,
            property: Property::Opacity,
            keys: vec![Key::new(Time::ZERO, Value::Number(0.5), Ease::Linear)],
        };
        p.compositions.get_mut(&STAGE).unwrap().animations.values_mut().next().unwrap().tracks.push(blink);
        // Out of the group, and into it.
        for (picked, above, parent) in [(SYNCED_BALL, GROUND, STAGE_ROOT), (FREE_BALL, EYES, GROUP)] {
            let clip = copy_nodes(&p, STAGE, &at(1), &[picked]).unwrap();
            let made = paste_nodes(&p, STAGE, &at(1), &clip, Some(above), TEN, &mut ids()).unwrap();
            let edited = applied(&p, &made.command);
            let siblings = children(&edited, parent);
            let below = siblings.iter().position(|&n| n == made.nodes[0]).unwrap() - 1;
            assert_eq!(siblings[below], above);
            let expected = Affine2::from_translation(TEN) * world_of(&p, STAGE, &at(1), picked);
            let is = world_of(&edited, STAGE, &at(1), made.nodes[0]);
            assert!(is.abs_diff_eq(expected, 1e-3), "{is:?} is not {expected:?}");
            assert_eq!(track(&edited, made.nodes[0], Property::X), None);
            assert_eq!(track(&edited, made.nodes[0], Property::Opacity).is_some(), picked == SYNCED_BALL);
        }
    }

    #[test]
    fn regrouping_finds_the_same_place_in_other_numbers() {
        let t = Transform {
            position: Vec2::new(3.0, 4.0),
            rotation: 20.0,
            scale: Vec2::new(-2.0, 0.5),
            skew: Vec2::new(10.0, 5.0),
            pivot: Vec2::new(7.0, -2.0),
        };
        let turned = Affine2::from_scale_angle_translation(Vec2::new(2.0, -3.0), 1.0, TEN);
        let there = regrouped(&t, turned);
        assert!(local_matrix(&there).abs_diff_eq(turned * local_matrix(&t), 1e-3), "{there:?}");
        assert_eq!(there.pivot, t.pivot);
        let moved = regrouped(&t, Affine2::from_translation(TEN));
        assert_eq!(moved, Transform { position: Vec2::new(13.0, 14.0), ..t }, "the numbers stay");
    }

    #[test]
    fn pasting_in_another_composition_keeps_the_pose_and_no_keys() {
        let mut p = with_title(sample::bounce());
        let offset = Track {
            node: SYNCED_BALL,
            property: Property::TimeOffset,
            keys: vec![Key::new(Time::ZERO, Value::Time(Time::from_secs(3)), Ease::Linear)],
        };
        p.compositions.get_mut(&STAGE).unwrap().animations.values_mut().next().unwrap().tracks.push(offset);
        let clip = copy_nodes(&p, STAGE, &at(1), &[SYNCED_BALL]).unwrap();
        let made = paste_nodes(&p, TITLE, &at(0), &clip, None, Vec2::ZERO, &mut ids()).unwrap();
        let edited = applied(&p, &made.command);
        let copy = node(&edited, TITLE, made.nodes[0]);
        assert_eq!(copy.name, "synced ball", "free there");
        assert_eq!(edited.compositions[&TITLE].animations, p.compositions[&TITLE].animations);
        assert_eq!(world_of(&edited, TITLE, &at(0), made.nodes[0]), world_of(&p, STAGE, &at(1), SYNCED_BALL),);
        let NodeKind::Instance(Instance { time: TimeMode::Synced { offset, .. }, .. }) = copy.kind else {
            panic!("still synced")
        };
        assert_eq!(offset, Time::from_secs(3));
    }

    #[test]
    fn a_composition_cant_go_inside_itself() {
        let p = sample::bounce();
        let clip = copy_nodes(&p, STAGE, &at(0), &[FREE_BALL]).unwrap();
        let into = |comp| paste_nodes(&p, comp, &at(0), &clip, None, TEN, &mut ids());
        assert_eq!(into(BALL), Err(ArrangeError::InsideItself("free ball".into())));
        assert!(into(STAGE).is_ok());
        assert!(shows(&p, STAGE, BALL) && !shows(&p, BALL, STAGE));
    }

    #[test]
    fn a_cut_pasted_back_is_as_it_was() {
        let mut p = grouped();
        node_mut(&mut p, FREE_BALL).editor.locked = true;
        let (clip, cut) = cut_nodes(&p, STAGE, &at(1), &[FREE_BALL, SYNCED_BALL]).unwrap();
        assert_eq!(clip.count(), 1, "not the locked one");
        let without = applied(&p, &cut);
        assert_eq!(children(&without, GROUP), [EYES]);
        assert!(children(&without, STAGE_ROOT).contains(&FREE_BALL));
        let made = paste_nodes(&without, STAGE, &at(1), &clip, Some(EYES), Vec2::ZERO, &mut ids()).unwrap();
        let back = applied(&without, &made.command);
        assert_eq!(node(&back, STAGE, made.nodes[0]), node(&p, STAGE, SYNCED_BALL), "its name too");
        assert_eq!(
            track(&back, made.nodes[0], Property::X).unwrap().keys,
            track(&p, SYNCED_BALL, Property::X).unwrap().keys,
        );
        assert_eq!(cut_nodes(&p, STAGE, &at(1), &[FREE_BALL]), Err(ArrangeError::Locked));
        assert_eq!(cut_nodes(&p, STAGE, &at(1), &[STAGE_ROOT]), Err(ArrangeError::Nothing));
    }

    #[test]
    fn a_cut_goes_back_in_its_group_and_order_with_nothing_selected() {
        let p = grouped();
        // The lowest in one group, and all of another.
        let picked = [GROUND, EYES, SYNCED_BALL];
        let (clip, cut) = cut_nodes(&p, STAGE, &at(1), &picked).unwrap();
        let without = applied(&p, &cut);
        let made = put_back_nodes(&without, STAGE, &at(1), &clip, &mut ids()).unwrap();
        let back = applied(&without, &made.command);
        let [ground, eyes, ball] = made.nodes[..] else { panic!("{:?}", made.nodes) };
        assert_eq!(children(&back, STAGE_ROOT), [ground, FREE_BALL, GROUP]);
        assert_eq!(children(&back, GROUP), [eyes, ball]);
        for (was, is) in picked.into_iter().zip([ground, eyes, ball]) {
            assert_eq!(node(&back, STAGE, is), node(&p, STAGE, was));
        }
        assert!(track(&back, ball, Property::X).is_some());

        let without = applied(&without, &Command::RemoveNode { comp: STAGE, node: GROUP });
        let made = put_back_nodes(&without, STAGE, &at(1), &clip, &mut ids()).unwrap();
        let back = applied(&without, &made.command);
        assert_eq!(children(&back, STAGE_ROOT).last(), Some(&made.nodes[2]), "its group is gone");
    }

    #[test]
    fn copies_of_locked_nodes_are_unlocked_and_out_of_locked_groups() {
        let mut p = grouped();
        node_mut(&mut p, EYES).editor.locked = true;
        let made = duplicate_nodes(&p, STAGE, &at(0), &[EYES], TEN, &mut ids()).unwrap();
        let edited = applied(&p, &made.command);
        assert_eq!(children(&edited, GROUP), [EYES, made.nodes[0], SYNCED_BALL]);
        assert!(!node(&edited, STAGE, made.nodes[0]).editor.locked);

        node_mut(&mut p, GROUP).editor.locked = true;
        let made = duplicate_nodes(&p, STAGE, &at(0), &[EYES], TEN, &mut ids()).unwrap();
        let edited = applied(&p, &made.command);
        assert_eq!(children(&edited, STAGE_ROOT), [GROUND, FREE_BALL, GROUP, made.nodes[0]]);
        assert!(!editor::effective(&edited.compositions[&STAGE])[&made.nodes[0]].locked);
        let expected = Affine2::from_translation(TEN) * world_of(&p, STAGE, &at(0), EYES);
        assert!(world_of(&edited, STAGE, &at(0), made.nodes[0]).abs_diff_eq(expected, 1e-3));
    }

    #[test]
    fn a_clip_outlives_its_nodes_but_not_what_they_use() {
        let p = sample::bounce();
        let clip = copy_nodes(&p, STAGE, &at(0), &[EYES]).unwrap();
        let mut gone = applied(&p, &Command::RemoveNode { comp: STAGE, node: EYES });
        let paste = |p: &Project, above| paste_nodes(p, STAGE, &at(0), &clip, above, TEN, &mut ids());
        let made = paste(&gone, Some(EYES)).unwrap();
        assert_eq!(
            children(&applied(&gone, &made.command), STAGE_ROOT).last(),
            Some(&made.nodes[0]),
            "on top"
        );
        gone.compositions.retain(|_, c| c.name != p.compositions[&BLINKER].name);
        assert_eq!(paste(&gone, None), Err(ArrangeError::Gone));
    }

    #[test]
    fn nothing_goes_in_a_group_scaled_to_nothing() {
        let mut p = grouped();
        node_mut(&mut p, GROUP).rest.transform.scale = Vec2::ZERO;
        let clip = copy_nodes(&p, STAGE, &at(0), &[GROUND]).unwrap();
        let made = paste_nodes(&p, STAGE, &at(0), &clip, Some(EYES), TEN, &mut ids());
        assert_eq!(made, Err(ArrangeError::Flat));
    }

    #[test]
    fn whats_inside_an_invisible_node_is_copied_too() {
        let mut p = with_title(grouped());
        node_mut(&mut p, GROUP).rest.visible = false;
        let clip = copy_nodes(&p, STAGE, &at(1), &[SYNCED_BALL]).unwrap();
        assert!(paste_nodes(&p, TITLE, &at(0), &clip, None, TEN, &mut ids()).is_ok());
    }

    #[test]
    fn nodes_move_one_place_or_all_the_way_and_keep_their_order() {
        use Restack::*;
        let p = sample::bounce();
        let (g, e, f, s) = (GROUND, EYES, FREE_BALL, SYNCED_BALL);
        for (picked, how, expected, moves) in [
            (&[e][..], Forward, [g, f, e, s], 1),
            (&[e], Backward, [e, g, f, s], 1),
            (&[g], ToFront, [e, f, s, g], 1),
            (&[s], ToBack, [s, g, e, f], 1),
            (&[e, g], Forward, [f, g, e, s], 2),
            (&[s, e], Forward, [g, f, e, s], 1),
            (&[f, g], ToFront, [e, s, g, f], 2),
            (&[s, e], ToBack, [e, s, g, f], 2),
        ] {
            let command = restack(&p, STAGE, picked, how).unwrap();
            assert_eq!(children(&applied(&p, &command), STAGE_ROOT), expected, "{picked:?} {how:?}");
            let count = if let Command::Batch(all) = &command { all.len() } else { 1 };
            assert_eq!(count, moves, "{picked:?} {how:?}: only the picked nodes move");
        }
        assert_eq!(restack(&p, STAGE, &[f, s], Forward), Err(ArrangeError::InFront));
        assert_eq!(restack(&p, STAGE, &[g], ToBack), Err(ArrangeError::AtBack));
        assert_eq!(restack(&p, STAGE, &[], ToBack), Err(ArrangeError::Nothing));
    }

    #[test]
    fn restacking_stays_in_each_group_and_leaves_locked_nodes() {
        let mut p = grouped();
        let command = restack(&p, STAGE, &[EYES, GROUND], Restack::ToFront).unwrap();
        let edited = applied(&p, &command);
        assert_eq!(children(&edited, STAGE_ROOT), [FREE_BALL, GROUP, GROUND]);
        assert_eq!(children(&edited, GROUP), [SYNCED_BALL, EYES]);
        node_mut(&mut p, GROUND).editor.locked = true;
        assert_eq!(restack(&p, STAGE, &[GROUND], Restack::ToFront), Err(ArrangeError::Locked));
    }

    #[test]
    fn select_all_takes_what_shows_and_isnt_locked() {
        let mut p = grouped();
        assert_eq!(selectable_nodes(&p, STAGE, &at(0)), [GROUND, FREE_BALL, GROUP], "not inside groups");
        node_mut(&mut p, GROUND).editor.locked = true;
        node_mut(&mut p, FREE_BALL).editor.hidden = true;
        assert_eq!(selectable_nodes(&p, STAGE, &at(0)), [GROUP]);
        node_mut(&mut p, GROUP).rest.visible = false;
        assert_eq!(selectable_nodes(&p, STAGE, &at(0)), []);
    }

    #[test]
    fn copy_names_count_on() {
        let taken: HashSet<String> = ["Eyes", "Eyes 2", "7", "Level 9"].map(String::from).into();
        let names = ["Eyes", "Eyes 2", "7", "Level 9", "Nose"].map(|n| copy_name(&taken, n));
        assert_eq!(names, ["Eyes 3", "Eyes 3", "7 2", "Level 10", "Nose"]);
    }

    #[test]
    fn thousands_of_nodes_are_copied_at_once() {
        let (mut p, all) = crowd();
        let start = std::time::Instant::now();
        let made = duplicate_nodes(&p, STAGE, &at(0), &all, TEN, &mut ids()).unwrap();
        made.command.apply(&mut p).unwrap();
        // The editor takes a stage silent for 3 s for hung. This is 0.2 s in
        // a dev build; validating after every node took over 10.
        assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
    }
}
