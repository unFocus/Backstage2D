//! Edits made by direct manipulation (dragging on the stage, nudging with
//! the arrow keys), turned into commands. Shared by the stage and the
//! editor so both write the same thing. See ADR 0006.
//!
//! The rule for where a value goes: a property the shown animation has a
//! track for gets a key at the playhead; any other property changes the
//! node's rest value.

use crate::command::Command;
use crate::instances::{rest_offset, set_rest_offset};
use crate::outline::{self, PointEdit};
use backstage_core::animation::{Animation, Key, Property, Value};
use backstage_core::editor;
use backstage_core::eval::clock::local_time;
use backstage_core::eval::evaluate_from;
use backstage_core::eval::track::sample_track;
use backstage_core::geom::{Color, Vec2};
use backstage_core::id::{AnimId, CompId, NodeId};
use backstage_core::lighting::Light;
use backstage_core::node::{Node, NodeKind, Props, Repeat, Text};
use backstage_core::project::{Composition, Project};
use backstage_core::shape::{Paint, PathCmd, Shape, Stroke, ellipse_path, rect_path};
use backstage_core::time::Time;
use backstage_core::world::{Mixer, World};
use glam::Affine2;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// The playhead an edit is made at: the animation shown on the edited
/// composition (its default if `None`) and the composition's clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct At {
    pub anim: Option<AnimId>,
    pub clock: Time,
}

impl At {
    /// The animation shown, if the composition has it.
    pub fn animation<'c>(&self, comp: &'c Composition) -> Option<(AnimId, &'c Animation)> {
        let id = self.anim.or(comp.default_animation)?;
        Some((id, comp.animations.get(&id)?))
    }

    /// The time within `animation` the playhead is at: where a key goes.
    pub fn local(&self, animation: &Animation) -> Time {
        local_time(animation, self.clock, Repeat::Natural)
    }

    /// `node`'s properties at the playhead, as `evaluate` has them: the rest
    /// values, with those the shown animation keys as they are then.
    pub fn props(&self, comp: &Composition, node: NodeId) -> Option<Props> {
        let mut props = comp.nodes.get(&node)?.rest;
        if let Some((_, animation)) = self.animation(comp) {
            let local = self.local(animation);
            for track in animation.tracks.iter().filter(|t| t.node == node) {
                if let Some(value) = sample_track(track, local) {
                    props.set(track.property, value);
                }
            }
        }
        Some(props)
    }

    /// `property` of `node` at the playhead: as [`At::props`] has it, or a
    /// synced instance's time offset, which isn't among those. `None` if the
    /// node doesn't have it.
    pub fn value(&self, comp: &Composition, node: NodeId, property: Property) -> Option<Value> {
        if property != Property::TimeOffset {
            return Some(self.props(comp, node)?.get(property));
        }
        let rest = rest_offset(comp.nodes.get(&node)?)?;
        let keyed = self
            .animation(comp)
            .and_then(|(_, animation)| sample_track(animation.track(node, property)?, self.local(animation)));
        Some(keyed.unwrap_or(Value::Time(rest)))
    }

    /// What `evaluate_from` needs to show this playhead on `comp`: a root
    /// at the playhead, playing the chosen animation from time zero, or
    /// (with none) its default. Everything inside plays its defaults.
    pub fn state(&self, comp: CompId) -> World {
        World::with_root(comp, self.anim.map(|anim| Mixer::playing(anim, Time::ZERO)), self.clock)
    }
}

/// Sets `values` on `node` of composition `comp` at playhead `at`: a key
/// at the animation-local time for each property the shown animation
/// animates (keeping the ease of a key already there), the rest value for
/// the others. `None` if nothing would change.
pub fn set_values(
    project: &Project,
    comp: CompId,
    at: &At,
    node: NodeId,
    values: &[(Property, Value)],
) -> Option<Command> {
    let composition = project.compositions.get(&comp)?;
    let current = composition.nodes.get(&node)?;
    let anim = at.animation(composition);
    let mut commands = Vec::new();
    let mut rest = current.rest;
    for &(property, value) in values {
        match anim.and_then(|(id, a)| Some((id, a, a.track(node, property)?))) {
            Some((anim_id, animation, track)) => {
                let local = at.local(animation);
                let existing = track.keys.iter().find(|k| k.at == local);
                if existing.is_some_and(|k| k.value == value) {
                    continue;
                }
                let ease = existing.map(|k| k.ease).unwrap_or_default();
                let key = Key::new(local, value, ease);
                commands.push(Command::SetKey { comp, anim: anim_id, node, property, key });
            }
            None if property == Property::TimeOffset => {
                if let Value::Time(offset) = value {
                    commands.extend(set_rest_offset(comp, node, current, offset));
                }
            }
            None => rest.set(property, value),
        }
    }
    if rest != current.rest {
        commands.push(Command::SetRest { comp, node, rest });
    }
    batch(commands)
}

/// Moves `nodes` of composition `comp` by `delta` stage units at playhead
/// `at`: each from where it is at that moment, by the delta mapped into
/// its parent's space, so it follows the pointer whatever its groups do.
/// A node whose ancestor is also moved is left to follow it. `None` if
/// nothing would change.
pub fn move_nodes(
    project: &Project,
    comp: CompId,
    at: &At,
    nodes: &[NodeId],
    delta: Vec2,
) -> Option<Command> {
    let composition = project.compositions.get(&comp)?;
    let scene = evaluate_from(project, &at.state(comp), comp, at.clock);
    let parents: BTreeMap<NodeId, NodeId> =
        composition.nodes.iter().flat_map(|(&id, n)| n.children.iter().map(move |&c| (c, id))).collect();
    let moved_with_ancestor = |mut node: NodeId| {
        while let Some(&parent) = parents.get(&node) {
            if nodes.contains(&parent) {
                return true;
            }
            node = parent;
        }
        false
    };
    let mut commands = Vec::new();
    for &node in nodes {
        if moved_with_ancestor(node) {
            continue;
        }
        let Some(state) = scene.nodes.get(&node) else { continue };
        let parent =
            parents.get(&node).and_then(|p| scene.nodes.get(p)).map_or(Affine2::IDENTITY, |s| s.world);
        if parent.matrix2.determinant().abs() < 1e-12 {
            continue; // Scaled to nothing: there's no way to follow.
        }
        let local = parent.matrix2.inverse() * delta;
        let to = state.props.transform.position + local;
        let values = [(Property::X, Value::Number(to.x)), (Property::Y, Value::Number(to.y))];
        if let Some(command) = set_values(project, comp, at, node, &values) {
            match command {
                Command::Batch(inner) => commands.extend(inner),
                single => commands.push(single),
            }
        }
    }
    batch(commands)
}

/// Where a node is at a playhead, for transforming it: its evaluated
/// transform, and its parent's world transform (stage ← parent space).
struct Placed {
    transform: backstage_core::geom::Transform,
    parent: Affine2,
}

fn placed(project: &Project, comp: CompId, at: &At, node: NodeId) -> Option<Placed> {
    let composition = project.compositions.get(&comp)?;
    let scene = evaluate_from(project, &at.state(comp), comp, at.clock);
    let state = scene.nodes.get(&node)?;
    let parent_id = composition.nodes.iter().find(|(_, n)| n.children.contains(&node)).map(|(&id, _)| id);
    let parent = parent_id.and_then(|p| scene.nodes.get(&p)).map_or(Affine2::IDENTITY, |s| s.world);
    (parent.matrix2.determinant().abs() > 1e-12)
        .then_some(Placed { transform: state.props.transform, parent })
}

/// A node's rotation and skew, without its scale: `local_matrix` is
/// `T(position) · rotate_skew · S(scale) · T(-pivot)`.
fn rotate_skew(t: &backstage_core::geom::Transform) -> glam::Mat2 {
    let bare =
        backstage_core::geom::Transform { position: Vec2::ZERO, scale: Vec2::ONE, pivot: Vec2::ZERO, ..*t };
    backstage_core::eval::local_matrix(&bare).matrix2
}

/// Scales `node` by dragging its box: the point `handle` of its local
/// (shape) space goes to stage point `pointer` while `anchor` stays where
/// it is. An axis along which `handle` and `anchor` coincide (an edge
/// handle) keeps its scale. `uniform` keeps the scale's aspect ratio. Its
/// position moves to keep the anchor fixed.
#[allow(clippy::too_many_arguments)]
pub fn scale_node(
    project: &Project,
    comp: CompId,
    at: &At,
    node: NodeId,
    handle: Vec2,
    anchor: Vec2,
    pointer: Vec2,
    uniform: bool,
) -> Option<Command> {
    let Placed { transform: t, parent } = placed(project, comp, at, node)?;
    let m = rotate_skew(&t);
    if m.determinant().abs() < 1e-12 {
        return None;
    }
    let local = |q: Vec2| t.position + m * (t.scale * (q - t.pivot));
    let anchor_at = local(anchor);
    // Where the handle must go, measured from the anchor in the node's
    // rotated (unscaled) axes.
    let wanted = m.inverse() * (parent.inverse().transform_point2(pointer) - anchor_at);
    let span = handle - anchor;
    let mut scale = t.scale;
    if uniform {
        let current = t.scale * span;
        if current.length_squared() > 1e-12 {
            scale *= wanted.dot(current) / current.length_squared();
        }
    } else {
        if span.x.abs() > 1e-6 {
            scale.x = wanted.x / span.x;
        }
        if span.y.abs() > 1e-6 {
            scale.y = wanted.y / span.y;
        }
    }
    // Never quite zero: a node scaled to nothing can't be grabbed again.
    let at_least = |s: f32| if s.abs() < 1e-3 { 1e-3f32.copysign(s) } else { s };
    scale = Vec2::new(at_least(scale.x), at_least(scale.y));
    let position = anchor_at - m * (scale * (anchor - t.pivot));
    let values = [
        (Property::X, Value::Number(position.x)),
        (Property::Y, Value::Number(position.y)),
        (Property::ScaleX, Value::Number(scale.x)),
        (Property::ScaleY, Value::Number(scale.y)),
    ];
    set_values(project, comp, at, node, &values)
}

/// Turns `node` about its pivot by the angle the pointer swept from stage
/// point `from` to `to` around it. `snap` rounds the resulting rotation to
/// a multiple of that many degrees (Shift: 15).
pub fn rotate_node(
    project: &Project,
    comp: CompId,
    at: &At,
    node: NodeId,
    from: Vec2,
    to: Vec2,
    snap: Option<f32>,
) -> Option<Command> {
    let Placed { transform: t, parent } = placed(project, comp, at, node)?;
    let into_parent = parent.inverse();
    let angle = |p: Vec2| {
        let d = into_parent.transform_point2(p) - t.position;
        d.y.atan2(d.x)
    };
    let swept = (angle(to) - angle(from)).to_degrees();
    let mut rotation = t.rotation + swept;
    if let Some(step) = snap.filter(|s| *s > 0.0) {
        rotation = (rotation / step).round() * step;
    }
    // Keep it in -180..=180 so values stay readable after many turns.
    rotation = (rotation + 180.0).rem_euclid(360.0) - 180.0;
    set_values(project, comp, at, node, &[(Property::Rotation, Value::Number(rotation))])
}

/// Turns and scales several nodes together, as one: each node's pivot
/// point turns by `angle` degrees and scales by `scale` about stage point
/// `about`, and the node's own rotation and scale follow. A node whose
/// ancestor is also transformed is left to follow it. Exact when the
/// nodes' parents neither skew nor scale unevenly. `None` if nothing would
/// change.
pub fn transform_nodes(
    project: &Project,
    comp: CompId,
    at: &At,
    nodes: &[NodeId],
    about: Vec2,
    angle: f32,
    scale: f32,
) -> Option<Command> {
    let composition = project.compositions.get(&comp)?;
    let scene = evaluate_from(project, &at.state(comp), comp, at.clock);
    let parents: BTreeMap<NodeId, NodeId> =
        composition.nodes.iter().flat_map(|(&id, n)| n.children.iter().map(move |&c| (c, id))).collect();
    let moved_with_ancestor = |mut node: NodeId| {
        while let Some(&parent) = parents.get(&node) {
            if nodes.contains(&parent) {
                return true;
            }
            node = parent;
        }
        false
    };
    let turn = Affine2::from_translation(about)
        * Affine2::from_scale_angle_translation(Vec2::splat(scale), angle.to_radians(), Vec2::ZERO)
        * Affine2::from_translation(-about);
    let mut commands = Vec::new();
    for &node in nodes {
        if moved_with_ancestor(node) {
            continue;
        }
        let Some(state) = scene.nodes.get(&node) else { continue };
        let parent =
            parents.get(&node).and_then(|p| scene.nodes.get(p)).map_or(Affine2::IDENTITY, |s| s.world);
        if parent.matrix2.determinant().abs() < 1e-12 {
            continue;
        }
        let t = state.props.transform;
        // The pivot is where the position puts it in the parent's space.
        let pivot = parent.transform_point2(t.position);
        let position = parent.inverse().transform_point2(turn.transform_point2(pivot));
        let values = [
            (Property::X, Value::Number(position.x)),
            (Property::Y, Value::Number(position.y)),
            (Property::Rotation, Value::Number(t.rotation + angle)),
            (Property::ScaleX, Value::Number(t.scale.x * scale)),
            (Property::ScaleY, Value::Number(t.scale.y * scale)),
        ];
        if let Some(command) = set_values(project, comp, at, node, &values) {
            match command {
                Command::Batch(inner) => commands.extend(inner),
                single => commands.push(single),
            }
        }
    }
    batch(commands)
}

/// `p` rounded to the nearest point of a grid of `spacing` units from the
/// origin. A spacing of zero or less snaps nothing.
pub fn snap(p: Vec2, spacing: f32) -> Vec2 {
    if spacing > 0.0 { (p / spacing).round() * spacing } else { p }
}

/// The move closest to `delta` that puts `node`'s pivot (its registration
/// point, in the composition's space) on the grid. A move drag snaps its
/// primary node this way and moves the rest of the selection along.
pub fn snapped_move(
    project: &Project,
    comp: CompId,
    at: &At,
    node: NodeId,
    delta: Vec2,
    spacing: f32,
) -> Vec2 {
    let scene = evaluate_from(project, &at.state(comp), comp, at.clock);
    let Some(state) = scene.nodes.get(&node) else { return delta };
    let pivot = state.world.transform_point2(state.props.transform.pivot);
    snap(pivot + delta, spacing) - pivot
}

/// A light as the light tool first places it (DE-40) on a stage `stage`
/// units across: white, at intensity 1, dimming to half at a quarter of
/// the stage's shorter side, and hanging an eighth of it up, as the
/// preview light does (DE-50).
pub fn new_light(stage: Vec2) -> Light {
    let short = stage.min_element().max(1.0);
    Light::new(Color::WHITE, 1.0, short / 4.0, short / 8.0)
}

/// The name for a new `what` in `comp`: "Light", or "Light 2", "Light 3", …
/// whichever no node there has yet.
pub fn new_name(comp: &Composition, what: &str) -> String {
    let taken: HashSet<&str> = comp.nodes.values().map(|n| n.name.as_str()).collect();
    (1..)
        .map(|n| if n == 1 { what.to_owned() } else { format!("{what} {n}") })
        .find(|name| !taken.contains(name.as_str()))
        .expect("some name is free")
}

/// Places `light` as new node `id` of `comp` (the light tool, DE-40): on
/// top of the root's children, at `at` in the root's own space, named by
/// [`new_name`]. `None` without that composition, or if `id` is taken.
pub fn place_light(project: &Project, comp: CompId, id: NodeId, at: Vec2, light: Light) -> Option<Command> {
    add_on_top(project, comp, id, "Light", at, NodeKind::Light(light))
}

/// Places `text` as new node `id` of `comp` (the Text tool, EP-35): on top of
/// the root's children, with its origin at `at` in the root's own space,
/// named by [`new_name`]. `None` without that composition, or if `id` is
/// taken.
pub fn place_text(project: &Project, comp: CompId, id: NodeId, at: Vec2, text: Text) -> Option<Command> {
    add_on_top(project, comp, id, "Text", at, NodeKind::Text(text))
}

/// Adds a node of `kind` on top of the root's children, at `at` in the
/// root's own space, named after `what`.
pub(crate) fn add_on_top(
    project: &Project,
    comp: CompId,
    id: NodeId,
    what: &str,
    at: Vec2,
    kind: NodeKind,
) -> Option<Command> {
    let c = project.compositions.get(&comp)?;
    if c.nodes.contains_key(&id) {
        return None;
    }
    let mut node = Node::new(new_name(c, what), kind);
    node.rest = Props::at(at.x, at.y);
    let index = c.nodes.get(&c.root)?.children.len();
    Some(Command::AddNode { comp, parent: c.root, index, id, node: Box::new(node) })
}

/// What a drawing tool draws (DE-2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Figure {
    Rectangle,
    Ellipse,
    Line,
}

impl Figure {
    /// What a new one is named after.
    pub fn name(self) -> &'static str {
        match self {
            Figure::Rectangle => "Rectangle",
            Figure::Ellipse => "Ellipse",
            Figure::Line => "Line",
        }
    }

    /// The two ends a drag from `from` to `to` draws between: opposite
    /// corners of a rectangle or of an ellipse's box, or a line's ends.
    /// `even` makes the box square, or turns the line to the nearest 45°;
    /// `centered` keeps `from` in the middle. Even or not, ends dragged
    /// between grid points stay on the grid.
    pub fn stretch(self, from: Vec2, to: Vec2, even: bool, centered: bool) -> (Vec2, Vec2) {
        let mut reach = to - from;
        if even {
            let long = reach.abs().max_element();
            // A line is flat or upright within 22.5° of it.
            let flat = (22.5f32).to_radians().tan() * long;
            let side = |v: f32| {
                if self == Figure::Line && v.abs() < flat { 0.0 } else { long.copysign(v) }
            };
            reach = Vec2::new(side(reach.x), side(reach.y));
        }
        (if centered { from - reach } else { from }, from + reach)
    }
}

/// The editor's current fill and stroke: what new shapes are painted with, and
/// the Bucket's fill.
/// Every field is always written, so it can travel in postcard.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct DrawPaint {
    pub fill: Color,
    /// New shapes get the fill. The Bucket always paints it.
    pub filled: bool,
    pub stroke: Color,
    /// Rectangles and ellipses get the stroke. A line always does.
    pub outlined: bool,
    /// The stroke's width, in stage units.
    pub width: f32,
}

impl Default for DrawPaint {
    fn default() -> Self {
        let fill = Color::rgb8(0xcc, 0xcc, 0xcc);
        Self { fill, filled: true, stroke: Color::BLACK, outlined: true, width: 1.0 }
    }
}

impl DrawPaint {
    /// The fill and stroke a new shape gets: only the stroke, and always,
    /// for a `line`; and never neither, which nobody could see.
    fn on(&self, line: bool) -> (Option<Paint>, Option<Stroke>) {
        let width = if self.width.is_finite() && self.width > 0.0 { self.width } else { 1.0 };
        let current = Some(Stroke::solid(self.stroke, width));
        match self.filled.then_some(Paint::Solid(self.fill)) {
            _ if line => (None, current),
            fill if self.outlined => (fill, current),
            None => (None, Some(Stroke::solid(Color::BLACK, 1.0))),
            fill => (fill, None),
        }
    }
}

/// Draws `figure` between `from` and `to` (as [`Figure::stretch`] gives
/// them, in stage coordinates) as new node `id` of `comp`: on top of the
/// root's children, its origin at the figure's middle, so it turns and
/// scales about it. `into_root` takes stage coordinates to the root's own;
/// the outline goes through it whole, so a square looks square on the stage
/// under any root.
///
/// A line has only a stroke, and a box that would have no paint at all gets
/// a thin black one. `None` if there'd be nothing to see (no width, or no
/// length), without that composition, or if `id` is taken.
pub fn draw_shape(
    project: &Project,
    comp: CompId,
    id: NodeId,
    figure: Figure,
    (from, to): (Vec2, Vec2),
    into_root: Affine2,
    paint: &DrawPaint,
) -> Option<Command> {
    let (middle, half) = (into_root.transform_point2((from + to) / 2.0), (to - from) / 2.0);
    let size = half.abs();
    let seen = if figure == Figure::Line { size.max_element() } else { size.min_element() };
    if !into_root.is_finite() || !middle.is_finite() || !half.is_finite() || seen < 1e-3 {
        return None;
    }
    let (fill, stroke) = paint.on(figure == Figure::Line);
    let path = match figure {
        Figure::Rectangle => rect_path(-size, size * 2.0),
        Figure::Ellipse => ellipse_path(Vec2::ZERO, size),
        Figure::Line => vec![PathCmd::MoveTo(-half), PathCmd::LineTo(half)],
    };
    let shape = Shape::single(mapped(path, |p| into_root.matrix2 * p), fill, stroke);
    add_on_top(project, comp, id, figure.name(), middle, NodeKind::Shape(shape))
}

/// `path` with each of its points and control points through `to`.
pub(crate) fn mapped(path: Vec<PathCmd>, to: impl Fn(Vec2) -> Vec2) -> Vec<PathCmd> {
    path.into_iter()
        .map(|cmd| match cmd {
            PathCmd::MoveTo(p) => PathCmd::MoveTo(to(p)),
            PathCmd::LineTo(p) => PathCmd::LineTo(to(p)),
            PathCmd::QuadTo(c, p) => PathCmd::QuadTo(to(c), to(p)),
            PathCmd::CubicTo(a, b, p) => PathCmd::CubicTo(to(a), to(b), to(p)),
            PathCmd::Close => PathCmd::Close,
        })
        .collect()
}

/// What the pen's paths are named.
pub(crate) const PATH_NAME: &str = "Path";

/// A point the pen placed (DE-2), and its handles, each as far as it
/// reaches from the point: zero for none.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PenPoint {
    pub at: Vec2,
    /// The handle on the edge that arrives.
    pub before: Vec2,
    /// The handle on the edge that leaves.
    pub after: Vec2,
}

impl PenPoint {
    /// The edge from here to `to`, as a cubic.
    pub fn edge(&self, to: &PenPoint) -> [Vec2; 4] {
        [self.at, self.at + self.after, to.at + to.before, to.at]
    }

    /// Whether the edge to `to` is straight: neither has a handle on it.
    fn straight(&self, to: &PenPoint) -> bool {
        self.after == Vec2::ZERO && to.before == Vec2::ZERO
    }
}

/// The edges between `points` in order, and back to the first if `closed`.
fn pen_edges(points: &[PenPoint], closed: bool) -> impl Iterator<Item = (&PenPoint, &PenPoint)> {
    let back = points.last().zip(points.first()).filter(|_| closed && points.len() > 1);
    points.windows(2).map(|w| (&w[0], &w[1])).chain(back)
}

/// The path through `points`, in their own coordinates.
pub fn pen_path(points: &[PenPoint], closed: bool) -> Vec<PathCmd> {
    let mut path: Vec<PathCmd> = points.first().map(|p| PathCmd::MoveTo(p.at)).into_iter().collect();
    let edges = points.len().saturating_sub(1);
    for (i, (from, to)) in pen_edges(points, closed).enumerate() {
        match from.edge(to) {
            // `Close` draws a straight edge back by itself.
            [_, _, _, p] if from.straight(to) => path.extend((i < edges).then_some(PathCmd::LineTo(p))),
            [_, a, b, p] => path.push(PathCmd::CubicTo(a, b, p)),
        }
    }
    if closed && edges > 0 {
        path.push(PathCmd::Close);
    }
    path
}

/// The box around the curves through `points` themselves, not their
/// handles: its two corners.
fn pen_bounds(points: &[PenPoint], closed: bool) -> Option<(Vec2, Vec2)> {
    let turns = pen_edges(points, closed).flat_map(|(from, to)| {
        let p = from.edge(to);
        // Where the curve stops going one way along an axis: the roots of
        // its derivative, a t² + b t + c.
        let (a, b, c) = (p[3] - p[0] + 3.0 * (p[1] - p[2]), 2.0 * (p[0] - 2.0 * p[1] + p[2]), p[1] - p[0]);
        let axes = [(a.x, b.x, c.x), (a.y, b.y, c.y)];
        axes.into_iter().flat_map(|(a, b, c)| roots(a, b, c)).map(move |t| outline::along(p, t))
    });
    points.iter().map(|p| p.at).chain(turns).fold(None, |bounds, p| {
        let (min, max) = bounds.unwrap_or((p, p));
        Some((min.min(p), max.max(p)))
    })
}

/// Where a t² + b t + c is zero between 0 and 1. The form that divides by
/// the larger term stays exact as `a` goes to nothing.
fn roots(a: f32, b: f32, c: f32) -> impl Iterator<Item = f32> {
    let q = -0.5 * (b + (b * b - 4.0 * a * c).sqrt().copysign(b));
    // No real root, or a division by zero, isn't within 0 to 1 either.
    [q / a, c / q].into_iter().filter(|t| *t > 0.0 && *t < 1.0)
}

/// Whether `points` and their handles all lie on one line, so a path
/// through them encloses nothing.
fn pen_flat(points: &[PenPoint]) -> bool {
    let Some(first) = points.first() else { return true };
    let all = || points.iter().flat_map(|p| [p.at, p.at + p.before, p.at + p.after]).map(|p| p - first.at);
    let far = all().max_by(|a, b| a.length_squared().total_cmp(&b.length_squared())).unwrap_or_default();
    let along = far.normalize_or_zero();
    all().all(|p| along.perp_dot(p).abs() < 1e-3)
}

/// Draws the pen's path through `points` (in stage coordinates), open or
/// back to the first, as new node `id` of `comp`: "Path", placed as
/// [`draw_shape`] places a figure, about the middle of its curves.
///
/// An open path has only the stroke, as a line does, and so does a closed
/// one that encloses nothing. `None` if there'd be nothing to see, without
/// that composition, or if `id` is taken.
pub fn draw_path(
    project: &Project,
    comp: CompId,
    id: NodeId,
    points: &[PenPoint],
    closed: bool,
    into_root: Affine2,
    paint: &DrawPaint,
) -> Option<Command> {
    let (min, max) = pen_bounds(points, closed)?;
    let middle = min + (max - min) / 2.0;
    let at = into_root.transform_point2(middle);
    let finite = points.iter().all(|p| p.at.is_finite() && p.before.is_finite() && p.after.is_finite());
    if !finite || !into_root.is_finite() || !at.is_finite() || (max - min).max_element() < 1e-3 {
        return None;
    }
    let (fill, stroke) = paint.on(!closed || pen_flat(points));
    let path = mapped(pen_path(points, closed), |p| into_root.matrix2 * (p - middle));
    add_on_top(project, comp, id, PATH_NAME, at, NodeKind::Shape(Shape::single(path, fill, stroke)))
}

/// Edits the points of shape `node` (DE-4), and the relief made from them:
/// a `SetNodeKind`, or `None` if nothing changes or it isn't a shape. A
/// drawing isn't animated, so there's no playhead in it.
pub fn edit_points(project: &Project, comp: CompId, node: NodeId, edit: &PointEdit) -> Option<Command> {
    let NodeKind::Shape(shape) = &project.compositions.get(&comp)?.nodes.get(&node)?.kind else {
        return None;
    };
    let kind = Box::new(NodeKind::Shape(outline::edited(shape, edit)?));
    Some(Command::SetNodeKind { comp, node, kind })
}

/// Gives path `path` of shape `node` the solid fill `color` (DE-6), keeping
/// its stroke, material, and the shape's relief: a `SetNodeKind`, or `None`
/// if it has that fill already, or there's no such path.
pub fn fill_path(
    project: &Project,
    comp: CompId,
    node: NodeId,
    path: usize,
    color: Color,
) -> Option<Command> {
    let NodeKind::Shape(shape) = &project.compositions.get(&comp)?.nodes.get(&node)?.kind else {
        return None;
    };
    // As files keep it: 8 bits a channel.
    let has = |c: &Color| c.to_rgba8() == color.to_rgba8();
    if matches!(&shape.paths.get(path)?.fill, Some(Paint::Solid(c)) if has(c)) {
        return None;
    }
    let mut shape = shape.clone();
    shape.paths[path].fill = Some(Paint::Solid(color));
    Some(Command::SetNodeKind { comp, node, kind: Box::new(NodeKind::Shape(shape)) })
}

/// Removes `nodes` of composition `comp`, each with its subtree and its
/// tracks. The root stays, and so do locked nodes (by their own lock or an
/// ancestor's). A lock inside a group doesn't keep the group. `None` if
/// there's nothing to remove.
pub fn remove_nodes(project: &Project, comp: CompId, nodes: &[NodeId]) -> Option<Command> {
    let composition = project.compositions.get(&comp)?;
    let flags = editor::effective(composition);
    let mut commands = Vec::new();
    // Down from the root, so a node goes with its topmost removed ancestor
    // and never again by itself.
    let mut stack = vec![composition.root];
    while let Some(id) = stack.pop() {
        let removable = id != composition.root && flags.get(&id).is_some_and(|f| !f.locked);
        if removable && nodes.contains(&id) {
            commands.push(Command::RemoveNode { comp, node: id });
        } else if let Some(node) = composition.nodes.get(&id) {
            stack.extend(&node.children);
        }
    }
    batch(commands)
}

/// One command for several: `None` for none, the command itself for one.
pub(crate) fn batch(mut commands: Vec<Command>) -> Option<Command> {
    match commands.len() {
        0 => None,
        1 => commands.pop(),
        _ => Some(Command::Batch(commands)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::animation::Ease;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{Asset, AssetId, AssetKind};

    fn at(secs: i64) -> At {
        At { anim: None, clock: Time::from_secs(secs) }
    }

    /// Applies `command`, checks its inverse restores the project exactly,
    /// and returns the edited project.
    fn applied(project: &Project, command: &Command) -> Project {
        let mut edited = project.clone();
        let inverse = command.apply(&mut edited).unwrap();
        let mut undone = edited.clone();
        inverse.apply(&mut undone).unwrap();
        assert_eq!(&undone, project, "the inverse restores it");
        edited
    }

    fn rest(project: &Project, node: NodeId) -> Vec2 {
        project.compositions[&STAGE].nodes[&node].rest.transform.position
    }

    #[test]
    fn a_placed_light_goes_on_top_of_the_root_where_it_was_put() {
        let project = sample::bounce();
        let id = NodeId::from_raw(0x11647);
        let light = new_light(Vec2::new(550.0, 400.0));
        assert_eq!((light.radius, light.height, light.intensity), (100.0, 50.0, 1.0));
        let command = place_light(&project, STAGE, id, Vec2::new(30.0, 40.0), light).unwrap();
        let edited = applied(&project, &command);
        let stage = &edited.compositions[&STAGE];
        assert_eq!(stage.nodes[&stage.root].children.last(), Some(&id), "on top");
        let node = &stage.nodes[&id];
        assert_eq!(node.name, "Light");
        assert_eq!(node.kind, NodeKind::Light(light));
        assert_eq!(rest(&edited, id), Vec2::new(30.0, 40.0));
        assert_eq!(place_light(&edited, STAGE, id, Vec2::ZERO, light), None, "the id is taken");
        assert_eq!(place_light(&edited, CompId::from_raw(1), NodeId::from_raw(2), Vec2::ZERO, light), None);
    }

    #[test]
    fn a_placed_text_goes_on_top_and_undoes_exactly() {
        let mut project = sample::bounce();
        let (id, font) = (NodeId::from_raw(0x7e87), AssetId::from_raw(0xf0));
        let asset = Asset { name: "Sans".into(), path: "sans.ttf".into(), kind: AssetKind::Font };
        project.assets.insert(font, asset);
        let text = Text::new("Text", font, 27.0, Color::BLACK);
        let command = place_text(&project, STAGE, id, Vec2::new(30.0, 40.0), text.clone()).unwrap();
        let edited = applied(&project, &command);
        let stage = &edited.compositions[&STAGE];
        assert_eq!(stage.nodes[&stage.root].children.last(), Some(&id), "on top");
        assert_eq!((stage.nodes[&id].name.as_str(), &stage.nodes[&id].kind), ("Text", &NodeKind::Text(text)));
        assert_eq!(rest(&edited, id), Vec2::new(30.0, 40.0));
    }

    #[test]
    fn removing_nodes_takes_their_subtrees_once_and_undoes_exactly() {
        let mut project = sample::bounce();
        let (group, lamp) = (NodeId::from_raw(0x6709), NodeId::from_raw(0x1a39));
        let light = NodeKind::Light(new_light(Vec2::splat(100.0)));
        for (parent, id, kind) in [(STAGE_ROOT, group, NodeKind::Group), (group, lamp, light)] {
            let node = Box::new(Node::new("New", kind));
            Command::AddNode { comp: STAGE, parent, index: 0, id, node }.apply(&mut project).unwrap();
        }
        let left = |project: &Project, nodes: &[NodeId]| {
            let edited = applied(project, &remove_nodes(project, STAGE, nodes).unwrap());
            edited.compositions[&STAGE].nodes.keys().copied().collect::<Vec<_>>()
        };
        // The synced ball is animated: its tracks go and come back with it.
        let after = left(&project, &[lamp, SYNCED_BALL, group]);
        assert!([lamp, SYNCED_BALL, group].iter().all(|n| !after.contains(n)), "{after:?}");
        assert!([STAGE_ROOT, GROUND, FREE_BALL, EYES].iter().all(|n| after.contains(n)), "{after:?}");

        let nodes = &mut project.compositions.get_mut(&STAGE).unwrap().nodes;
        nodes.get_mut(&lamp).unwrap().editor.locked = true;
        assert_eq!(remove_nodes(&project, STAGE, &[lamp]), None, "locked");
        assert!(!left(&project, &[group]).contains(&lamp), "goes with its group");
        let nodes = &mut project.compositions.get_mut(&STAGE).unwrap().nodes;
        nodes.get_mut(&lamp).unwrap().editor.locked = false;
        nodes.get_mut(&group).unwrap().editor.locked = true;
        assert_eq!(remove_nodes(&project, STAGE, &[lamp, group]), None, "locked with its group");
        assert!(left(&project, &[group, GROUND]).contains(&group), "the rest still go");

        assert_eq!(remove_nodes(&project, STAGE, &[STAGE_ROOT, NodeId::from_raw(1)]), None);
        assert_eq!(remove_nodes(&project, STAGE, &[]), None);
    }

    #[test]
    fn point_edits_are_one_command_with_an_exact_inverse() {
        let project = sample::lit();
        let point = outline::PointId { path: 0, contour: 0, point: 0 };
        let edit = PointEdit::Move { points: vec![point], delta: Vec2::new(3.3, -1.7) };
        let command = edit_points(&project, STAGE, GROUND, &edit).unwrap();
        let mut after = project.clone();
        let undo = command.apply(&mut after).unwrap();
        assert_ne!(after, project);
        undo.apply(&mut after).unwrap();
        assert_eq!(after, project);
        assert_eq!(edit_points(&project, STAGE, project.compositions[&STAGE].root, &edit), None);
    }

    #[test]
    fn a_bucket_fills_one_path_and_undoes_exactly() {
        let mut project = sample::bounce();
        let ground = project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap();
        let NodeKind::Shape(shape) = &mut ground.kind else { panic!() };
        // A second path: an outline with no fill.
        let outline = rect_path(Vec2::ZERO, Vec2::splat(10.0));
        let stroke = Some(Stroke::solid(Color::BLACK, 2.0));
        shape.paths.push(backstage_core::StyledPath::new(outline, None, stroke));
        let before = shape.clone();
        let red = Color::rgb8(0xff, 0, 0);
        let command = fill_path(&project, STAGE, GROUND, 1, red).unwrap();
        let mut after = project.clone();
        let inverse = command.apply(&mut after).unwrap();
        let mut expected = before;
        expected.paths[1].fill = Some(Paint::Solid(red));
        assert_eq!(after.compositions[&STAGE].nodes[&GROUND].kind, NodeKind::Shape(expected));
        assert_eq!(fill_path(&after, STAGE, GROUND, 1, red), None, "it has it already");
        inverse.apply(&mut after).unwrap();
        assert_eq!(after, project);

        assert_eq!(fill_path(&project, STAGE, GROUND, 2, red), None, "no such path");
        assert_eq!(fill_path(&project, STAGE, FREE_BALL, 0, red), None, "not a shape");
    }

    #[test]
    fn new_lights_get_names_no_node_has() {
        let mut project = sample::bounce();
        let light = new_light(Vec2::splat(100.0));
        for (n, expected) in [(1, "Light"), (2, "Light 2"), (3, "Light 3")] {
            let command =
                place_light(&project, STAGE, NodeId::from_raw(0x11640 + n), Vec2::ZERO, light).unwrap();
            command.apply(&mut project).unwrap();
            let names: Vec<_> =
                project.compositions[&STAGE].nodes.values().map(|n| n.name.as_str()).collect();
            assert!(names.contains(&expected), "{names:?}");
        }
        // A gap is filled first.
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.get_mut(&NodeId::from_raw(0x11642)).unwrap().name = "Lamp".into();
        assert_eq!(new_name(&project.compositions[&STAGE], "Light"), "Light 2");
    }

    #[test]
    fn a_figure_spans_the_drag_whichever_way_it_goes() {
        let from = Vec2::new(100.0, 50.0);
        for (x, y) in [(40.0, 20.0), (-40.0, 20.0), (40.0, -20.0), (-40.0, -20.0)] {
            let drag = Vec2::new(x, y);
            let ends = |figure: Figure, even, centered| figure.stretch(from, from + drag, even, centered);
            assert_eq!(ends(Figure::Rectangle, false, false), (from, from + drag));
            assert_eq!(ends(Figure::Rectangle, false, true), (from - drag, from + drag));
            let square = Vec2::new(40f32.copysign(x), 40f32.copysign(y));
            assert_eq!(ends(Figure::Ellipse, true, false), (from, from + square));
            assert_eq!(ends(Figure::Ellipse, true, true), (from - square, from + square));
            assert_eq!(ends(Figure::Line, true, false), (from, from + square), "26.6° is nearer 45°");
        }
        let line = |x, y| Figure::Line.stretch(Vec2::ZERO, Vec2::new(x, y), true, false).1;
        assert_eq!(line(40.0, -16.0), Vec2::new(40.0, 0.0), "flat");
        assert_eq!(line(10.0, -40.0), Vec2::new(0.0, -40.0), "upright");
    }

    #[test]
    fn a_drawn_shape_is_one_node_around_its_own_middle() {
        let project = sample::bounce();
        let id = NodeId::from_raw(0x11647);
        let (red, blue) = (Color::rgb8(0xff, 0, 0), Color::rgb8(0, 0, 0xff));
        let paint = DrawPaint { fill: red, filled: true, stroke: blue, outlined: true, width: 3.0 };
        let draw = |project: &Project, figure, ends| {
            draw_shape(project, STAGE, id, figure, ends, Affine2::IDENTITY, &paint)
        };
        let (fill, stroke) = (Some(Paint::Solid(red)), Some(Stroke::solid(blue, 3.0)));
        // Right to left and upwards, which is the same box.
        let ends = (Vec2::new(110.0, 80.0), Vec2::new(70.0, 60.0));
        let half = Vec2::new(20.0, 10.0);
        let line = vec![PathCmd::MoveTo(half), PathCmd::LineTo(-half)];
        for (figure, shape) in [
            (Figure::Rectangle, Shape::rect(-half, half * 2.0, fill.clone(), stroke.clone())),
            (Figure::Ellipse, Shape::ellipse(Vec2::ZERO, half, fill, stroke.clone())),
            (Figure::Line, Shape::single(line, None, stroke)),
        ] {
            let edited = applied(&project, &draw(&project, figure, ends).unwrap());
            let stage = &edited.compositions[&STAGE];
            assert_eq!(stage.nodes[&stage.root].children.last(), Some(&id), "on top");
            assert_eq!(rest(&edited, id), Vec2::new(90.0, 70.0));
            assert_eq!(stage.nodes[&id].kind, NodeKind::Shape(shape));
            assert_eq!(stage.nodes[&id].name, figure.name());
            assert_eq!(new_name(stage, figure.name()), format!("{} 2", figure.name()));
            assert_eq!(draw(&edited, figure, ends), None, "the id is taken");
        }
    }

    #[test]
    fn nothing_drawn_is_invisible() {
        let project = sample::bounce();
        let draw = |figure, to, paint: &DrawPaint| {
            let (ends, id) = ((Vec2::ZERO, to), NodeId::from_raw(0x11647));
            match draw_shape(&project, STAGE, id, figure, ends, Affine2::IDENTITY, paint)? {
                Command::AddNode { node, .. } => match node.kind {
                    NodeKind::Shape(shape) => {
                        Some((shape.paths[0].fill.clone(), shape.paths[0].stroke.clone()))
                    }
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            }
        };
        let red = Color::rgb8(0xff, 0, 0);
        let filled = DrawPaint { stroke: red, outlined: false, width: 9.0, ..DrawPaint::default() };
        let bare = DrawPaint { filled: false, ..filled };
        let to = Vec2::new(10.0, 10.0);
        assert_eq!(draw(Figure::Rectangle, to, &filled), Some((Some(Paint::Solid(filled.fill)), None)));
        assert_eq!(draw(Figure::Rectangle, to, &bare), Some((None, Some(Stroke::solid(Color::BLACK, 1.0)))));
        // A line is all stroke, so it always has the current one.
        assert_eq!(draw(Figure::Line, to, &filled), Some((None, Some(Stroke::solid(red, 9.0)))));
        for width in [0.0, -2.0, f32::NAN, f32::INFINITY] {
            let odd = DrawPaint { width, ..filled };
            assert_eq!(draw(Figure::Line, to, &odd), Some((None, Some(Stroke::solid(red, 1.0)))), "{width}");
        }
        // A box with no width is nothing; a flat line is a line.
        let flat = Vec2::new(10.0, 0.0);
        assert_eq!(draw(Figure::Rectangle, flat, &filled), None);
        assert_eq!(draw(Figure::Ellipse, flat, &filled), None);
        assert!(draw(Figure::Line, flat, &filled).is_some());
        assert_eq!(draw(Figure::Line, Vec2::ZERO, &filled), None);
        assert_eq!(draw(Figure::Line, Vec2::splat(f32::MAX) * 2.0, &filled), None, "nowhere");
    }

    fn corner(x: f32, y: f32) -> PenPoint {
        PenPoint { at: Vec2::new(x, y), ..Default::default() }
    }

    #[test]
    fn a_pen_path_is_one_node_around_its_curves() {
        let project = sample::bounce();
        let id = NodeId::from_raw(0x11647);
        let world = Affine2::from_scale_angle_translation(Vec2::new(1.3, 0.5), 0.4, Vec2::new(20.0, -7.0));
        let red = Color::rgb8(0xff, 0, 0);
        let paint = DrawPaint { fill: red, width: 3.0, ..DrawPaint::default() };
        let stroke = Some(Stroke::solid(paint.stroke, 3.0));
        // Up to a rounded top and down again: the curve rises 30 of its
        // handles' 40.
        let mut points = [corner(0.0, 0.0), corner(20.0, 0.0), corner(20.0, 60.0)];
        (points[0].after, points[1].before) = (Vec2::new(0.0, -40.0), Vec2::new(0.0, -40.0));
        for (closed, middle, fill) in
            [(false, Vec2::new(10.0, 15.0), None), (true, Vec2::new(10.0, 15.0), Some(Paint::Solid(red)))]
        {
            let command = draw_path(&project, STAGE, id, &points, closed, world.inverse(), &paint).unwrap();
            let mut edited = applied(&project, &command);
            let stage = &edited.compositions[&STAGE];
            assert_eq!(stage.nodes[&stage.root].children.last(), Some(&id), "on top");
            assert_eq!(stage.nodes[&id].name, "Path");
            let at = rest(&edited, id);
            assert!(world.transform_point2(at).abs_diff_eq(middle, 1e-3), "{at}");
            let NodeKind::Shape(shape) = &stage.nodes[&id].kind else { panic!() };
            assert_eq!((&shape.paths[0].fill, &shape.paths[0].stroke), (&fill, &stroke));
            // Where it was drawn, whatever the root does.
            let drawn = mapped(shape.paths[0].path.clone(), |p| world.transform_point2(at + p));
            let expected = pen_path(&points, closed);
            assert_eq!(drawn.len(), expected.len());
            for (d, e) in drawn.iter().zip(&expected) {
                match (d, e) {
                    (PathCmd::CubicTo(a, b, p), PathCmd::CubicTo(c, d, q)) => {
                        assert!([(a, c), (b, d), (p, q)].iter().all(|(a, b)| a.abs_diff_eq(**b, 1e-3)));
                    }
                    (PathCmd::MoveTo(p), PathCmd::MoveTo(q)) | (PathCmd::LineTo(p), PathCmd::LineTo(q)) => {
                        assert!(p.abs_diff_eq(*q, 1e-3), "{drawn:?}");
                    }
                    _ => assert_eq!((d, e), (&PathCmd::Close, &PathCmd::Close)),
                }
            }
            command.apply(&mut project.clone()).unwrap().apply(&mut edited).unwrap();
            assert_eq!(edited, project, "undone exactly");
        }
    }

    #[test]
    fn a_pen_paths_edges_are_as_its_handles_say() {
        let (a, b) = (corner(0.0, 0.0), corner(10.0, 0.0));
        let line = PathCmd::LineTo(b.at);
        assert_eq!(pen_path(&[], true), []);
        assert_eq!(pen_path(&[a], true), [PathCmd::MoveTo(a.at)]);
        assert_eq!(pen_path(&[a, b], false), [PathCmd::MoveTo(a.at), line]);
        assert_eq!(pen_path(&[a, b], true), [PathCmd::MoveTo(a.at), line, PathCmd::Close]);
        let up = Vec2::new(0.0, -5.0);
        // The handle before the first point is the closing edge's.
        let bent = PenPoint { before: up, ..a };
        let back = PathCmd::CubicTo(b.at, up, a.at);
        assert_eq!(pen_path(&[bent, b], false), [PathCmd::MoveTo(a.at), line]);
        assert_eq!(pen_path(&[bent, b], true), [PathCmd::MoveTo(a.at), line, back, PathCmd::Close]);
    }

    #[test]
    fn no_pen_path_is_invisible() {
        let project = sample::bounce();
        let draw = |points: &[PenPoint], closed, paint: &DrawPaint| {
            let id = NodeId::from_raw(0x11647);
            match draw_path(&project, STAGE, id, points, closed, Affine2::IDENTITY, paint)? {
                Command::AddNode { node, .. } => match node.kind {
                    NodeKind::Shape(s) => Some((s.paths[0].fill.is_some(), s.paths[0].stroke.clone())),
                    other => panic!("{other:?}"),
                },
                other => panic!("{other:?}"),
            }
        };
        let filled = DrawPaint { outlined: false, width: 9.0, ..DrawPaint::default() };
        let stroke = || Some(Stroke::solid(filled.stroke, 9.0));
        let bend = [corner(0.0, 0.0), corner(10.0, 10.0), corner(0.0, 20.0)];
        let flat = [corner(0.0, 0.0), corner(10.0, 10.0), corner(20.0, 20.0)];
        assert_eq!(draw(&bend, true, &filled), Some((true, None)));
        assert_eq!(draw(&bend, false, &filled), Some((false, stroke())), "open: a line");
        assert_eq!(draw(&flat, true, &filled), Some((false, stroke())), "encloses nothing");
        let bare = DrawPaint { filled: false, ..filled };
        assert_eq!(draw(&bend, true, &bare), Some((false, Some(Stroke::solid(Color::BLACK, 1.0)))));
        assert_eq!(draw(&[], false, &filled), None);
        assert_eq!(draw(&bend[..1], false, &filled), None, "a lone point");
        assert_eq!(draw(&[bend[0], bend[0]], true, &filled), None, "no length");
        assert_eq!(draw(&[bend[0], corner(f32::NAN, 0.0)], false, &filled), None);
        assert_eq!(draw(&[bend[0], corner(f32::INFINITY, 0.0)], false, &filled), None);
    }

    /// Under a root that's turned and unevenly scaled, a square drawn on
    /// the stage is still that square there.
    #[test]
    fn a_square_is_square_under_any_root() {
        let project = sample::bounce();
        let id = NodeId::from_raw(0x11647);
        let world = Affine2::from_scale_angle_translation(Vec2::new(1.3, 0.5), 0.4, Vec2::new(20.0, -7.0));
        let (from, to) = Figure::Rectangle.stretch(Vec2::ZERO, Vec2::new(10.0, 20.0), true, false);
        let paint = DrawPaint::default();
        let command = draw_shape(&project, STAGE, id, Figure::Rectangle, (from, to), world.inverse(), &paint);
        let edited = applied(&project, &command.unwrap());
        let NodeKind::Shape(shape) = &edited.compositions[&STAGE].nodes[&id].kind else { panic!() };
        let at = rest(&edited, id);
        let corners: Vec<Vec2> = shape.paths[0]
            .path
            .iter()
            .filter_map(|cmd| match cmd {
                PathCmd::MoveTo(p) | PathCmd::LineTo(p) => Some(world.transform_point2(at + *p)),
                _ => None,
            })
            .collect();
        for (corner, (x, y)) in corners.iter().zip([(0.0, 0.0), (20.0, 0.0), (20.0, 20.0), (0.0, 20.0)]) {
            assert!(corner.abs_diff_eq(Vec2::new(x, y), 1e-3), "{corners:?}");
        }
        assert_eq!(corners.len(), 4);
    }

    #[test]
    fn unanimated_nodes_move_their_rest_values() {
        let project = sample::bounce();
        let command = move_nodes(&project, STAGE, &at(0), &[GROUND], Vec2::new(10.0, -5.0)).unwrap();
        assert!(matches!(command, Command::SetRest { node: GROUND, .. }), "{command:?}");
        let edited = applied(&project, &command);
        assert_eq!(rest(&edited, GROUND), rest(&project, GROUND) + Vec2::new(10.0, -5.0));
        assert_eq!(move_nodes(&project, STAGE, &at(0), &[GROUND], Vec2::ZERO), None, "nothing to do");
    }

    #[test]
    fn animated_properties_get_a_key_at_the_playhead() {
        // The synced ball's X is keyed 0 s → 4 s on `main`; its Y isn't.
        let project = sample::bounce();
        let playhead = at(1);
        let command = move_nodes(&project, STAGE, &playhead, &[SYNCED_BALL], Vec2::new(10.0, 20.0)).unwrap();
        let Command::Batch(parts) = &command else { panic!("{command:?}") };
        let [Command::SetKey { property: Property::X, key, anim, .. }, Command::SetRest { rest, .. }] =
            &parts[..]
        else {
            panic!("{parts:?}")
        };
        assert_eq!((*anim, key.at, key.ease), (STAGE_MAIN, Time::from_secs(1), Ease::Linear), "a new key");
        let before =
            evaluate_from(&project, &playhead.state(STAGE), STAGE, playhead.clock).nodes[&SYNCED_BALL];
        assert_eq!(key.value, Value::Number(before.props.transform.position.x + 10.0), "from where it is");
        assert_eq!(rest.transform.position.y, rest_y(&project) + 20.0);

        let edited = applied(&project, &command);
        let after = evaluate_from(&edited, &playhead.state(STAGE), STAGE, playhead.clock).nodes[&SYNCED_BALL];
        let moved = after.props.transform.position - before.props.transform.position;
        assert!(moved.abs_diff_eq(Vec2::new(10.0, 20.0), 1e-3), "it lands where it was dragged: {moved}");
    }

    fn rest_y(project: &Project) -> f32 {
        rest(project, SYNCED_BALL).y
    }

    #[test]
    fn a_key_already_at_the_playhead_keeps_its_ease() {
        // At 0 s the synced ball has a key, eased in and out.
        let project = sample::bounce();
        let values = [(Property::X, Value::Number(50.0))];
        let command = set_values(&project, STAGE, &at(0), SYNCED_BALL, &values).unwrap();
        let Command::SetKey { key, .. } = command else { panic!("{command:?}") };
        let track =
            project.compositions[&STAGE].animations[&STAGE_MAIN].track(SYNCED_BALL, Property::X).unwrap();
        assert_eq!((key.at, key.ease), (Time::ZERO, track.keys[0].ease));
        assert_ne!(key.ease, Ease::Linear);
        let same = [(Property::X, track.keys[0].value)];
        assert_eq!(set_values(&project, STAGE, &at(0), SYNCED_BALL, &same), None, "unchanged");
    }

    #[test]
    fn props_at_the_playhead_are_what_evaluate_has() {
        for project in [sample::bounce(), sample::lit()] {
            for (&comp, composition) in &project.compositions {
                let anims: Vec<_> = composition.animations.keys().map(|&a| Some(a)).chain([None]).collect();
                for (anim, tenths) in anims.into_iter().flat_map(|a| (0..60).map(move |t| (a, t))) {
                    let at = At { anim, clock: Time::from_ratio(tenths, 10) };
                    let scene = evaluate_from(&project, &at.state(comp), comp, at.clock);
                    for (&node, state) in &scene.nodes {
                        assert_eq!(at.props(composition, node), Some(state.props), "{node:?} at {at:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn an_animation_the_composition_lacks_keys_nothing() {
        let project = sample::bounce();
        let elsewhere = At { anim: Some(AnimId::from_raw(1)), clock: Time::from_secs(1) };
        let command =
            set_values(&project, STAGE, &elsewhere, SYNCED_BALL, &[(Property::X, Value::Number(5.0))]);
        assert!(matches!(command, Some(Command::SetRest { .. })), "{command:?}");
    }

    /// The sample with the stage's root group transformed by `transform`.
    fn with_root(transform: impl FnOnce(&mut backstage_core::geom::Transform)) -> Project {
        let mut project = sample::bounce();
        let comp = project.compositions.get_mut(&STAGE).unwrap();
        transform(&mut comp.nodes.get_mut(&STAGE_ROOT).unwrap().rest.transform);
        project
    }

    #[test]
    fn the_delta_is_mapped_into_the_parents_space() {
        let scaled = with_root(|t| t.scale = Vec2::splat(2.0));
        let command = move_nodes(&scaled, STAGE, &at(0), &[GROUND], Vec2::new(10.0, 4.0)).unwrap();
        let moved = rest(&applied(&scaled, &command), GROUND) - rest(&scaled, GROUND);
        assert!(moved.abs_diff_eq(Vec2::new(5.0, 2.0), 1e-4), "halved inside a 2× group: {moved}");

        // Turned 90° clockwise (y down): stage right is the group's up.
        let turned = with_root(|t| t.rotation = 90.0);
        let command = move_nodes(&turned, STAGE, &at(0), &[GROUND], Vec2::new(10.0, 0.0)).unwrap();
        let moved = rest(&applied(&turned, &command), GROUND) - rest(&turned, GROUND);
        assert!(moved.abs_diff_eq(Vec2::new(0.0, -10.0), 1e-4), "the axes swap: {moved}");

        let flat = with_root(|t| t.scale = Vec2::new(1.0, 0.0));
        assert_eq!(move_nodes(&flat, STAGE, &at(0), &[GROUND], Vec2::ONE), None, "scaled to nothing");
    }

    #[test]
    fn several_nodes_move_in_one_batch_and_children_follow_their_parent() {
        let project = sample::bounce();
        let delta = Vec2::new(3.0, 0.0);
        let command = move_nodes(&project, STAGE, &at(0), &[GROUND, FREE_BALL], delta).unwrap();
        let Command::Batch(parts) = &command else { panic!("{command:?}") };
        assert_eq!(parts.len(), 2);
        let edited = applied(&project, &command);
        assert_eq!(rest(&edited, GROUND), rest(&project, GROUND) + delta);
        assert_eq!(rest(&edited, FREE_BALL), rest(&project, FREE_BALL) + delta);

        // The root and a child: only the root moves (the child goes along).
        let command = move_nodes(&project, STAGE, &at(0), &[GROUND, STAGE_ROOT], delta).unwrap();
        assert!(matches!(command, Command::SetRest { node: STAGE_ROOT, .. }), "{command:?}");
    }

    /// The stage point a node's local point `q` is drawn at.
    fn drawn_at(project: &Project, node: NodeId, q: Vec2) -> Vec2 {
        evaluate_from(project, &at(0).state(STAGE), STAGE, Time::ZERO).nodes[&node].world.transform_point2(q)
    }

    // The ground is a 550 × 60 rect at (0, 340) in its own space.
    const TOP_LEFT: Vec2 = Vec2::new(0.0, 340.0);
    const BOTTOM_RIGHT: Vec2 = Vec2::new(550.0, 400.0);

    #[test]
    fn scaling_keeps_the_anchor_and_brings_the_handle_to_the_pointer() {
        for project in
            [sample::bounce(), with_root(|t| t.rotation = 30.0), with_root(|t| t.scale = Vec2::splat(2.0))]
        {
            let anchor = drawn_at(&project, GROUND, TOP_LEFT);
            let pointer = drawn_at(&project, GROUND, BOTTOM_RIGHT) + Vec2::new(40.0, 25.0);
            let command =
                scale_node(&project, STAGE, &at(0), GROUND, BOTTOM_RIGHT, TOP_LEFT, pointer, false).unwrap();
            let edited = applied(&project, &command);
            assert!(drawn_at(&edited, GROUND, TOP_LEFT).abs_diff_eq(anchor, 1e-2), "the anchor stays");
            assert!(drawn_at(&edited, GROUND, BOTTOM_RIGHT).abs_diff_eq(pointer, 1e-2), "the handle follows");
        }
    }

    #[test]
    fn edge_handles_scale_one_axis_and_shift_keeps_the_ratio() {
        let project = sample::bounce();
        let scale = |p: &Project| p.compositions[&STAGE].nodes[&GROUND].rest.transform.scale;
        // The right edge's middle, dragged right and down: only X changes.
        let (right, left) = (Vec2::new(550.0, 370.0), Vec2::new(0.0, 370.0));
        let command =
            scale_node(&project, STAGE, &at(0), GROUND, right, left, Vec2::new(825.0, 500.0), false).unwrap();
        let s = scale(&applied(&project, &command));
        assert!((s.x - 1.5).abs() < 1e-4 && s.y == 1.0, "{s}");

        let pointer = Vec2::new(600.0, 500.0);
        let command =
            scale_node(&project, STAGE, &at(0), GROUND, BOTTOM_RIGHT, TOP_LEFT, pointer, true).unwrap();
        let s = scale(&applied(&project, &command));
        assert!((s.x - s.y).abs() < 1e-5 && s.x > 1.0, "uniform: {s}");
    }

    #[test]
    fn scaling_about_the_pivot_keeps_the_position() {
        // The free ball's pivot is its origin, where its position puts it.
        let project = sample::bounce();
        let handle = Vec2::new(30.0, 30.0);
        let pointer = drawn_at(&project, FREE_BALL, Vec2::new(60.0, 60.0));
        let command =
            scale_node(&project, STAGE, &at(0), FREE_BALL, handle, Vec2::ZERO, pointer, false).unwrap();
        let edited = applied(&project, &command);
        let t = edited.compositions[&STAGE].nodes[&FREE_BALL].rest.transform;
        assert_eq!(t.position, project.compositions[&STAGE].nodes[&FREE_BALL].rest.transform.position);
        assert!(t.scale.abs_diff_eq(Vec2::splat(2.0), 1e-4), "{t:?}");
    }

    #[test]
    fn rotating_turns_about_the_pivot_and_snaps() {
        let project = sample::bounce();
        let pivot = drawn_at(&project, FREE_BALL, Vec2::ZERO);
        let rotation = |p: &Project| p.compositions[&STAGE].nodes[&FREE_BALL].rest.transform.rotation;
        // A quarter turn clockwise (y down): from the right to below.
        let (right, below) = (pivot + Vec2::new(50.0, 0.0), pivot + Vec2::new(0.0, 50.0));
        let command = rotate_node(&project, STAGE, &at(0), FREE_BALL, right, below, None).unwrap();
        let edited = applied(&project, &command);
        assert!((rotation(&edited) - 90.0).abs() < 1e-3, "{}", rotation(&edited));
        assert!(drawn_at(&edited, FREE_BALL, Vec2::ZERO).abs_diff_eq(pivot, 1e-3), "the pivot stays");

        // Four quarter turns come back around.
        let mut turned = project.clone();
        for _ in 0..4 {
            let command = rotate_node(&turned, STAGE, &at(0), FREE_BALL, right, below, None).unwrap();
            turned = applied(&turned, &command);
        }
        assert!(rotation(&turned).abs() < 1e-3, "{}", rotation(&turned));

        let a_bit = pivot + Vec2::new(50.0, 10.0); // about 11°
        let snapped = rotate_node(&project, STAGE, &at(0), FREE_BALL, right, a_bit, Some(15.0)).unwrap();
        assert_eq!(rotation(&applied(&project, &snapped)), 15.0);
        let unsnapped = rotate_node(&project, STAGE, &at(0), FREE_BALL, right, a_bit, None).unwrap();
        assert!((rotation(&applied(&project, &unsnapped)) - 11.31).abs() < 0.01);
    }

    #[test]
    fn handles_key_animated_properties_too() {
        // The synced ball's X is animated: scaling about a corner moves it,
        // so X gets a key while the scale changes its rest values.
        let project = sample::bounce();
        let pointer = drawn_at(&project, SYNCED_BALL, Vec2::splat(60.0));
        let command = scale_node(
            &project,
            STAGE,
            &at(1),
            SYNCED_BALL,
            Vec2::splat(30.0),
            Vec2::splat(-30.0),
            pointer,
            true,
        )
        .unwrap();
        let Command::Batch(parts) = &command else { panic!("{command:?}") };
        assert!(
            parts.iter().any(|c| matches!(c, Command::SetKey { property: Property::X, .. })),
            "{parts:?}"
        );
        applied(&project, &command);
    }

    #[test]
    fn several_nodes_turn_and_scale_together_as_one() {
        let project = sample::bounce();
        let nodes = [FREE_BALL, GROUND];
        let about = Vec2::new(300.0, 200.0);
        let command = transform_nodes(&project, STAGE, &at(0), &nodes, about, 90.0, 2.0).unwrap();
        let edited = applied(&project, &command);
        // Every point of every node lands where the same turn and scale
        // about `about` takes it: the pivot, and a point well away from it.
        let turn = Affine2::from_translation(about)
            * Affine2::from_scale_angle_translation(Vec2::splat(2.0), 90f32.to_radians(), Vec2::ZERO)
            * Affine2::from_translation(-about);
        for node in nodes {
            for q in [Vec2::ZERO, Vec2::new(30.0, -12.0)] {
                let before = drawn_at(&project, node, q);
                let after = drawn_at(&edited, node, q);
                assert!(after.abs_diff_eq(turn.transform_point2(before), 1e-2), "{node:?} {q}: {after}");
            }
        }
        assert_eq!(transform_nodes(&project, STAGE, &at(0), &nodes, about, 0.0, 1.0), None, "no change");
    }

    #[test]
    fn points_snap_to_the_nearest_grid_point() {
        assert_eq!(snap(Vec2::new(14.0, 16.0), 10.0), Vec2::new(10.0, 20.0));
        assert_eq!(snap(Vec2::new(-14.0, -16.0), 10.0), Vec2::new(-10.0, -20.0));
        assert_eq!(snap(Vec2::new(25.0, 0.4), 10.0), Vec2::new(30.0, 0.0), "halves round away from zero");
        assert_eq!(snap(Vec2::new(3.3, 4.4), 0.0), Vec2::new(3.3, 4.4), "no grid");
    }

    #[test]
    fn a_snapped_move_puts_the_pivot_on_the_grid() {
        let project = sample::bounce();
        // The free ball's pivot is at (400, 300), on the grid already.
        let d = snapped_move(&project, STAGE, &at(0), FREE_BALL, Vec2::new(13.0, 7.0), 10.0);
        assert_eq!(d, Vec2::new(10.0, 10.0));
        // Off the grid to start with: it lands on it.
        let mut off = project.clone();
        let ball = off.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap();
        ball.rest.transform.position = Vec2::new(403.0, 296.0);
        let d = snapped_move(&off, STAGE, &at(0), FREE_BALL, Vec2::new(13.0, 7.0), 10.0);
        assert_eq!(Vec2::new(403.0, 296.0) + d, Vec2::new(420.0, 300.0));
        assert_eq!(
            snapped_move(&project, STAGE, &at(0), FREE_BALL, Vec2::new(13.0, 7.0), 0.0),
            Vec2::new(13.0, 7.0)
        );
    }
}
