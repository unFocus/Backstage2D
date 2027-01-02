//! Group and Ungroup (EP-27), and moving nodes between groups (EP-45).

use super::{ArrangeError, Pose, Poses, is_transform, only_moves, regrouped, tops, unlocked};
use crate::command::Command;
use crate::draw_into::Bounds;
use crate::edit::{At, batch, new_name};
use backstage_core::animation::{Key, Property, Track, Value};
use backstage_core::eval::{compose, local_matrix};
use backstage_core::geom::{ColorTransform, Transform, Vec2};
use backstage_core::id::{AnimId, CompId, NodeId};
use backstage_core::node::{Node, NodeFlags, NodeKind, Props};
use backstage_core::project::{Composition, Project};
use glam::Affine2;
use std::collections::{BTreeMap, HashSet};

/// What grouping or ungrouping couldn't keep, for the status line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Cost {
    /// The look of nodes that joined a group with an opacity, tint, or flags
    /// of its own, or whose own flags don't count inside a composition.
    Look,
    /// Keys that moved, turned, or scaled nodes in a group they left, or
    /// animated that group.
    Motion,
    /// Those of a group that's gone.
    Group,
}

/// Nodes grouped or ungrouped: the command that does it, what to select
/// then (in the order they're drawn), and what it costs.
#[derive(Debug, Clone, PartialEq)]
pub struct Regrouped {
    pub command: Command,
    pub nodes: Vec<NodeId>,
    /// The worst of it.
    pub cost: Option<Cost>,
}

/// Puts `nodes`, except locked ones, in new group `id`, where the topmost of
/// them is. Nothing moves on the stage, and the group's pivot is in the
/// middle of them.
///
/// Those beside the topmost keep their keys. The others were measured in
/// another group: they keep their place at playhead `at` and that group's
/// opacity, tint, and flags, and lose the keys of their own transform.
pub fn group_nodes(
    project: &Project,
    comp: CompId,
    at: &At,
    nodes: &[NodeId],
    id: NodeId,
) -> Result<Regrouped, ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Nothing)?;
    let nodes: HashSet<NodeId> = unlocked(c, nodes)?.into_iter().collect();
    let picked = tops(c, |id| nodes.contains(&id));
    let topmost = picked.last().ok_or(ArrangeError::Nothing)?;
    let parent = topmost.parent;
    let poses = Poses::new(c, at);
    let tracks = tracks_by_node(c);
    let mut around = Bounds::EMPTY;
    let mut commands = Vec::new();
    let mut cost = None;
    for (index, place) in picked.iter().enumerate() {
        let mut transform = poses.pose(place.id).props.transform;
        if place.parent != parent {
            let to_parent = between(&poses, place.parent, parent)?;
            transform = regrouped(&transform, to_parent);
            let moved = Moved { id: place.id, from: place.parent, to: parent, to_parent, by: None };
            cost = cost.max(moved.rehome(comp, &poses, &tracks, &mut commands));
        }
        around = around.union(bounds(&poses, place.id, &transform, Affine2::IDENTITY));
        commands.push(Command::MoveNode { comp, node: place.id, parent: id, index });
    }

    // With its pivot where its position puts it, it changes nothing.
    let middle = (around.middle() * 100.0).round() / 100.0;
    let transform = Transform { position: middle, pivot: middle, ..Transform::default() };
    let group =
        Node::new(new_name(c, "Group"), NodeKind::Group).with_rest(Props { transform, ..Props::default() });
    let index = c.nodes[&parent].children.iter().take_while(|&&n| n != topmost.id).count() + 1;
    commands.insert(0, Command::AddNode { comp, parent, index, id, node: Box::new(group) });
    Ok(Regrouped { command: Command::Batch(commands), nodes: vec![id], cost })
}

/// Where [`rearrange_nodes`] puts nodes. No group is the composition itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// Directly in front of this node, in its group.
    InFrontOf(NodeId),
    /// In front of everything in this group.
    Front(NodeId),
    /// Behind everything in this group.
    Back(Option<NodeId>),
}

/// Moves `nodes`, except locked ones, to `to`, in the order they're drawn.
/// `None` if they're there already.
///
/// Nothing moves on the stage at playhead `at`. Those that leave their group
/// take its opacity, tint, and flags along, as [`group_nodes`]'s do. They keep
/// the keys of their own transform only where the groups left and joined
/// differ by no more than a move: turned, an eased X is no longer an eased X.
pub fn rearrange_nodes(
    project: &Project,
    comp: CompId,
    at: &At,
    nodes: &[NodeId],
    to: Spot,
) -> Result<Option<Regrouped>, ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Nothing)?;
    let poses = Poses::new(c, at);
    let parent = match to {
        Spot::InFrontOf(node) => *poses.parents.get(&node).ok_or(ArrangeError::Missing)?,
        Spot::Front(group) | Spot::Back(Some(group)) => group,
        Spot::Back(None) => c.root,
    };
    let group = c.nodes.get(&parent).ok_or(ArrangeError::Missing)?;
    let nodes: HashSet<NodeId> = unlocked(c, nodes)?.into_iter().collect();
    let picked = tops(c, |id| nodes.contains(&id));
    let around = lineage(&poses, parent);
    if let Some(inside) = picked.iter().find(|p| around.contains(&p.id)) {
        return Err(ArrangeError::InsideItself(c.nodes[&inside.id].name.clone()));
    }
    if around.iter().any(|id| c.nodes[id].editor.locked) {
        return Err(ArrangeError::LockedGroup);
    }

    // The nearest one behind the spot that stays.
    let stays = |id: &NodeId| !picked.iter().any(|p| p.id == *id);
    let behind = match to {
        Spot::InFrontOf(node) => group.children.iter().position(|n| *n == node).map_or(0, |i| i + 1),
        Spot::Front(_) => group.children.len(),
        Spot::Back(_) => 0,
    };
    let mut below = group.children[..behind].iter().rev().copied().find(stays);

    let tracks = tracks_by_node(c);
    let mut now = group.children.clone();
    let (mut commands, mut cost) = (Vec::new(), None);
    for place in &picked {
        let was = now.clone();
        now.retain(|n| *n != place.id);
        let index = below.and_then(|b| now.iter().position(|n| *n == b)).map_or(0, |i| i + 1);
        now.insert(index, place.id);
        below = Some(place.id);
        if now == was {
            continue;
        }
        if place.parent != parent {
            let to_parent = between(&poses, place.parent, parent)?;
            let by = only_moves(to_parent).then_some(to_parent.translation);
            let moved = Moved { id: place.id, from: place.parent, to: parent, to_parent, by };
            cost = cost.max(moved.rehome(comp, &poses, &tracks, &mut commands));
        }
        commands.push(Command::MoveNode { comp, node: place.id, parent, index });
    }
    let nodes = picked.iter().map(|p| p.id).collect();
    Ok(batch(commands).map(|command| Regrouped { command, nodes, cost }))
}

/// Takes `from`'s coordinates to `to`'s.
fn between(poses: &Poses, from: NodeId, to: NodeId) -> Result<Affine2, ArrangeError> {
    let (from, to) = (poses.world(from), poses.world(to));
    if flat(from) || flat(to) { Err(ArrangeError::Flat) } else { Ok(to.inverse() * from) }
}

/// A node that goes from one group to another.
struct Moved {
    id: NodeId,
    from: NodeId,
    to: NodeId,
    /// What [`Left`] has.
    to_parent: Affine2,
    by: Option<Vec2>,
}

impl Moved {
    /// The groups it leaves pass on what they did to it, and those it joins do
    /// theirs. What's over both does the same as before.
    fn rehome(
        &self,
        comp: CompId,
        poses: &Poses,
        tracks: &Tracks,
        commands: &mut Vec<Command>,
    ) -> Option<Cost> {
        let (above, above_to) = (lineage(poses, self.from), lineage(poses, self.to));
        let mut cost = None;
        let mut look = Look::NONE;
        for &id in above.iter().filter(|id| !above_to.contains(id)) {
            look = look.within(&Look::of(poses, id));
            if tracks_of(tracks, id).next().is_some() {
                cost = cost.max(Some(Cost::Motion));
            }
        }
        for &id in above_to.iter().filter(|id| !above.contains(id)) {
            let restyles = tracks_of(tracks, id).any(|(_, t)| !is_transform(t.property));
            if restyles || Look::of(poses, id) != Look::NONE {
                cost = cost.max(Some(Cost::Look));
            }
        }
        let left = Left { look, to_parent: self.to_parent, by: self.by };
        cost.max(left.pass_on(comp, poses, tracks, self.id, commands))
    }
}

/// Takes the groups among `nodes` apart, except locked ones: what's in each
/// goes where it was in its own group. It looks as it did at playhead `at`:
/// the group's transform, opacity, tint, and flags pass to it.
///
/// The group's own keys go. Its nodes keep theirs, changed to match, but if
/// it was turned or scaled, not those of their own transforms: turned, an
/// eased X is no longer an eased X.
pub fn ungroup_nodes(
    project: &Project,
    comp: CompId,
    at: &At,
    nodes: &[NodeId],
) -> Result<Regrouped, ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Nothing)?;
    let is_group = |id: &NodeId| c.nodes.get(id).is_some_and(|n| matches!(n.kind, NodeKind::Group));
    let groups: Vec<NodeId> = nodes.iter().copied().filter(|id| *id != c.root && is_group(id)).collect();
    if groups.is_empty() {
        return Err(if nodes.is_empty() { ArrangeError::Nothing } else { ArrangeError::NoGroup });
    }
    let groups: HashSet<NodeId> = unlocked(c, &groups)?.into_iter().collect();
    let poses = Poses::new(c, at);
    let tracks = tracks_by_node(c);

    let (mut commands, mut freed, mut cost) = (Vec::new(), Vec::new(), None);
    // The groups they go to, as they fill up.
    let mut siblings: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for place in tops(c, |id| groups.contains(&id)) {
        let group = &c.nodes[&place.id];
        let to_parent = local_matrix(&poses.pose(place.id).props.transform);
        if flat(to_parent) && !group.children.is_empty() {
            return Err(ArrangeError::Flat);
        }
        let by = only_moves(to_parent).then_some(to_parent.translation);
        let left = Left { look: Look::of(&poses, place.id), to_parent, by };
        if tracks_of(&tracks, place.id).next().is_some() {
            cost = Some(Cost::Group);
        }
        let now = siblings.entry(place.parent).or_insert_with(|| c.nodes[&place.parent].children.clone());
        let first = now.iter().position(|&n| n == place.id).expect("a group is in its parent");
        for (i, &child) in group.children.iter().enumerate() {
            cost = cost.max(left.pass_on(comp, &poses, &tracks, child, &mut commands));
            commands.push(Command::MoveNode { comp, node: child, parent: place.parent, index: first + i });
        }
        now.splice(first..=first, group.children.iter().copied());
        // A locked one comes out too, but selected it could be dragged.
        freed.extend(group.children.iter().filter(|child| !c.nodes[child].editor.locked));
        commands.push(Command::RemoveNode { comp, node: place.id });
    }
    let command = batch(commands).ok_or(ArrangeError::Nothing)?;
    Ok(Regrouped { command, nodes: freed, cost })
}

/// What a group does to how the nodes in it look.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Look {
    opacity: f32,
    color: ColorTransform,
    visible: bool,
    hidden: bool,
    outline: bool,
}

impl Look {
    const NONE: Self = Self {
        opacity: 1.0,
        color: ColorTransform { multiply: [1.0; 4], add: [0.0; 4] },
        visible: true,
        hidden: false,
        outline: false,
    };

    /// `group`'s at the playhead. Where its animation has it faded out or
    /// gone just then, what it is without: passed on, that would be for good.
    fn of(poses: &Poses, group: NodeId) -> Self {
        let node = &poses.c.nodes[&group];
        let (now, rest) = (poses.pose(group).props, node.rest);
        Self {
            opacity: if now.opacity > 0.0 { now.opacity } else { rest.opacity },
            color: if now.color.multiply[3] > 0.0 { now.color } else { rest.color },
            visible: now.visible || rest.visible,
            hidden: node.editor.hidden,
            outline: node.editor.outline,
        }
    }

    /// This, in a group that looks like `outer`.
    fn within(&self, outer: &Self) -> Self {
        Self {
            opacity: self.opacity * outer.opacity,
            color: compose(&self.color, &outer.color),
            visible: self.visible && outer.visible,
            hidden: self.hidden || outer.hidden,
            outline: self.outline || outer.outline,
        }
    }
}

/// What the groups a node leaves did to it, which it now does itself.
struct Left {
    look: Look,
    /// From the coordinates it was in to those it goes to.
    to_parent: Affine2,
    /// How far they moved it, if that's all and its own keys can follow.
    by: Option<Vec2>,
}

impl Left {
    /// Makes `id` and its keys do it.
    fn pass_on(
        &self,
        comp: CompId,
        poses: &Poses,
        tracks: &Tracks,
        id: NodeId,
        commands: &mut Vec<Command>,
    ) -> Option<Cost> {
        let node = &poses.c.nodes[&id];
        let rest = self.rest(node, &poses.pose(id));
        if rest != node.rest {
            commands.push(Command::SetRest { comp, node: id, rest });
        }
        // Not a lock: nodes don't leave locked groups.
        let own = node.editor;
        let hidden = own.hidden || self.look.hidden;
        let flags = NodeFlags { hidden, outline: own.outline || self.look.outline, ..own };
        if flags != own {
            commands.push(Command::SetNodeFlags { comp, node: id, flags });
        }
        let mut cost = None;
        for (anim, track) in tracks_of(tracks, id) {
            let property = track.property;
            if is_transform(property) && self.by.is_none() {
                commands.push(remove_track(comp, anim, track));
                cost = Some(Cost::Motion);
                continue;
            }
            for key in &track.keys {
                let value = self.value(property, key.value);
                if value != key.value {
                    let key = Key { value, ..*key };
                    commands.push(Command::SetKey { comp, anim, node: id, property, key });
                }
            }
        }
        cost
    }

    fn rest(&self, node: &Node, pose: &Pose) -> Props {
        let mut rest = node.rest;
        match self.by {
            Some(by) => rest.transform.position += by,
            None => rest.transform = regrouped(&pose.props.transform, self.to_parent),
        }
        rest.opacity *= self.look.opacity;
        rest.color = compose(&rest.color, &self.look.color);
        rest.visible &= self.look.visible;
        rest
    }

    /// The same for a key. Each is a multiply and an add, so what's between
    /// two keys comes out right too.
    fn value(&self, property: Property, value: Value) -> Value {
        let by = self.by.unwrap_or_default();
        let ColorTransform { multiply, add } = self.look.color;
        match (property, value) {
            (Property::X, Value::Number(v)) => Value::Number(v + by.x),
            (Property::Y, Value::Number(v)) => Value::Number(v + by.y),
            (Property::Opacity, Value::Number(v)) => Value::Number(v * self.look.opacity),
            (Property::ColorMultiply, Value::Rgba(v)) => {
                Value::Rgba(std::array::from_fn(|i| v[i] * multiply[i]))
            }
            (Property::ColorAdd, Value::Rgba(v)) => {
                Value::Rgba(std::array::from_fn(|i| v[i] * multiply[i] + add[i]))
            }
            (Property::Visible, Value::Bool(v)) => Value::Bool(v && self.look.visible),
            _ => value,
        }
    }
}

/// Whether what `m` places has no size.
fn flat(m: Affine2) -> bool {
    m.matrix2.determinant().abs() < 1e-12
}

/// `node` and the groups it's in, outwards.
fn lineage(poses: &Poses, node: NodeId) -> Vec<NodeId> {
    std::iter::successors(Some(node), |id| poses.parents.get(id).copied()).collect()
}

type Tracks<'c> = BTreeMap<NodeId, Vec<(AnimId, &'c Track)>>;

fn tracks_by_node(c: &Composition) -> Tracks<'_> {
    let mut tracks = Tracks::new();
    for (&anim, a) in &c.animations {
        for track in &a.tracks {
            tracks.entry(track.node).or_default().push((anim, track));
        }
    }
    tracks
}

fn tracks_of<'c>(tracks: &Tracks<'c>, node: NodeId) -> impl Iterator<Item = (AnimId, &'c Track)> {
    tracks.get(&node).into_iter().flatten().copied()
}

fn remove_track(comp: CompId, anim: AnimId, track: &Track) -> Command {
    Command::RemoveTrack { comp, anim, node: track.node, property: track.property }
}

/// The box around the art of `node` and what's in it, with `transform` as
/// its own. Text, bitmaps, and instances, which can't be measured here,
/// count as their pivot.
fn bounds(poses: &Poses, node: NodeId, transform: &Transform, parent: Affine2) -> Bounds {
    let Some(n) = poses.c.nodes.get(&node) else { return Bounds::EMPTY };
    let world = parent * local_matrix(transform);
    let paths = match &n.kind {
        NodeKind::Shape(shape) => &shape.paths[..],
        NodeKind::Flipbook(drawings) => {
            let shown = poses.pose(node).props.drawing as usize;
            drawings.get(shown.min(drawings.len().saturating_sub(1))).map_or(&[][..], |d| &d.shape.paths[..])
        }
        _ => &[],
    };
    let mut around = Bounds::of(paths.iter(), world, false);
    for &child in &n.children {
        around = around.union(bounds(poses, child, &poses.pose(child).props.transform, world));
    }
    if around.is_empty() { Bounds::at(world.transform_point2(transform.pivot)) } else { around }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::tests::*;
    use super::*;
    use backstage_core::Time;
    use backstage_core::animation::Ease;
    use backstage_core::eval::evaluate_from;
    use backstage_core::sample::{self, ids::*};

    const NEW: NodeId = NodeId::from_raw(0x00dd_0001);

    /// Draws the same nodes at `at`, in the same places, opacities, and tints.
    #[track_caller]
    pub(in super::super) fn assert_looks_the_same(a: &Project, b: &Project, at: &At) {
        let (sa, sb) = (at.state(STAGE), at.state(STAGE));
        let (a, b) = (evaluate_from(a, &sa, STAGE, at.clock), evaluate_from(b, &sb, STAGE, at.clock));
        assert_eq!(a.items.len(), b.items.len());
        for (a, b) in a.items.iter().zip(&b.items) {
            assert_eq!(a.node, b.node, "the order they're drawn in");
            assert!(a.transform.abs_diff_eq(b.transform, 1e-2), "{:?} is not {:?}", b.transform, a.transform);
            assert!((a.opacity - b.opacity).abs() < 1e-5);
            for i in 0..4 {
                assert!((a.color.multiply[i] - b.color.multiply[i]).abs() < 1e-5);
                assert!((a.color.add[i] - b.color.add[i]).abs() < 1e-5);
            }
        }
    }

    pub(in super::super) fn add_track(p: &mut Project, node: NodeId, property: Property, values: [Value; 2]) {
        let [a, b] = values;
        let keys = vec![Key::new(Time::ZERO, a, Ease::Linear), Key::new(Time::from_secs(2), b, Ease::Linear)];
        let c = p.compositions.get_mut(&STAGE).unwrap();
        c.animations.values_mut().next().unwrap().tracks.push(Track { node, property, keys });
        p.validate().unwrap();
    }

    #[test]
    fn a_group_goes_where_its_topmost_node_was_and_keeps_every_key() {
        let p = sample::bounce();
        let made = group_nodes(&p, STAGE, &at(1), &[SYNCED_BALL, EYES], NEW).unwrap();
        assert_eq!((made.nodes.as_slice(), made.cost), (&[NEW][..], None));
        let edited = applied(&p, &made.command);
        assert_eq!(children(&edited, STAGE_ROOT), [GROUND, FREE_BALL, NEW]);
        assert_eq!(children(&edited, NEW), [EYES, SYNCED_BALL]);
        assert_eq!(node(&edited, STAGE, NEW).name, "Group");
        assert_eq!(edited.compositions[&STAGE].animations, p.compositions[&STAGE].animations);
        for n in [EYES, SYNCED_BALL] {
            assert_eq!(node(&edited, STAGE, n), node(&p, STAGE, n));
            for t in 0..6 {
                assert_eq!(world_of(&edited, STAGE, &at(t), n), world_of(&p, STAGE, &at(t), n));
            }
        }
        // Under the topmost, and one alone.
        let made = group_nodes(&p, STAGE, &at(1), &[GROUND, EYES], NEW).unwrap();
        assert_eq!(children(&applied(&p, &made.command), STAGE_ROOT), [NEW, FREE_BALL, SYNCED_BALL]);
        let made = group_nodes(&p, STAGE, &at(1), &[EYES], NEW).unwrap();
        let edited = applied(&p, &made.command);
        assert_eq!(children(&edited, STAGE_ROOT), [GROUND, NEW, FREE_BALL, SYNCED_BALL]);
        assert_looks_the_same(&p, &edited, &at(1));
    }

    fn rearranged(p: &Project, at: &At, nodes: &[NodeId], to: Spot) -> (Project, Regrouped) {
        let made = rearrange_nodes(p, STAGE, at, nodes, to).unwrap().expect("it moves");
        let edited = applied(p, &made.command);
        edited.validate().unwrap();
        (edited, made)
    }

    #[test]
    fn nodes_go_to_a_place_in_the_order_together_and_keep_everything() {
        let p = sample::bounce();
        let order = |nodes: &[NodeId], to| {
            let (edited, made) = rearranged(&p, &at(1), nodes, to);
            assert_eq!(made.cost, None);
            assert_eq!(edited.compositions[&STAGE].animations, p.compositions[&STAGE].animations);
            for &n in nodes {
                assert_eq!(node(&edited, STAGE, n), node(&p, STAGE, n));
            }
            children(&edited, STAGE_ROOT).to_vec()
        };
        assert_eq!(children(&p, STAGE_ROOT), [GROUND, EYES, FREE_BALL, SYNCED_BALL]);
        assert_eq!(order(&[GROUND], Spot::InFrontOf(FREE_BALL)), [EYES, FREE_BALL, GROUND, SYNCED_BALL]);
        assert_eq!(order(&[SYNCED_BALL], Spot::Back(None)), [SYNCED_BALL, GROUND, EYES, FREE_BALL]);
        assert_eq!(
            order(&[SYNCED_BALL, GROUND], Spot::InFrontOf(EYES)),
            [EYES, GROUND, SYNCED_BALL, FREE_BALL],
            "in the order they're drawn"
        );
        assert_eq!(
            order(&[GROUND, EYES, SYNCED_BALL], Spot::InFrontOf(EYES)),
            [GROUND, EYES, SYNCED_BALL, FREE_BALL],
            "in front of one that goes along"
        );
        for (nodes, to) in [
            (&[GROUND][..], Spot::Back(None)),
            (&[EYES], Spot::InFrontOf(GROUND)),
            (&[EYES], Spot::InFrontOf(EYES)),
            (&[GROUND, EYES], Spot::InFrontOf(GROUND)),
        ] {
            assert_eq!(rearrange_nodes(&p, STAGE, &at(1), nodes, to), Ok(None), "there already: {to:?}");
        }
    }

    #[test]
    fn nodes_moved_between_groups_stay_put_and_keep_keys_a_move_can_follow() {
        let p = sample::bounce();
        let made = group_nodes(&p, STAGE, &at(1), &[GROUND, EYES], NEW).unwrap();
        let mut p = applied(&p, &made.command);
        node_mut(&mut p, NEW).rest.transform.position += Vec2::splat(10.0);
        let (inside, made) = rearranged(&p, &at(1), &[SYNCED_BALL], Spot::Front(NEW));
        assert_eq!(children(&inside, NEW), [GROUND, EYES, SYNCED_BALL]);
        assert_eq!((made.nodes, made.cost), (vec![SYNCED_BALL], None));
        for t in 0..4 {
            let world = |p: &Project| world_of(p, STAGE, &at(t), SYNCED_BALL);
            assert!(world(&inside).abs_diff_eq(world(&p), 1e-2), "its keys follow, at {t}");
        }
        let (out, _) = rearranged(&inside, &at(1), &[SYNCED_BALL], Spot::Back(None));
        assert_eq!(children(&out, STAGE_ROOT), [SYNCED_BALL, NEW, FREE_BALL]);
        let (behind, _) = rearranged(&inside, &at(1), &[FREE_BALL], Spot::InFrontOf(GROUND));
        assert_eq!(children(&behind, NEW), [GROUND, FREE_BALL, EYES, SYNCED_BALL]);

        // Turned, they can't.
        node_mut(&mut p, NEW).rest.transform.rotation = 30.0;
        node_mut(&mut p, NEW).rest.opacity = 0.5;
        let (inside, made) = rearranged(&p, &at(1), &[SYNCED_BALL], Spot::Front(NEW));
        assert_eq!(made.cost, Some(Cost::Motion));
        let world = |p: &Project| world_of(p, STAGE, &at(1), SYNCED_BALL);
        assert!(world(&inside).abs_diff_eq(world(&p), 1e-2));
        let (out, _) = rearranged(&p, &at(1), &[EYES], Spot::Back(None));
        assert_eq!(node(&out, STAGE, EYES).rest.opacity, 0.5, "the look it had");
        // Drawn first in both.
        let (out, _) = rearranged(&p, &at(1), &[GROUND], Spot::Back(None));
        assert_looks_the_same(&p, &out, &at(1));
    }

    #[test]
    fn nodes_dont_go_into_themselves_or_a_locked_group() {
        let p = sample::bounce();
        let made = group_nodes(&p, STAGE, &at(1), &[GROUND, EYES], NEW).unwrap();
        let mut p = applied(&p, &made.command);
        let to = |p: &Project, nodes: &[NodeId], to| rearrange_nodes(p, STAGE, &at(1), nodes, to);
        for spot in [Spot::Front(NEW), Spot::Back(Some(NEW)), Spot::InFrontOf(EYES)] {
            assert_eq!(to(&p, &[NEW, FREE_BALL], spot), Err(ArrangeError::InsideItself("Group".into())));
        }
        assert_eq!(to(&p, &[FREE_BALL], Spot::Front(NodeId::from_raw(1))), Err(ArrangeError::Missing));
        node_mut(&mut p, NEW).editor.locked = true;
        assert_eq!(to(&p, &[FREE_BALL], Spot::Front(NEW)), Err(ArrangeError::LockedGroup));
        assert_eq!(to(&p, &[EYES], Spot::Back(None)), Err(ArrangeError::Locked));
        let (edited, made) = rearranged(&p, &at(1), &[NEW, SYNCED_BALL], Spot::Back(None));
        assert_eq!(children(&edited, STAGE_ROOT), [SYNCED_BALL, NEW, FREE_BALL], "the locked one stays");
        assert_eq!(made.nodes, [SYNCED_BALL]);
    }

    #[test]
    fn a_groups_pivot_is_the_middle_of_its_art() {
        use backstage_core::{Color, Paint, PathCmd::*, Shape, StyledPath};
        let mut p = sample::bounce();
        let square = vec![
            MoveTo(Vec2::new(100.0, 100.0)),
            LineTo(Vec2::new(200.0, 100.0)),
            LineTo(Vec2::new(200.0, 140.0)),
            Close,
        ];
        // Its art is away from its pivot, as imported art is.
        let shape = Shape {
            paths: vec![StyledPath::new(square, Some(Paint::Solid(Color::WHITE)), None)],
            relief: vec![],
        };
        let ground = node_mut(&mut p, GROUND);
        ground.kind = NodeKind::Shape(shape);
        ground.rest = Props::at(10.0, 20.0);
        let made = group_nodes(&p, STAGE, &at(0), &[GROUND], NEW).unwrap();
        let group = applied(&p, &made.command);
        let t = node(&group, STAGE, NEW).rest.transform;
        assert_eq!((t.position, t.pivot), (Vec2::new(160.0, 140.0), Vec2::new(160.0, 140.0)));
        // Around a group in it, too.
        let outer = NodeId::from_raw(0x00dd_0002);
        let made = group_nodes(&group, STAGE, &at(0), &[NEW], outer).unwrap();
        let nested = applied(&group, &made.command);
        assert_eq!(node(&nested, STAGE, outer).rest.transform, t);
        assert_eq!(node(&nested, STAGE, outer).name, "Group 2");
    }

    #[test]
    fn nodes_from_several_groups_keep_their_places() {
        let p = grouped();
        // Into the turned group, and (the ball topmost) out of the root.
        let made = group_nodes(&p, STAGE, &at(1), &[GROUND, SYNCED_BALL], NEW).unwrap();
        assert_eq!(made.cost, None, "the ground has no keys");
        let edited = applied(&p, &made.command);
        assert_eq!(children(&edited, STAGE_ROOT), [FREE_BALL, GROUP]);
        assert_eq!(children(&edited, GROUP), [EYES, NEW]);
        assert_eq!(children(&edited, NEW), [GROUND, SYNCED_BALL]);
        for n in [GROUND, SYNCED_BALL] {
            let (is, was) = (world_of(&edited, STAGE, &at(1), n), world_of(&p, STAGE, &at(1), n));
            assert!(is.abs_diff_eq(was, 1e-2), "{is:?} is not {was:?}");
        }

        let mut p = p;
        node_mut(&mut p, STAGE_ROOT).children = vec![GROUP, GROUND, FREE_BALL];
        let made = group_nodes(&p, STAGE, &at(1), &[GROUND, SYNCED_BALL], NEW).unwrap();
        assert_eq!(made.cost, Some(Cost::Motion));
        let edited = applied(&p, &made.command);
        assert_eq!(children(&edited, STAGE_ROOT), [GROUP, NEW, FREE_BALL]);
        assert_eq!(track(&edited, SYNCED_BALL, Property::X), None);
        let [is, was] = [&edited, &p].map(|p| world_of(p, STAGE, &at(1), SYNCED_BALL));
        assert!(is.abs_diff_eq(was, 1e-2), "{is:?} is not {was:?}");
    }

    #[test]
    fn locked_nodes_stay_out_of_groups_and_locked_groups_stay() {
        let mut p = grouped();
        node_mut(&mut p, GROUND).editor.locked = true;
        assert_eq!(group_nodes(&p, STAGE, &at(0), &[GROUND], NEW), Err(ArrangeError::Locked));
        let made = group_nodes(&p, STAGE, &at(0), &[GROUND, FREE_BALL], NEW).unwrap();
        assert_eq!(children(&applied(&p, &made.command), STAGE_ROOT), [GROUND, NEW, GROUP]);
        assert_eq!(group_nodes(&p, STAGE, &at(0), &[], NEW), Err(ArrangeError::Nothing));

        assert_eq!(ungroup_nodes(&p, STAGE, &at(0), &[]), Err(ArrangeError::Nothing));
        assert_eq!(ungroup_nodes(&p, STAGE, &at(0), &[FREE_BALL]), Err(ArrangeError::NoGroup));
        assert_eq!(ungroup_nodes(&p, STAGE, &at(0), &[STAGE_ROOT]), Err(ArrangeError::NoGroup));
        node_mut(&mut p, GROUP).editor.locked = true;
        assert_eq!(ungroup_nodes(&p, STAGE, &at(0), &[GROUP, FREE_BALL]), Err(ArrangeError::Locked));
    }

    #[test]
    fn ungrouping_undoes_grouping() {
        let p = sample::bounce();
        let grouped = applied(&p, &group_nodes(&p, STAGE, &at(1), &[EYES, FREE_BALL], NEW).unwrap().command);
        let made = ungroup_nodes(&grouped, STAGE, &at(1), &[NEW]).unwrap();
        assert_eq!((made.nodes.as_slice(), made.cost), (&[EYES, FREE_BALL][..], None));
        assert_eq!(applied(&grouped, &made.command), p);
    }

    #[test]
    fn a_moved_groups_nodes_keep_their_keys_moved_along() {
        let mut p = grouped();
        node_mut(&mut p, GROUP).rest = Props {
            opacity: 0.5,
            color: ColorTransform { multiply: [0.5, 1.0, 0.25, 1.0], add: [0.1, 0.0, 0.2, 0.0] },
            ..Props::at(30.0, -40.0)
        };
        let rgba = |v| Value::Rgba([v, 0.5, 1.0, 1.0]);
        add_track(&mut p, SYNCED_BALL, Property::Y, [Value::Number(0.0), Value::Number(90.0)]);
        add_track(&mut p, SYNCED_BALL, Property::Opacity, [Value::Number(1.0), Value::Number(0.2)]);
        add_track(&mut p, SYNCED_BALL, Property::ColorMultiply, [rgba(0.0), rgba(1.0)]);
        add_track(&mut p, SYNCED_BALL, Property::ColorAdd, [rgba(1.0), rgba(0.0)]);
        let made = ungroup_nodes(&p, STAGE, &at(1), &[GROUP, GROUND]).unwrap();
        assert_eq!((made.nodes.as_slice(), made.cost), (&[EYES, SYNCED_BALL][..], None));
        let edited = applied(&p, &made.command);
        assert_eq!(children(&edited, STAGE_ROOT), [GROUND, FREE_BALL, EYES, SYNCED_BALL]);
        assert!(!edited.compositions[&STAGE].nodes.contains_key(&GROUP));
        for half in 0..8 {
            let at = At { anim: None, clock: Time::from_ratio(half, 2) };
            assert_looks_the_same(&p, &edited, &at);
        }
    }

    #[test]
    fn a_turned_groups_nodes_keep_their_pose_and_lose_their_motion() {
        let mut p = grouped();
        add_track(&mut p, SYNCED_BALL, Property::Opacity, [Value::Number(1.0), Value::Number(0.2)]);
        let made = ungroup_nodes(&p, STAGE, &at(1), &[GROUP]).unwrap();
        assert_eq!(made.cost, Some(Cost::Motion));
        let edited = applied(&p, &made.command);
        assert_looks_the_same(&p, &edited, &at(1));
        assert_eq!(track(&edited, SYNCED_BALL, Property::X), None);
        assert!(track(&edited, SYNCED_BALL, Property::Opacity).is_some());
    }

    #[test]
    fn an_animated_group_leaves_its_pose_at_the_playhead() {
        let mut p = grouped();
        add_track(&mut p, GROUP, Property::Rotation, [Value::Number(0.0), Value::Number(90.0)]);
        add_track(&mut p, GROUP, Property::Opacity, [Value::Number(1.0), Value::Number(0.0)]);
        let made = ungroup_nodes(&p, STAGE, &at(1), &[GROUP]).unwrap();
        assert_eq!(made.cost, Some(Cost::Group));
        assert_looks_the_same(&p, &applied(&p, &made.command), &at(1));
    }

    #[test]
    fn a_group_faded_out_at_the_playhead_doesnt_take_its_nodes_with_it() {
        let mut p = grouped();
        add_track(&mut p, GROUP, Property::Opacity, [Value::Number(0.0), Value::Number(1.0)]);
        add_track(&mut p, GROUP, Property::Visible, [Value::Bool(false), Value::Bool(true)]);
        add_track(&mut p, SYNCED_BALL, Property::Opacity, [Value::Number(0.25), Value::Number(1.0)]);
        let edited = applied(&p, &ungroup_nodes(&p, STAGE, &at(0), &[GROUP]).unwrap().command);
        assert_eq!(
            (node(&edited, STAGE, EYES).rest.opacity, node(&edited, STAGE, EYES).rest.visible),
            (1.0, true)
        );
        let keys = |p| track(p, SYNCED_BALL, Property::Opacity).unwrap().keys.clone();
        assert_eq!(keys(&edited), keys(&p));
    }

    #[test]
    fn nothing_leaves_a_group_scaled_to_nothing() {
        let mut p = grouped();
        node_mut(&mut p, GROUP).rest.transform.scale = Vec2::ZERO;
        assert_eq!(ungroup_nodes(&p, STAGE, &at(0), &[GROUP]), Err(ArrangeError::Flat));
        node_mut(&mut p, STAGE_ROOT).children = vec![GROUP, GROUND, FREE_BALL];
        assert_eq!(group_nodes(&p, STAGE, &at(0), &[EYES, GROUND], NEW), Err(ArrangeError::Flat));
        assert!(group_nodes(&p, STAGE, &at(0), &[EYES, SYNCED_BALL], NEW).is_ok(), "they stay in it");
    }

    #[test]
    fn nodes_grouped_from_a_faded_group_stay_faded_and_joining_one_is_said() {
        let mut p = grouped();
        let rest = &mut node_mut(&mut p, GROUP).rest;
        rest.opacity = 0.5;
        rest.color.multiply = [1.0, 0.0, 0.0, 1.0];
        node_mut(&mut p, GROUP).editor.outline = true;
        let made = group_nodes(&p, STAGE, &at(1), &[GROUND, EYES], NEW).unwrap();
        assert_eq!(made.cost, Some(Cost::Look), "the ground fades with the group it joins");

        node_mut(&mut p, STAGE_ROOT).children = vec![GROUP, GROUND, FREE_BALL];
        let made = group_nodes(&p, STAGE, &at(1), &[SYNCED_BALL, GROUND], NEW).unwrap();
        assert_eq!(made.cost, Some(Cost::Motion));
        let edited = applied(&p, &made.command);
        assert_looks_the_same(&p, &edited, &at(1));
        assert!(node(&edited, STAGE, SYNCED_BALL).editor.outline);
        assert!(!node(&edited, STAGE, GROUND).editor.outline);
    }

    #[test]
    fn locked_nodes_come_out_unselected() {
        let mut p = grouped();
        node_mut(&mut p, EYES).editor.locked = true;
        let made = ungroup_nodes(&p, STAGE, &at(0), &[GROUP]).unwrap();
        assert_eq!(made.nodes, [SYNCED_BALL]);
        let edited = applied(&p, &made.command);
        assert_eq!(children(&edited, STAGE_ROOT), [GROUND, FREE_BALL, EYES, SYNCED_BALL]);
        assert!(node(&edited, STAGE, EYES).editor.locked);
    }

    #[test]
    fn hidden_and_invisible_groups_leave_their_nodes_so() {
        let mut p = grouped();
        let group = node_mut(&mut p, GROUP);
        group.editor = NodeFlags { hidden: true, outline: true, locked: false };
        group.rest.visible = false;
        node_mut(&mut p, EYES).editor.locked = true;
        add_track(&mut p, EYES, Property::Visible, [Value::Bool(false), Value::Bool(true)]);
        let edited = applied(&p, &ungroup_nodes(&p, STAGE, &at(3), &[GROUP]).unwrap().command);
        assert_eq!(
            node(&edited, STAGE, EYES).editor,
            NodeFlags { hidden: true, outline: true, locked: true }
        );
        assert!(!node(&edited, STAGE, SYNCED_BALL).rest.visible);
        assert_looks_the_same(&p, &edited, &at(3));
    }

    #[test]
    fn several_groups_come_apart_in_place_and_nested_ones_stay() {
        let p = sample::bounce();
        let ids = [1, 2, 3].map(|i| NodeId::from_raw(0x00dd_0010 + i));
        let mut edited = p.clone();
        for (picked, id) in [(GROUND, ids[0]), (EYES, ids[1]), (ids[0], ids[2])] {
            edited = applied(&edited, &group_nodes(&edited, STAGE, &at(0), &[picked], id).unwrap().command);
        }
        let empty = Command::AddNode {
            comp: STAGE,
            parent: STAGE_ROOT,
            index: 1,
            id: NEW,
            node: Box::new(Node::new("empty", NodeKind::Group)),
        };
        edited = applied(&edited, &empty);
        assert_eq!(children(&edited, STAGE_ROOT), [ids[2], NEW, ids[1], FREE_BALL, SYNCED_BALL]);
        let made = ungroup_nodes(&edited, STAGE, &at(0), &[ids[1], NEW, ids[0], ids[2]]).unwrap();
        assert_eq!(made.nodes, [ids[0], EYES]);
        let apart = applied(&edited, &made.command);
        assert_eq!(children(&apart, STAGE_ROOT), [ids[0], EYES, FREE_BALL, SYNCED_BALL]);
        assert_eq!(children(&apart, ids[0]), [GROUND], "one inside another waits its turn");
    }

    #[test]
    fn thousands_of_nodes_are_grouped_at_once() {
        let (mut p, all) = crowd();
        let start = std::time::Instant::now();
        group_nodes(&p, STAGE, &at(0), &all, NEW).unwrap().command.apply(&mut p).unwrap();
        ungroup_nodes(&p, STAGE, &at(0), &[NEW]).unwrap().command.apply(&mut p).unwrap();
        // The editor takes a stage silent for 3 s for hung.
        assert!(start.elapsed().as_secs() < 3, "{:?}", start.elapsed());
    }
}
