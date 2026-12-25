//! Combining shapes on request (DE-3): cutting one out of what's under it,
//! and joining, subtracting, and intersecting the shapes selected. One
//! shape stays, with its look, its place, and its animation, and the others'
//! outlines change its own. The curve work is in [`crate::region`].

use crate::carve::drawn_order;
use crate::command::Command;
use crate::edit::{At, mapped};
use crate::outline::{self, Contour, Outline, outline_mut};
use crate::region::{Failed, Op, Region};
use backstage_core::editor;
use backstage_core::eval::evaluate_from;
use backstage_core::id::{CompId, NodeId};
use backstage_core::node::NodeKind;
use backstage_core::project::Project;
use backstage_core::shape::{FillRule, PathCmd, Shape, StyledPath};
use glam::Affine2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combine {
    /// Each selected shape goes, and leaves a hole its shape in every
    /// filled shape under it in the same group.
    CutOut,
    /// The lowest selected shape grows by the others.
    Union,
    /// The others are cut from the lowest selected shape.
    Subtract,
    /// The lowest selected shape keeps only what all of them cover.
    Intersect,
}

/// The edit [`combine_shapes`] makes, and the shapes it changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Combined {
    pub command: Command,
    pub changed: Vec<NodeId>,
}

/// Why shapes can't be combined, as the status line says it (which has room
/// for about 40 letters).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CombineError {
    #[error("Select a shape to cut out")]
    Nothing,
    #[error("Select two or more shapes to combine")]
    One,
    #[error("No unlocked shape under it to cut")]
    NothingUnder,
    #[error("The shapes don't overlap")]
    Apart,
    /// One of several, which would be thrown away for nothing.
    #[error("{0} isn't over anything it can cut")]
    CutsNothing(String),
    #[error("Nothing would be left of {0}")]
    Gone(String),
    #[error("{0} isn't a shape")]
    NotAShape(String),
    #[error("{0} is locked")]
    Locked(String),
    #[error("{0} is hidden")]
    Hidden(String),
    #[error("{0} has no fill")]
    NoFill(String),
    #[error("{0} doesn't enclose anything")]
    Encloses(String),
    #[error("{0} is animated: this would lose it")]
    Animated(String),
    #[error("{0} has other nodes inside it")]
    HasChildren(String),
    #[error("{0} is scaled to nothing")]
    Flat(String),
    #[error("Couldn't work out the curves of {0}")]
    Curves(String),
}

/// Combines the shapes `nodes`, as they look at playhead `at`. Nothing
/// changes about the shapes that stay but the outlines of their fills, and
/// the relief made from those.
pub fn combine_shapes(
    project: &Project,
    comp: CompId,
    at: &At,
    nodes: &[NodeId],
    how: Combine,
) -> Result<Combined, CombineError> {
    use CombineError as E;
    let composition = project.compositions.get(&comp).ok_or(E::Nothing)?;
    let scene = evaluate_from(project, &at.state(comp), comp, at.clock);
    let flags = editor::effective(composition);
    let name = |id: NodeId| composition.nodes[&id].name.clone();
    let failed = |id: NodeId| move |Failed| E::Curves(composition.nodes[&id].name.clone());

    let order = drawn_order(composition);
    let mut picked = Vec::new();
    for (id, path) in order.iter().filter(|(id, _)| nodes.contains(id)) {
        let id = *id;
        let NodeKind::Shape(shape) = &composition.nodes[&id].kind else {
            return Err(E::NotAShape(name(id)));
        };
        let flags = flags.get(&id).copied().unwrap_or_default();
        if flags.locked {
            return Err(E::Locked(name(id)));
        }
        let state = scene.nodes.get(&id).filter(|s| s.props.visible && !flags.hidden);
        let world = state.ok_or_else(|| E::Hidden(name(id)))?.world;
        if flat(world) {
            return Err(E::Flat(name(id)));
        }
        picked.push(Picked { id, path: path.clone(), shape, world });
    }
    let cutters = match how {
        Combine::CutOut if picked.is_empty() => return Err(E::Nothing),
        Combine::CutOut => &picked[..],
        _ if picked.len() < 2 => return Err(E::One),
        _ => &picked[1..],
    };
    for cutter in cutters {
        if !composition.nodes[&cutter.id].children.is_empty() {
            return Err(E::HasChildren(name(cutter.id)));
        }
        if !cutter.encloses() {
            return Err(E::Encloses(name(cutter.id)));
        }
        // A cutter is thrown away; a shape that joins another isn't.
        if matches!(how, Combine::Union | Combine::Intersect) {
            for &above in cutter.path.iter().filter(|above| !picked[0].path.contains(above)) {
                if composition.animations.values().any(|a| a.tracks.iter().any(|t| t.node == above)) {
                    return Err(E::Animated(name(above)));
                }
            }
        }
    }

    // The cutters that cut something.
    let mut used = vec![false; cutters.len()];
    let mut commands = Vec::new();
    let mut changed = Vec::new();
    let mut change = |id: NodeId, shape: Shape| {
        let kind = Box::new(NodeKind::Shape(shape));
        commands.push(Command::SetNodeKind { comp, node: id, kind });
        changed.push(id);
    };
    if how == Combine::CutOut {
        for (place, (id, path)) in order.iter().enumerate() {
            let id = *id;
            let NodeKind::Shape(shape) = &composition.nodes[&id].kind else { continue };
            let flags = flags.get(&id).copied().unwrap_or_default();
            let Some(state) = scene.nodes.get(&id).filter(|s| s.props.visible) else { continue };
            if nodes.contains(&id) || flags.locked || flags.hidden || flat(state.world) {
                continue;
            }
            let mut cut = shape.clone();
            for (cutter, used) in cutters.iter().zip(&mut used) {
                // Beside this one, and drawn after it.
                let beside = cutter.path[..cutter.path.len() - 1] == path[..path.len() - 1];
                if beside && order[place + 1..].iter().any(|(above, _)| *above == cutter.id) {
                    let hole = cutter.region(state.world).map_err(failed(cutter.id))?;
                    *used |= cut_from(&mut cut, shape, &hole).map_err(failed(id))?;
                }
            }
            if cut != *shape {
                if unfilled(&cut) {
                    return Err(E::Gone(name(id)));
                }
                change(id, cut);
            }
        }
        if changed.is_empty() {
            return Err(E::NothingUnder);
        }
    } else {
        let body = &picked[0];
        if unfilled(body.shape) {
            return Err(E::NoFill(name(body.id)));
        }
        let mut shape = body.shape.clone();
        for (cutter, used) in cutters.iter().zip(&mut used) {
            let region = cutter.region(body.world).map_err(failed(cutter.id))?;
            let op = match how {
                Combine::Union => Op::Union,
                Combine::Intersect => Op::Intersect,
                Combine::Subtract | Combine::CutOut => {
                    *used = cut_from(&mut shape, body.shape, &region).map_err(failed(body.id))?;
                    continue;
                }
            };
            if let Some(next) = reshaped(&shape, &region, op).map_err(failed(body.id))? {
                shape = next;
            }
            if unfilled(&shape) {
                return Err(E::Apart);
            }
        }
        if unfilled(&shape) {
            return Err(E::Gone(name(body.id)));
        }
        if shape != *body.shape {
            change(body.id, shape);
        } else if how == Combine::Subtract {
            return Err(E::Apart);
        }
    }
    if matches!(how, Combine::CutOut | Combine::Subtract)
        && let Some(i) = used.iter().position(|used| !used)
    {
        return Err(E::CutsNothing(name(cutters[i].id)));
    }
    commands.extend(cutters.iter().map(|c| Command::RemoveNode { comp, node: c.id }));
    if changed.is_empty() {
        // Joined to one that covers it already.
        changed.push(picked[0].id);
    }
    Ok(Combined { command: Command::Batch(commands), changed })
}

/// A selected shape: the nodes from the root down to it, and where it is on
/// the stage.
pub(crate) struct Picked<'p> {
    pub id: NodeId,
    pub path: Vec<NodeId>,
    pub shape: &'p Shape,
    pub world: Affine2,
}

impl Picked<'_> {
    /// The paths that say what it covers: those with a fill, or in a shape
    /// with none, its closed outlines.
    fn covering(&self) -> impl Iterator<Item = (Vec<PathCmd>, FillRule)> {
        let filled = self.shape.paths.iter().any(|p| p.fill.is_some());
        self.shape.paths.iter().filter_map(move |p| match (filled, &p.fill) {
            (true, Some(_)) => Some((p.path.clone(), p.fill_rule)),
            (true, None) => None,
            (false, _) => {
                Some((Outline::of(&p.path).only(|c| c.closed() && !c.is_straight()).path(), p.fill_rule))
            }
        })
    }

    pub fn encloses(&self) -> bool {
        self.covering().any(|(path, _)| !path.is_empty())
    }

    /// What it covers, in the space of a shape at `world`.
    pub fn region(&self, world: Affine2) -> Result<Region, Failed> {
        let into = world.inverse() * self.world;
        let mut region = Region::default();
        for (path, rule) in self.covering() {
            let path = Region::of(&mapped(path, |p| into.transform_point2(p)), rule)?;
            region = region.combined(&path, Op::Union)?;
        }
        Ok(region)
    }
}

/// Too flat to have an inside.
pub(crate) fn flat(world: Affine2) -> bool {
    !world.is_finite() || world.matrix2.determinant().abs() < 1e-12
}

/// With nothing left of it but lines, if that.
pub(crate) fn unfilled(shape: &Shape) -> bool {
    shape.paths.iter().all(|p| p.fill.is_none())
}

/// Cuts `hole` from `shape`, and says whether it was over any of it `before`
/// other holes were cut: one inside another still counts.
pub(crate) fn cut_from(shape: &mut Shape, before: &Shape, hole: &Region) -> Result<bool, Failed> {
    if let Some(cut) = reshaped(shape, hole, Op::Subtract)? {
        *shape = cut;
        return Ok(true);
    }
    for path in before.paths.iter().filter(|p| p.fill.is_some()) {
        let near = Region::of(&path.path, FillRule::NonZero)?.near(hole);
        if near && Region::of(&path.path, path.fill_rule)?.overlaps(hole)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// What `path`'s stroke draws that isn't the edge of its fill: the contours
/// that enclose nothing. Or if one that's open encloses something, all of
/// it, and `true`: the fill's edge there has no stroke.
fn loose_lines(path: &[PathCmd]) -> (Vec<PathCmd>, bool) {
    let outline = Outline::of(path);
    if outline.contours().iter().any(|c| !c.closed() && !c.is_straight()) {
        return (path.to_vec(), true);
    }
    (outline.only(Contour::is_straight).path(), false)
}

/// `shape` with its fills' outlines after `op` with `region`, or `None` if
/// none changes. Joining changes only the lowest fill, and the paths over it
/// stay over it. A path with nothing left goes, with the relief made from it.
pub(crate) fn reshaped(shape: &Shape, region: &Region, op: Op) -> Result<Option<Shape>, Failed> {
    let mut out = shape.clone();
    let mut any = false;
    let mut lines = Vec::new();
    for (i, path) in out.paths.iter_mut().enumerate().filter(|(_, p)| p.fill.is_some()) {
        if op == Op::Subtract && !Region::of(&path.path, FillRule::NonZero)?.near(region) {
            continue;
        }
        let was = Region::of(&path.path, path.fill_rule)?;
        let same = match op {
            Op::Subtract => !was.overlaps(region)?,
            Op::Union => region.combined(&was, Op::Subtract)?.is_empty(),
            Op::Intersect => was.combined(region, Op::Subtract)?.is_empty(),
        };
        if !same {
            let now = was.combined(region, op)?.path();
            let before = std::mem::replace(&mut path.path, now);
            // The new outline is the fill's. A stroke that doesn't run round
            // the fill can't follow it, so it stays, on a path of its own.
            let (loose, open) = if path.stroke.is_some() { loose_lines(&before) } else { Default::default() };
            let stroke = if open { path.stroke.take() } else { path.stroke.clone() };
            let mut stroked = if open { Vec::new() } else { path.path.clone() };
            stroked.extend(loose.iter().copied());
            for outline in out.relief.iter_mut().filter_map(outline_mut).filter(|o| **o == before) {
                outline.clone_from(&path.path);
            }
            outline::follow_lines(
                &mut out.relief,
                &before,
                if stroke.is_some() { &stroked } else { &path.path },
            );
            if !loose.is_empty() {
                lines.push((i, StyledPath { path: loose, fill: None, stroke, ..path.clone() }));
            }
            any = true;
        }
        if op == Op::Union {
            break;
        }
    }
    // Right over the fill they were part of.
    for (i, line) in lines.into_iter().rev() {
        out.paths.insert(i + 1, line);
    }
    out.paths.retain(|p| !p.path.is_empty());
    out.relief.retain_mut(|layer| outline_mut(layer).is_none_or(|o| !o.is_empty()));
    Ok(any.then_some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::animation::{Animation, Ease, Key, LoopMode, Property, Track, Value};
    use backstage_core::geom::{Color, Transform, Vec2};
    use backstage_core::id::AnimId;
    use backstage_core::node::{Node, Props};
    use backstage_core::sample::{self, ids::*};
    use backstage_core::shape::{Paint, ReliefLayer, Stroke, ellipse_path, rect_path};
    use backstage_core::time::Time;

    const UNDER: NodeId = NodeId::from_raw(0xc0a1);
    const BODY: NodeId = NodeId::from_raw(0xc0a2);
    const TOP: NodeId = NodeId::from_raw(0xc0a3);
    const GROUP: NodeId = NodeId::from_raw(0xc0a4);
    const INNER: NodeId = NodeId::from_raw(0xc0a5);
    const NOW: At = At { anim: None, clock: Time::ZERO };

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    fn white() -> Option<Paint> {
        Some(Paint::Solid(Color::WHITE))
    }

    fn placed(position: Vec2, scale: f32) -> Props {
        Props {
            transform: Transform { position, scale: Vec2::splat(scale), ..Default::default() },
            ..Default::default()
        }
    }

    /// In the sample, off its stage: UNDER, 100 across at (1000, 1000);
    /// a group holding INNER, the same; BODY over them, drawn at half size
    /// with relief; and TOP over all, 20 across in the middle of BODY.
    fn project() -> Project {
        let mut project = sample::bounce();
        let square = |size: f32| rect_path(Vec2::ZERO, v(size, size));
        let shape = |size: f32| NodeKind::Shape(Shape::single(square(size), white(), None));
        let mut body = Shape::single(square(50.0), white(), Some(Stroke::solid(Color::BLACK, 1.0)));
        body.relief = vec![
            ReliefLayer::Soft { path: square(50.0), lift: 4.0, width: 3.0 },
            ReliefLayer::Over { path: rect_path(v(1.0, 1.0), v(2.0, 2.0)), lift: 1.0, dome: 1.0 },
        ];
        for (parent, id, kind, rest) in [
            (STAGE_ROOT, UNDER, shape(100.0), placed(v(1000.0, 1000.0), 1.0)),
            (STAGE_ROOT, GROUP, NodeKind::Group, placed(v(1000.0, 1000.0), 1.0)),
            (GROUP, INNER, shape(100.0), placed(Vec2::ZERO, 1.0)),
            (STAGE_ROOT, BODY, NodeKind::Shape(body), placed(v(1000.0, 1000.0), 2.0)),
            (STAGE_ROOT, TOP, shape(20.0), placed(v(1040.0, 1040.0), 1.0)),
        ] {
            let index = project.compositions[&STAGE].nodes[&parent].children.len();
            let node = Box::new(Node::new(format!("{id}"), kind).with_rest(rest));
            Command::AddNode { comp: STAGE, parent, index, id, node }.apply(&mut project).unwrap();
        }
        project
    }

    fn node(project: &mut Project, id: NodeId) -> &mut Node {
        project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&id).unwrap()
    }

    fn shape(project: &Project, id: NodeId) -> Shape {
        let NodeKind::Shape(shape) = &project.compositions[&STAGE].nodes[&id].kind else { panic!() };
        shape.clone()
    }

    /// Combines, checks that undoing gives back the whole project, and
    /// returns what it made.
    fn done(project: &Project, nodes: &[NodeId], how: Combine) -> (Project, Vec<NodeId>) {
        let combined = combine_shapes(project, STAGE, &NOW, nodes, how).unwrap();
        let mut after = project.clone();
        let undo = combined.command.apply(&mut after).unwrap();
        let mut back = after.clone();
        undo.apply(&mut back).unwrap();
        assert_eq!(back, *project);
        (after, combined.changed)
    }

    fn refused(project: &Project, nodes: &[NodeId], how: Combine) -> CombineError {
        combine_shapes(project, STAGE, &NOW, nodes, how).unwrap_err()
    }

    fn animate(project: &mut Project, node: NodeId) {
        let mut spin = Animation::new("spin", Time::from_secs(1), LoopMode::Loop);
        spin.tracks.push(Track {
            node,
            property: Property::Rotation,
            keys: vec![Key::new(Time::ZERO, Value::Number(0.0), Ease::Linear)],
        });
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        stage.animations.insert(AnimId::from_raw(0xc0591), spin);
    }

    /// Whether the path has `contour`'s points as one of its contours,
    /// wherever it starts and whichever way it goes.
    fn has(path: &[PathCmd], contour: &[Vec2]) -> bool {
        Outline::of(path).only(Contour::closed).contours().iter().any(|c| {
            c.points().len() == contour.len()
                && contour.iter().all(|p| c.points().iter().any(|q| p.distance(*q) < 1e-3))
        })
    }

    fn corners(x: f32, size: f32) -> [Vec2; 4] {
        [v(x, x), v(x + size, x), v(x + size, x + size), v(x, x + size)]
    }

    #[test]
    fn a_cut_out_leaves_its_hole_in_all_thats_under_it_in_its_group() {
        let project = project();
        let (after, changed) = done(&project, &[TOP], Combine::CutOut);
        assert_eq!(changed, [UNDER, BODY]);
        assert!(!after.compositions[&STAGE].nodes.contains_key(&TOP), "it goes");
        assert!(has(&shape(&after, UNDER).paths[0].path, &corners(40.0, 20.0)));
        let body = shape(&after, BODY);
        assert!(has(&body.paths[0].path, &corners(0.0, 50.0)));
        assert!(has(&body.paths[0].path, &corners(20.0, 10.0)), "in its own space, half the size");
        assert_eq!(shape(&after, INNER), shape(&project, INNER), "groups keep shapes apart");
        assert_eq!(shape(&after, GROUND), shape(&project, GROUND), "it isn't over this");
    }

    #[test]
    fn a_shape_cut_keeps_its_look_and_relief_made_from_its_outline_follows() {
        let project = project();
        let (after, _) = done(&project, &[TOP], Combine::CutOut);
        let (before, body) = (shape(&project, BODY), shape(&after, BODY));
        assert_eq!(
            StyledPath { path: before.paths[0].path.clone(), ..body.paths[0].clone() },
            before.paths[0]
        );
        let ReliefLayer::Soft { path, .. } = &body.relief[0] else { panic!() };
        assert_eq!(*path, body.paths[0].path);
        assert_eq!(body.relief[1], before.relief[1], "one of its own stays");
    }

    #[test]
    fn whats_locked_hidden_or_over_it_isnt_cut() {
        let mut project = project();
        node(&mut project, UNDER).editor.locked = true;
        assert_eq!(done(&project, &[TOP], Combine::CutOut).1, [BODY]);
        node(&mut project, BODY).editor.hidden = true;
        assert_eq!(refused(&project, &[TOP], Combine::CutOut), CombineError::NothingUnder);
        assert_eq!(refused(&project, &[UNDER], Combine::CutOut), CombineError::Locked(UNDER.to_string()));
        node(&mut project, UNDER).editor.locked = false;
        assert_eq!(refused(&project, &[UNDER], Combine::CutOut), CombineError::NothingUnder);
    }

    #[test]
    fn a_closed_outline_cuts_and_a_line_doesnt() {
        let mut project = project();
        let stroked =
            |path| NodeKind::Shape(Shape::single(path, None, Some(Stroke::solid(Color::BLACK, 1.0))));
        node(&mut project, TOP).kind = stroked(ellipse_path(v(10.0, 10.0), v(10.0, 10.0)));
        assert_eq!(done(&project, &[TOP], Combine::CutOut).1, [UNDER, BODY]);
        node(&mut project, TOP).kind =
            stroked(vec![PathCmd::MoveTo(Vec2::ZERO), PathCmd::LineTo(v(20.0, 20.0))]);
        assert_eq!(refused(&project, &[TOP], Combine::CutOut), CombineError::Encloses(TOP.to_string()));
    }

    #[test]
    fn the_lowest_shape_stays_whatever_order_they_were_selected_in() {
        let mut project = project();
        // Half off the body's right edge.
        node(&mut project, TOP).rest.transform.position = v(1090.0, 1040.0);
        for how in [Combine::Union, Combine::Subtract, Combine::Intersect] {
            let (after, changed) = done(&project, &[TOP, BODY], how);
            assert_eq!(changed, [BODY]);
            assert!(!after.compositions[&STAGE].nodes.contains_key(&TOP));
            assert_eq!(shape(&after, UNDER), shape(&project, UNDER), "it wasn't selected");
            let path = &shape(&after, BODY).paths[0].path;
            let at = |x: f32, y: f32| {
                let dot = Region::of(&rect_path(v(x, y), v(0.5, 0.5)), FillRule::NonZero).unwrap();
                Region::of(path, FillRule::NonZero).unwrap().overlaps(&dot).unwrap()
            };
            // Only the body, both, and only the top one.
            let inside = [at(10.0, 10.0), at(47.0, 25.0), at(53.0, 25.0)];
            let wanted = match how {
                Combine::Union => [true, true, true],
                Combine::Subtract => [true, false, false],
                _ => [false, true, false],
            };
            assert_eq!(inside, wanted, "{how:?}");
        }
    }

    #[test]
    fn what_would_be_lost_is_refused() {
        use CombineError as E;
        let mut project = project();
        assert_eq!(refused(&project, &[], Combine::CutOut), E::Nothing);
        assert_eq!(refused(&project, &[TOP], Combine::Union), E::One);
        assert_eq!(refused(&project, &[TOP, GROUP], Combine::Union), E::NotAShape(GROUP.to_string()));
        assert_eq!(refused(&project, &[UNDER, BODY], Combine::Subtract), E::Gone(UNDER.to_string()));

        let mut animated = project.clone();
        animate(&mut animated, TOP);
        for how in [Combine::Union, Combine::Intersect] {
            assert_eq!(refused(&animated, &[TOP, BODY], how), E::Animated(TOP.to_string()));
        }
        done(&animated, &[TOP], Combine::CutOut);

        node(&mut project, TOP).rest.transform.position = v(3000.0, 0.0);
        assert_eq!(refused(&project, &[TOP], Combine::CutOut), E::NothingUnder);
        for how in [Combine::Subtract, Combine::Intersect] {
            assert_eq!(refused(&project, &[TOP, BODY], how), E::Apart);
        }
        node(&mut project, TOP).rest.transform.scale = Vec2::ZERO;
        assert_eq!(refused(&project, &[TOP], Combine::CutOut), E::Flat(TOP.to_string()));
    }

    #[test]
    fn a_shape_that_stays_keeps_its_animation() {
        let mut project = project();
        animate(&mut project, BODY);
        let (after, _) = done(&project, &[TOP, BODY], Combine::Union);
        assert_eq!(after.compositions[&STAGE].animations, project.compositions[&STAGE].animations);
    }

    /// A shape the hole can't touch isn't worked out, let alone refused.
    #[test]
    fn a_shape_elsewhere_doesnt_get_in_the_way() {
        let mut project = project();
        let speck = Shape::single(rect_path(v(4000.0, 0.0), v(1.0, 0.009)), white(), None);
        node(&mut project, INNER).kind = NodeKind::Shape(speck.clone());
        assert_eq!(done(&project, &[TOP], Combine::CutOut).1, [UNDER, BODY]);
        // Beside it in the same group, too.
        node(&mut project, GROUND).kind = NodeKind::Shape(speck);
        assert_eq!(done(&project, &[TOP], Combine::CutOut).1, [UNDER, BODY]);
    }

    #[test]
    fn a_groove_along_the_outline_follows_it() {
        let mut project = project();
        let NodeKind::Shape(body) = &mut node(&mut project, BODY).kind else { panic!() };
        let groove = crate::outline::grooves(&body.paths[0].path, 1.0);
        body.relief.extend(groove);
        // A bite out of the right edge.
        node(&mut project, TOP).rest.transform.position = v(1090.0, 1040.0);
        let (after, _) = done(&project, &[TOP], Combine::CutOut);
        let body = shape(&after, BODY);
        let lines = crate::outline::lines(&body.paths[0].path);
        let grooves: Vec<_> = body
            .relief
            .iter()
            .filter_map(|l| match l {
                ReliefLayer::Line { points, width, amount } => Some((points, *width, *amount)),
                _ => None,
            })
            .collect();
        assert_eq!(grooves.len(), 1);
        assert!(crate::outline::same_line(grooves[0].0, &lines[0]));
        assert_eq!((grooves[0].1, grooves[0].2), (1.0, -1.5));
    }

    #[test]
    fn a_hole_is_grooved_only_when_every_contour_was() {
        let grooved =
            |shape: &Shape| shape.relief.iter().filter(|l| matches!(l, ReliefLayer::Line { .. })).count();
        let mut project = project();
        let mut path = rect_path(Vec2::ZERO, v(50.0, 50.0));
        let far = rect_path(v(60.0, 0.0), v(10.0, 10.0));
        let NodeKind::Shape(body) = &mut node(&mut project, BODY).kind else { panic!() };
        body.relief = crate::outline::grooves(&path, 1.0);
        path.extend(far);
        body.paths[0].path = path.clone();
        let one = shape(&done(&project, &[TOP], Combine::CutOut).0, BODY);
        assert_eq!(grooved(&one), 1, "the far square and the hole have none");
        let NodeKind::Shape(body) = &mut node(&mut project, BODY).kind else { panic!() };
        body.relief = crate::outline::grooves(&path, 1.0);
        let all = shape(&done(&project, &[TOP], Combine::CutOut).0, BODY);
        assert_eq!(grooved(&all), 3);
    }

    #[test]
    fn a_shape_that_cuts_nothing_isnt_thrown_away() {
        let mut project = project();
        node(&mut project, GROUND).rest.transform.position = v(5000.0, 0.0);
        let far = Box::new(
            Node::new(
                "far",
                NodeKind::Shape(Shape::single(rect_path(Vec2::ZERO, v(9.0, 9.0)), white(), None)),
            )
            .with_rest(placed(v(3000.0, 0.0), 1.0)),
        );
        let id = NodeId::from_raw(0xc0a6);
        let index = project.compositions[&STAGE].nodes[&STAGE_ROOT].children.len();
        Command::AddNode { comp: STAGE, parent: STAGE_ROOT, index, id, node: far }
            .apply(&mut project)
            .unwrap();
        for (nodes, how) in [(vec![TOP, id], Combine::CutOut), (vec![BODY, TOP, id], Combine::Subtract)] {
            assert_eq!(refused(&project, &nodes, how), CombineError::CutsNothing("far".into()));
        }
        // One hole inside another isn't for nothing.
        node(&mut project, id).rest.transform.position = v(1045.0, 1045.0);
        done(&project, &[TOP, id], Combine::CutOut);
        done(&project, &[BODY, TOP, id], Combine::Subtract);
    }

    #[test]
    fn a_cut_that_leaves_only_lines_is_refused() {
        let mut project = project();
        let NodeKind::Shape(under) = &mut node(&mut project, UNDER).kind else { panic!() };
        *under = Shape::single(rect_path(v(45.0, 45.0), v(5.0, 5.0)), white(), None);
        let line = vec![PathCmd::MoveTo(Vec2::ZERO), PathCmd::LineTo(v(90.0, 0.0))];
        under.paths.push(StyledPath::new(line, None, Some(Stroke::solid(Color::BLACK, 1.0))));
        assert_eq!(refused(&project, &[TOP], Combine::CutOut), CombineError::Gone(UNDER.to_string()));
    }

    /// BODY as one path: `more` beside its square, all filled and stroked.
    fn with(project: &mut Project, square: bool, more: Vec<PathCmd>) {
        let NodeKind::Shape(body) = &mut node(project, BODY).kind else { panic!() };
        let mut path = if square { rect_path(Vec2::ZERO, v(50.0, 50.0)) } else { Vec::new() };
        path.extend(more);
        body.relief = vec![ReliefLayer::Soft { path: path.clone(), lift: 1.0, width: 1.0 }];
        body.relief.extend(crate::outline::grooves(&path, 1.0));
        body.paths[0].path = path;
    }

    #[test]
    fn an_open_outlines_stroke_isnt_closed_by_a_cut() {
        let mut project = project();
        let open = vec![
            PathCmd::MoveTo(Vec2::ZERO),
            PathCmd::LineTo(v(50.0, 0.0)),
            PathCmd::LineTo(v(50.0, 50.0)),
            PathCmd::LineTo(v(0.0, 50.0)),
        ];
        with(&mut project, false, open.clone());
        let before = shape(&project, BODY);
        let after = shape(&done(&project, &[TOP], Combine::CutOut).0, BODY);
        assert_eq!(after.paths.len(), 2);
        let (fill, line) = (&after.paths[0], &after.paths[1]);
        assert!(has(&fill.path, &corners(20.0, 10.0)));
        assert_eq!((&fill.fill, &fill.stroke), (&before.paths[0].fill, &None));
        assert_eq!((&line.path, &line.fill, &line.stroke), (&open, &None, &before.paths[0].stroke));
        assert_eq!(after.relief[0], ReliefLayer::Soft { path: fill.path.clone(), lift: 1.0, width: 1.0 });
        assert_eq!(after.relief[1..], before.relief[1..], "the groove stays along its line");
    }

    #[test]
    fn a_line_in_a_filled_path_outlives_a_cut() {
        let mut project = project();
        let line = vec![PathCmd::MoveTo(v(5.0, 5.0)), PathCmd::LineTo(v(45.0, 5.0))];
        with(&mut project, true, line.clone());
        let before = shape(&project, BODY);
        let after = shape(&done(&project, &[TOP], Combine::CutOut).0, BODY);
        assert_eq!(after.paths.len(), 2);
        assert_eq!(after.paths[0].stroke, before.paths[0].stroke, "the outline keeps its own");
        assert_eq!((&after.paths[1].path, &after.paths[1].fill), (&line, &None));
        assert_eq!(after.paths[1].stroke, before.paths[0].stroke);
        assert_eq!(after.relief.iter().filter(|l| **l == before.relief[2]).count(), 1);
    }
}
