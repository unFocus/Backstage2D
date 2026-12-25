//! Carving lines into the shape under them (DE-21). Relief belongs to one
//! shape, so a groove drawn or imported as its own node moves into the body
//! it's carved in: its paths go on top of the body's, and each becomes a
//! relief line there.

use crate::command::Command;
use crate::edit::{At, mapped};
use crate::outline;
use backstage_core::editor;
use backstage_core::eval::evaluate_from;
use backstage_core::geom::Vec2;
use backstage_core::id::{CompId, NodeId};
use backstage_core::node::{NodeKind, Props};
use backstage_core::project::{Composition, Project};
use backstage_core::shape::{Paint, ReliefLayer, Shape};
use glam::Affine2;

/// The edit [`carve_lines`] makes, and the shape the lines are now in.
#[derive(Debug, Clone, PartialEq)]
pub struct Carved {
    pub command: Command,
    pub body: NodeId,
}

/// Why lines can't be carved, as the status line says it (which has room for
/// about 40 letters).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CarveError {
    #[error("Also select one filled shape to carve into")]
    NoBody,
    #[error("Select only one filled shape to carve into")]
    ManyBodies,
    #[error("Also select the lines to carve (no fill)")]
    NoLines,
    #[error("{0} isn't a shape")]
    NotAShape(String),
    #[error("{0} is locked")]
    Locked(String),
    #[error("{0} is hidden")]
    Hidden(String),
    #[error("{0} is animated: carving would lose it")]
    Animated(String),
    #[error("{0} has other nodes inside it")]
    HasChildren(String),
    /// An opacity, a colour, or a blend mode.
    #[error("{0}: carving would lose its opacity or colour")]
    Styled(String),
    #[error("{0} is scaled to nothing")]
    Flat(String),
}

/// Carves the lines among `nodes` into the one filled shape there, as it
/// all looks at playhead `at`. A line is a shape with strokes and no fills.
///
/// Its paths go on top of the body's, where they were on the stage, and its
/// node goes. Each path gets a groove as wide as its stroke
/// ([`outline::grooves`]), unless it had a relief line already; any relief
/// it had comes along.
pub fn carve_lines(project: &Project, comp: CompId, at: &At, nodes: &[NodeId]) -> Result<Carved, CarveError> {
    let composition = project.compositions.get(&comp).ok_or(CarveError::NoBody)?;
    let scene = evaluate_from(project, &at.state(comp), comp, at.clock);
    let flags = editor::effective(composition);
    let name = |id: NodeId| composition.nodes[&id].name.clone();

    let (mut body, mut lines) = (None, Vec::new());
    // In the order they're drawn, whatever order they were selected in.
    for (id, path) in drawn_order(composition).into_iter().filter(|(id, _)| nodes.contains(id)) {
        let NodeKind::Shape(shape) = &composition.nodes[&id].kind else {
            return Err(CarveError::NotAShape(name(id)));
        };
        let flags = flags.get(&id).copied().unwrap_or_default();
        if flags.locked {
            return Err(CarveError::Locked(name(id)));
        }
        let state = scene.nodes.get(&id).filter(|s| s.props.visible && !flags.hidden);
        let state = state.ok_or_else(|| CarveError::Hidden(name(id)))?;
        if shape.paths.iter().any(|p| p.fill.is_some()) {
            if body.replace((id, path, shape, state.world)).is_some() {
                return Err(CarveError::ManyBodies);
            }
        } else if shape.paths.iter().any(|p| p.stroke.is_some()) {
            lines.push((id, path, shape, state.world));
        }
    }
    let (body, body_path, shape, world) = body.ok_or(CarveError::NoBody)?;
    if lines.is_empty() {
        return Err(CarveError::NoLines);
    }
    if world.matrix2.determinant().abs() < 1e-12 {
        return Err(CarveError::Flat(name(body)));
    }

    let mut carved = shape.clone();
    let mut commands = Vec::new();
    for (id, path, shape, from) in lines {
        if !composition.nodes[&id].children.is_empty() {
            return Err(CarveError::HasChildren(name(id)));
        }
        // What the line has that the body doesn't: its own settings, and
        // those of its groups up to the one they share.
        for &above in path.iter().filter(|above| !body_path.contains(above)) {
            if composition.animations.values().any(|a| a.tracks.iter().any(|t| t.node == above)) {
                return Err(CarveError::Animated(name(above)));
            }
            let props = composition.nodes[&above].rest;
            if (Props { transform: Default::default(), drawing: 0, ..props }) != Props::default() {
                return Err(CarveError::Styled(name(above)));
            }
        }
        let into_body = world.inverse() * from;
        if from.matrix2.determinant().abs() < 1e-12 || !into_body.is_finite() {
            return Err(CarveError::Flat(name(id)));
        }
        let line = moved(shape, into_body);
        for path in &line.paths {
            let Some(stroke) = &path.stroke else { continue };
            let along = outline::lines(&path.path);
            let carved_already = line.relief.iter().any(|layer| match layer {
                ReliefLayer::Line { points, .. } => along.iter().any(|l| outline::same_line(points, l)),
                _ => false,
            });
            if !carved_already {
                carved.relief.extend(outline::grooves(&path.path, stroke.width));
            }
        }
        carved.relief.extend(line.relief);
        carved.paths.extend(line.paths);
        commands.push(Command::RemoveNode { comp, node: id });
    }
    commands.insert(0, Command::SetNodeKind { comp, node: body, kind: Box::new(NodeKind::Shape(carved)) });
    Ok(Carved { command: Command::Batch(commands), body })
}

/// Every node in the order it's drawn, each with the nodes from the root
/// down to it, itself included.
pub(crate) fn drawn_order(composition: &Composition) -> Vec<(NodeId, Vec<NodeId>)> {
    let mut order = Vec::new();
    let mut stack = vec![(composition.root, Vec::new())];
    while let Some((id, mut path)) = stack.pop() {
        let Some(node) = composition.nodes.get(&id) else { continue };
        path.push(id);
        stack.extend(node.children.iter().rev().map(|&child| (child, path.clone())));
        order.push((id, path));
    }
    order
}

/// `shape` through `to`. Widths and heights have no direction, so they
/// scale by its average.
fn moved(shape: &Shape, to: Affine2) -> Shape {
    let scale = to.matrix2.determinant().abs().sqrt();
    let point = |p: Vec2| to.transform_point2(p);
    let paint = |paint: &mut Paint| match paint {
        Paint::Solid(_) => {}
        Paint::LinearGradient { start, end, .. } => (*start, *end) = (point(*start), point(*end)),
        Paint::RadialGradient { center, radius, .. } => {
            (*center, *radius) = (point(*center), *radius * scale);
        }
    };
    let mut shape = shape.clone();
    let mut lines = Vec::new();
    for path in &mut shape.paths {
        let before = outline::lines(&path.path);
        path.path = mapped(std::mem::take(&mut path.path), point);
        // Curves flatten into other points at another size, so a line along
        // one is made again rather than moved, and keeps following it.
        lines.extend(before.into_iter().zip(outline::lines(&path.path)));
        path.fill.iter_mut().for_each(paint);
        if let Some(stroke) = &mut path.stroke {
            paint(&mut stroke.paint);
            stroke.width *= scale;
        }
    }
    for layer in &mut shape.relief {
        match layer {
            ReliefLayer::Solid { path, level, lift, dome } => {
                *path = mapped(std::mem::take(path), point);
                (*level, *lift, *dome) = (*level * scale, *lift * scale, *dome * scale);
            }
            ReliefLayer::Over { path, lift, dome: reach }
            | ReliefLayer::Soft { path, lift, width: reach } => {
                *path = mapped(std::mem::take(path), point);
                (*lift, *reach) = (*lift * scale, *reach * scale);
            }
            ReliefLayer::Line { points, width, amount } => {
                match lines.iter().find(|(before, _)| outline::same_line(points, before)) {
                    Some((_, after)) => points.clone_from(after),
                    None => points.iter_mut().for_each(|p| *p = point(*p)),
                }
                (*width, *amount) = (*width * scale, *amount * scale);
            }
        }
    }
    shape
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::animation::{Animation, LoopMode, Property, Track};
    use backstage_core::geom::{Color, Transform};
    use backstage_core::node::Node;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::shape::{PathCmd, Stroke, ellipse_path, rect_path};
    use backstage_core::time::Time;

    const BODY: NodeId = NodeId::from_raw(0xb0d1);
    const GROUP: NodeId = NodeId::from_raw(0x6709);
    const LINE: NodeId = NodeId::from_raw(0x11e1);
    const CURVE: NodeId = NodeId::from_raw(0x11e2);
    const NOW: At = At { anim: None, clock: Time::ZERO };

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    fn stroked(path: Vec<PathCmd>, width: f32) -> NodeKind {
        NodeKind::Shape(Shape::single(path, None, Some(Stroke::solid(Color::BLACK, width))))
    }

    fn placed(position: Vec2, scale: f32) -> Props {
        Props {
            transform: Transform { position, scale: Vec2::splat(scale), ..Default::default() },
            ..Default::default()
        }
    }

    /// The sample, with a body scaled by 2 at (100, 50); a curve over it;
    /// and a group scaled by 4 holding a line.
    fn project() -> Project {
        let mut project = sample::bounce();
        let body = Some(Paint::Solid(Color::WHITE));
        let body = NodeKind::Shape(Shape::single(rect_path(Vec2::ZERO, v(50.0, 20.0)), body, None));
        let line = stroked(vec![PathCmd::MoveTo(v(0.0, 0.0)), PathCmd::LineTo(v(10.0, 0.0))], 0.55);
        let curve = stroked(ellipse_path(Vec2::ZERO, v(8.0, 8.0)), 1.0);
        for (parent, id, kind, rest) in [
            (STAGE_ROOT, BODY, body, placed(v(100.0, 50.0), 2.0)),
            (STAGE_ROOT, CURVE, curve, placed(v(140.0, 70.0), 1.0)),
            (STAGE_ROOT, GROUP, NodeKind::Group, placed(v(110.0, 60.0), 4.0)),
            (GROUP, LINE, line, placed(v(1.0, 1.0), 1.0)),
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

    /// Carves, checks that undoing gives back the whole project, and
    /// returns the body.
    fn body(project: &Project, nodes: &[NodeId]) -> Shape {
        let carved = carve_lines(project, STAGE, &NOW, nodes).unwrap();
        assert_eq!(carved.body, BODY);
        let mut after = project.clone();
        let undo = carved.command.apply(&mut after).unwrap();
        let left = &after.compositions[&STAGE].nodes;
        assert!(nodes.iter().all(|n| *n == BODY || !left.contains_key(n)), "the lines' nodes go");
        let NodeKind::Shape(shape) = left[&BODY].kind.clone() else { panic!() };
        undo.apply(&mut after).unwrap();
        assert_eq!(after, *project);
        shape
    }

    #[test]
    fn a_line_is_carved_where_it_was_through_its_groups() {
        let shape = body(&project(), &[LINE, BODY]);
        // (1, 1) in the group is (114, 64) on the stage: (7, 7) in the body.
        let path = [PathCmd::MoveTo(v(7.0, 7.0)), PathCmd::LineTo(v(27.0, 7.0))];
        assert_eq!(shape.paths.len(), 2);
        assert_eq!(shape.paths[1].path, path, "on top");
        assert_eq!(shape.paths[1].stroke.as_ref().unwrap().width, 1.1, "as wide on the stage");
        let groove = ReliefLayer::Line { points: vec![v(7.0, 7.0), v(27.0, 7.0)], width: 1.1, amount: -1.65 };
        assert_eq!(shape.relief, [groove]);
    }

    #[test]
    fn lines_go_in_as_drawn_and_keep_the_relief_they_had() {
        let mut project = project();
        let NodeKind::Shape(curve) = &mut node(&mut project, CURVE).kind else { panic!() };
        let points = outline::lines(&curve.paths[0].path).remove(0);
        curve.relief = vec![ReliefLayer::Line { points, width: 3.0, amount: 5.0 }];
        let shape = body(&project, &[LINE, CURVE, BODY]);
        assert_eq!(shape.paths.len(), 3);
        assert_eq!(shape.paths[2].path.len(), 2, "the line was over the curve");
        assert_eq!(shape.relief.len(), 2, "the curve isn't carved twice");
        let ReliefLayer::Line { points, width, amount } = &shape.relief[0] else { panic!() };
        assert_eq!((*width, *amount), (1.5, 2.5), "half, in a body twice the size");
        assert_eq!(*points, outline::lines(&shape.paths[1].path)[0], "and it still follows its path");
    }

    #[test]
    fn what_carving_would_lose_is_refused() {
        type Change = fn(&mut Project);
        let cases: [(Change, CarveError); 8] = [
            (|p| node(p, GROUP).editor.locked = true, CarveError::Locked(LINE.to_string())),
            (|p| node(p, BODY).editor.locked = true, CarveError::Locked(BODY.to_string())),
            (|p| node(p, GROUP).editor.hidden = true, CarveError::Hidden(LINE.to_string())),
            (|p| node(p, GROUP).rest.visible = false, CarveError::Hidden(LINE.to_string())),
            (|p| node(p, GROUP).rest.opacity = 0.5, CarveError::Styled(GROUP.to_string())),
            (|p| node(p, LINE).rest.color.add[0] = 0.5, CarveError::Styled(LINE.to_string())),
            (|p| node(p, GROUP).rest.transform.scale = Vec2::ZERO, CarveError::Flat(LINE.to_string())),
            (|p| node(p, BODY).rest.transform.scale.x = 0.0, CarveError::Flat(BODY.to_string())),
        ];
        for (change, why) in cases {
            let mut project = project();
            change(&mut project);
            assert_eq!(carve_lines(&project, STAGE, &NOW, &[BODY, LINE]), Err(why));
        }

        let mut animated = project();
        let mut spin = Animation::new("spin", Time::from_secs(1), LoopMode::Loop);
        spin.tracks.push(Track { node: GROUP, property: Property::Rotation, keys: Vec::new() });
        let stage = animated.compositions.get_mut(&STAGE).unwrap();
        stage.animations.insert(backstage_core::id::AnimId::from_raw(0x591), spin);
        let refused = carve_lines(&animated, STAGE, &NOW, &[BODY, LINE]);
        assert_eq!(refused, Err(CarveError::Animated(GROUP.to_string())));

        let mut parent = project();
        node(&mut parent, STAGE_ROOT).children.retain(|&n| n != CURVE);
        node(&mut parent, LINE).children.push(CURVE);
        let refused = carve_lines(&parent, STAGE, &NOW, &[BODY, LINE]);
        assert_eq!(refused, Err(CarveError::HasChildren(LINE.to_string())));
    }

    #[test]
    fn it_takes_lines_and_one_filled_shape() {
        let project = project();
        let carve = |nodes: &[NodeId]| carve_lines(&project, STAGE, &NOW, nodes).unwrap_err();
        assert_eq!(carve(&[]), CarveError::NoBody);
        assert_eq!(carve(&[LINE]), CarveError::NoBody);
        assert_eq!(carve(&[BODY]), CarveError::NoLines);
        assert_eq!(carve(&[BODY, GROUND, LINE]), CarveError::ManyBodies);
        assert_eq!(carve(&[BODY, GROUP]), CarveError::NotAShape(GROUP.to_string()));
    }
}
