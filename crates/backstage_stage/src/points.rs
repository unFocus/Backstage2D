//! The Points tool (DE-4): which of a shape's points, handles, and edges
//! the pointer is on, which points are selected, and what a drag or a
//! button does to them. Pure: the stage draws the marks and commits the
//! edits, which are `backstage_core::outline`'s.
//!
//! The selected points are stage state (ADR 0005), like the hover: never
//! saved, and lost with the stage. They're forgotten once the shape has
//! other points than those they were chosen among (an undo, say).

use backstage_core::edit;
use backstage_core::outline::{Outline, PointEdit, PointId, Side, along, edited, structure};
use backstage_core::{Command, CompId, NodeId, NodeKind, Project, Scene, Shape, Vec2};
use backstage_protocol::{PointsAction, PointsState};
use backstage_render::{Overlay, POINT_HALF, PointMark, SELECTION};
use glam::Affine2;

/// How far past a point's or handle's mark a press still grabs it, and how
/// far off an edge, in logical pixels.
const GRAB_SLOP: f32 = 3.0;
const EDGE_SLOP: f32 = 4.0;
/// A curve is drawn in straight pieces about this long, in logical pixels.
const PIECE: f32 = 6.0;

/// The shape whose points are shown.
#[derive(Debug, Clone)]
pub struct Target {
    pub comp: CompId,
    pub node: NodeId,
    pub shape: Shape,
    /// The shape's own space to the stage.
    pub world: Affine2,
}

/// What a press grabs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Grab {
    Point(PointId),
    Handle(PointId, Side),
    /// The place this far along the edge that leaves a point.
    Edge(PointId, f32),
}

/// The points selected, and what they were selected in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Selected {
    of: Option<(CompId, NodeId)>,
    structure: Vec<Vec<usize>>,
    points: Vec<PointId>,
}

impl Selected {
    pub fn of(target: &Target, mut points: Vec<PointId>) -> Self {
        points.sort_unstable();
        points.dedup();
        Self { of: Some((target.comp, target.node)), structure: structure(&target.shape), points }
    }

    /// Those that are `target`'s, in order.
    pub fn within(&self, target: &Target) -> &[PointId] {
        let same = self.of == Some((target.comp, target.node)) && self.structure == structure(&target.shape);
        if same { &self.points } else { &[] }
    }
}

impl Target {
    /// `node` of the composition shown, if it's a shape that is drawn and
    /// isn't locked, and its place on the stage can be worked back from.
    pub fn of(project: &Project, scene: &Scene, comp: CompId, node: NodeId) -> Option<Self> {
        let composition = project.compositions.get(&comp)?;
        let NodeKind::Shape(shape) = &composition.nodes.get(&node)?.kind else { return None };
        let locked = backstage_core::editor::effective(composition).get(&node).is_some_and(|f| f.locked);
        let item = scene.items.iter().find(|item| item.top == node)?;
        let usable = item.transform.matrix2.determinant().abs() > 1e-9;
        (!locked && usable).then(|| Self { comp, node, shape: shape.clone(), world: item.transform })
    }

    fn outlines(&self) -> Vec<Outline> {
        self.shape.paths.iter().map(|p| Outline::of(&p.path)).collect()
    }

    /// Where point `id` is, in the shape's own space.
    fn point(&self, id: PointId) -> Option<Vec2> {
        Outline::of(&self.shape.paths.get(id.path)?.path)
            .contours
            .get(id.contour)?
            .points()
            .get(id.point)
            .copied()
    }

    /// What's under screen point `p`: a point, a selected point's handle,
    /// or an edge, in that order. `view` maps the stage to the screen; `px`
    /// is screen pixels per logical one.
    pub fn grab_at(&self, selected: &[PointId], view: Affine2, p: Vec2, px: f32) -> Option<Grab> {
        let to_screen = view * self.world;
        let outlines = self.outlines();
        let reach = (POINT_HALF + GRAB_SLOP) * px;
        // The nearest within reach; of several at one place, the topmost.
        let nearest = |spots: Vec<(Grab, Vec2)>| {
            let far = spots.into_iter().map(|(g, at)| (g, to_screen.transform_point2(at).distance(p)));
            far.filter(|(_, d)| *d <= reach).min_by(|a, b| a.1.total_cmp(&b.1)).map(|(g, _)| g)
        };
        let points = each_point(&outlines).map(|(id, at, _)| (Grab::Point(id), at)).collect::<Vec<_>>();
        if let Some(grab) = nearest(points.into_iter().rev().collect()) {
            return Some(grab);
        }
        let handles = selected.iter().flat_map(|&id| {
            let contour = &outlines[id.path].contours[id.contour];
            Side::BOTH
                .into_iter()
                .filter_map(move |s| Some((Grab::Handle(id, s), contour.handle(id.point, s)?)))
        });
        if let Some(grab) = nearest(handles.collect()) {
            return Some(grab);
        }
        outlines
            .iter()
            .enumerate()
            .rev()
            .filter_map(|(path, o)| Some((path, o.nearest(to_screen, p)?)))
            .filter(|(_, (.., d))| *d <= EDGE_SLOP * px)
            .min_by(|a, b| a.1.3.total_cmp(&b.1.3))
            .map(|(path, (contour, point, t, _))| Grab::Edge(PointId { path, contour, point }, t))
    }

    /// The outline, its points, and the selected points' handles, to draw.
    pub fn marks(&self, selected: &[PointId], view: Affine2, px: f32) -> Vec<Overlay> {
        let outlines = self.outlines();
        let on_stage = |p: Vec2| self.world.transform_point2(p);
        let to_screen = view * self.world;
        let mut marks = Vec::new();
        for contour in outlines.iter().flat_map(|o| &o.contours) {
            for e in 0..contour.edge_count() {
                let curve = contour.curve(e);
                let pieces = if contour.is_line(e) {
                    1
                } else {
                    let s = curve.map(|p| to_screen.transform_point2(p));
                    let length: f32 = s.windows(2).map(|w| w[0].distance(w[1])).sum();
                    ((length / (PIECE * px)).ceil() as usize).clamp(4, 128)
                };
                let at = |i: usize| on_stage(along(curve, i as f32 / pieces as f32));
                marks.extend((0..pieces).map(|i| Overlay::Segment {
                    from: at(i),
                    to: at(i + 1),
                    color: SELECTION,
                }));
            }
        }
        for id in selected {
            let contour = &outlines[id.path].contours[id.contour];
            let from = on_stage(contour.points()[id.point]);
            for to in Side::BOTH.into_iter().filter_map(|s| contour.handle(id.point, s)).map(on_stage) {
                marks.push(Overlay::Segment { from, to, color: SELECTION });
                marks.push(Overlay::Point { at: to, kind: PointMark::Handle });
            }
        }
        marks.extend(each_point(&outlines).map(|(id, at, smooth)| {
            let selected = selected.contains(&id);
            let kind = if smooth { PointMark::Smooth { selected } } else { PointMark::Corner { selected } };
            Overlay::Point { at: on_stage(at), kind }
        }));
        marks
    }

    /// The edges a new point goes on: those between two selected points, or
    /// with one selected, the edge after it (before it, at an open end).
    fn edges_between(&self, selected: &[PointId]) -> Vec<PointId> {
        let outlines = self.outlines();
        let edges = |id: &PointId| outlines[id.path].contours[id.contour].edge_count();
        if let [only] = selected {
            return match edges(only) {
                0 => Vec::new(),
                n => vec![PointId { point: only.point.min(n - 1), ..*only }],
            };
        }
        let between = |id: &&PointId| {
            let contour = &outlines[id.path].contours[id.contour];
            id.point < contour.edge_count()
                && selected.contains(&PointId { point: contour.ends(id.point).1, ..**id })
        };
        selected.iter().filter(between).copied().collect()
    }

    /// The edit a button or key makes to the selected points.
    pub fn action(&self, selected: &[PointId], action: PointsAction) -> Option<PointEdit> {
        if selected.is_empty() {
            return None;
        }
        let points = selected.to_vec();
        Some(match action {
            PointsAction::Add => PointEdit::Split { edges: self.edges_between(selected), t: 0.5 },
            PointsAction::Delete => PointEdit::Delete { points },
            PointsAction::Corner => PointEdit::Corner { points },
            PointsAction::Smooth => PointEdit::Smooth { points },
            PointsAction::Nudge(x, y) => {
                // A step on the stage, as nudging a node is.
                let delta = self.world.inverse().transform_vector2(Vec2::new(x, y));
                PointEdit::Move { points, delta }
            }
        })
    }

    /// What Alt with a press does at once: a point on an edge, or a point
    /// switched between corner and smooth.
    pub fn alt_press(&self, grab: Grab) -> Option<PointEdit> {
        match grab {
            Grab::Edge(edge, t) => Some(PointEdit::Split { edges: vec![edge], t: t.clamp(0.01, 0.99) }),
            Grab::Point(id) => {
                let smooth =
                    Outline::of(&self.shape.paths[id.path].path).contours[id.contour].is_smooth(id.point);
                let points = vec![id];
                Some(if smooth { PointEdit::Corner { points } } else { PointEdit::Smooth { points } })
            }
            Grab::Handle(..) => None,
        }
    }

    /// Which buttons have something to do.
    pub fn state(&self, selected: &[PointId]) -> PointsState {
        let outlines = self.outlines();
        let contour = |id: &PointId| &outlines[id.path].contours[id.contour];
        PointsState {
            shape: true,
            selected: selected.len() as u32,
            add: !self.edges_between(selected).is_empty(),
            delete: self
                .action(selected, PointsAction::Delete)
                .is_some_and(|edit| edited(&self.shape, &edit).is_some()),
            corner: selected
                .iter()
                .any(|id| Side::BOTH.iter().any(|&s| contour(id).handle(id.point, s).is_some())),
            smooth: selected
                .iter()
                .any(|id| contour(id).is_inner(id.point) && !contour(id).is_smooth(id.point)),
        }
    }

    /// The points at an edge's ends.
    pub fn ends(&self, edge: PointId) -> Vec<PointId> {
        let (a, b) = Outline::of(&self.shape.paths[edge.path].path).contours[edge.contour].ends(edge.point);
        vec![PointId { point: a, ..edge }, PointId { point: b, ..edge }]
    }
}

/// The points to select after `edit`, if not those selected before: the
/// ones a split made.
pub fn after(edit: &PointEdit) -> Option<Vec<PointId>> {
    let PointEdit::Split { edges, .. } = edit else { return None };
    let mut edges = edges.clone();
    edges.sort_unstable();
    edges.dedup();
    // Each point made before one in its contour moves it along.
    let made_before = |e: &PointId| {
        edges.iter().filter(|o| (o.path, o.contour) == (e.path, e.contour) && o.point < e.point).count()
    };
    Some(edges.iter().map(|e| PointId { point: e.point + 1 + made_before(e), ..*e }).collect())
}

/// Every point of `outlines`, where it is, and whether it's smooth.
fn each_point(outlines: &[Outline]) -> impl Iterator<Item = (PointId, Vec2, bool)> + '_ {
    outlines.iter().enumerate().flat_map(|(path, o)| {
        o.contours.iter().enumerate().flat_map(move |(contour, c)| {
            c.points()
                .iter()
                .enumerate()
                .map(move |(point, &at)| (PointId { path, contour, point }, at, c.is_smooth(point)))
        })
    })
}

/// A press on a point, handle, or edge, and the drag it may become.
#[derive(Debug)]
pub struct PointDrag {
    pub target: Target,
    pub grab: Grab,
    /// What moves: the selected points, when a point was grabbed.
    pub points: Vec<PointId>,
    /// Where the press was, in stage coordinates.
    pub from: Vec2,
    /// Alt, now: the handle moves without its partner.
    pub alone: bool,
    /// Shift, at the press.
    pub shift: bool,
    /// The pointer has moved far enough to be dragging.
    pub live: bool,
}

impl PointDrag {
    /// What the pointer at stage point `to` makes of the shape, in
    /// `document`. Points land on the grid `spacing` apart through
    /// `origin` (0: no grid), as nodes do; handles and edges follow freely.
    pub fn command(&self, document: &Project, to: Vec2, origin: Vec2, spacing: f32) -> Option<Command> {
        let t = &self.target;
        let into = t.world.inverse();
        let delta = into.transform_vector2(to - self.from);
        let edit = match self.grab {
            Grab::Point(id) => {
                let start = t.point(id)?;
                let end = t.world.transform_point2(start) + (to - self.from) - origin;
                let delta = if spacing > 0.0 {
                    into.transform_point2(edit::snap(end, spacing) + origin) - start
                } else {
                    delta
                };
                PointEdit::Move { points: self.points.clone(), delta }
            }
            Grab::Handle(point, side) => {
                let outline = Outline::of(&t.shape.paths[point.path].path);
                let start = outline.contours[point.contour].handle(point.point, side)?;
                PointEdit::Handle { point, side, to: start + delta, alone: self.alone }
            }
            Grab::Edge(edge, t) => PointEdit::Bend { edge, t, delta },
        };
        edit::edit_points(document, t.comp, t.node, &edit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::shape::{ellipse_path, rect_path};

    fn id(point: usize) -> PointId {
        PointId { path: 0, contour: 0, point }
    }

    fn target(path: Vec<backstage_core::PathCmd>) -> Target {
        let shape = Shape::single(path, None, None);
        // Turned a quarter, doubled, and moved: x goes down the stage.
        let world = Affine2::from_scale_angle_translation(
            Vec2::splat(2.0),
            std::f32::consts::FRAC_PI_2,
            Vec2::new(100.0, 50.0),
        );
        Target { comp: STAGE, node: GROUND, shape, world }
    }

    fn square() -> Target {
        target(rect_path(Vec2::ZERO, Vec2::splat(20.0)))
    }

    fn circle() -> Target {
        target(ellipse_path(Vec2::ZERO, Vec2::splat(20.0)))
    }

    #[test]
    fn a_press_grabs_points_then_handles_then_edges() {
        let t = circle();
        let grab = |selected: &[PointId], local: Vec2| {
            t.grab_at(selected, Affine2::IDENTITY, t.world.transform_point2(local), 1.0)
        };
        assert_eq!(grab(&[], Vec2::new(20.0, 0.0)), Some(Grab::Point(id(0))));
        let handle = Vec2::new(20.0, 20.0 * 0.552_284_8);
        assert_eq!(grab(&[id(0)], handle), Some(Grab::Handle(id(0), Side::Out)));
        assert_eq!(grab(&[], handle), None, "only a selected point shows its handles");
        let Some(Grab::Edge(edge, along)) = grab(&[], Vec2::from_angle(0.8) * 20.0) else { panic!() };
        assert!(edge == id(0) && (along - 0.5).abs() < 0.05);
        assert_eq!(grab(&[], Vec2::ZERO), None, "inside isn't on the outline");
        // Reach is a size on screen, not on the stage.
        let near = t.world.transform_point2(Vec2::new(20.0, 0.0)) + Vec2::new(0.0, 5.0);
        let zoomed = Affine2::from_scale(Vec2::splat(10.0));
        assert_eq!(t.grab_at(&[], Affine2::IDENTITY, near, 1.0), Some(Grab::Point(id(0))));
        assert_eq!(t.grab_at(&[], zoomed, zoomed.transform_point2(near), 1.0), None);
    }

    #[test]
    fn selected_points_are_forgotten_when_the_shape_has_others() {
        let t = square();
        let selected = Selected::of(&t, vec![id(2), id(0), id(2)]);
        assert_eq!(selected.within(&t), [id(0), id(2)]);
        let mut moved = t.clone();
        moved.shape.paths[0].path = rect_path(Vec2::ONE, Vec2::splat(5.0));
        assert_eq!(selected.within(&moved).len(), 2, "the same points, elsewhere");
        let split = PointEdit::Split { edges: vec![id(0)], t: 0.5 };
        let mut other = t.clone();
        other.shape = backstage_core::outline::edited(&t.shape, &split).unwrap();
        assert!(selected.within(&other).is_empty());
        assert!(selected.within(&Target { node: FREE_BALL, ..t }).is_empty());
    }

    #[test]
    fn the_add_button_splits_between_selected_points() {
        let t = square();
        assert_eq!(t.edges_between(&[id(1)]), [id(1)]);
        assert_eq!(t.edges_between(&[id(0), id(3)]), [id(3)], "round the seam");
        assert_eq!(t.edges_between(&[id(0), id(2)]), [], "not neighbours");
        let all = [id(0), id(1), id(2), id(3)];
        let edit = t.action(&all, PointsAction::Add).unwrap();
        assert_eq!(after(&edit), Some(vec![id(1), id(3), id(5), id(7)]));
        assert_eq!(t.action(&[], PointsAction::Delete), None);
    }

    #[test]
    fn buttons_are_on_when_they_would_do_something() {
        let s = square().state(&[id(0)]);
        assert_eq!((s.shape, s.selected, s.add, s.corner, s.smooth), (true, 1, true, false, true));
        assert!(s.delete);
        let s = square().state(&[id(0), id(1)]);
        assert!(s.add && !s.delete, "two points are too few to leave: {s:?}");
        let s = circle().state(&[id(0)]);
        assert_eq!((s.corner, s.smooth), (true, false));
        let s = circle().state(&[]);
        assert_eq!(s, PointsState { shape: true, ..Default::default() });
    }

    #[test]
    fn a_dragged_point_follows_the_pointer_and_snaps_on_the_stage() {
        let project = sample::bounce();
        let world = backstage_core::World::default();
        let scene = backstage_core::evaluate(&project, &world, backstage_core::Time::ZERO);
        let t = Target::of(&project, &scene, STAGE, GROUND).unwrap();
        let start = t.world.transform_point2(t.point(id(0)).unwrap());
        // Pressed a little off the point: it keeps that offset.
        let from = start + Vec2::new(1.0, -1.0);
        let drag = PointDrag {
            target: t.clone(),
            grab: Grab::Point(id(0)),
            points: vec![id(0)],
            from,
            alone: false,
            shift: false,
            live: true,
        };
        let landed = |spacing: f32| {
            let command = drag.command(&project, from + Vec2::new(13.0, -8.0), Vec2::ZERO, spacing).unwrap();
            let mut after = project.clone();
            command.apply(&mut after).unwrap();
            let after = Target::of(&after, &scene, STAGE, GROUND).unwrap();
            t.world.transform_point2(after.point(id(0)).unwrap())
        };
        assert!(landed(0.0).abs_diff_eq(start + Vec2::new(13.0, -8.0), 1e-2));
        let on_grid = landed(10.0);
        assert!((on_grid / 10.0).abs_diff_eq((on_grid / 10.0).round(), 1e-3), "{on_grid}");
        assert!(drag.command(&project, from, Vec2::ZERO, 0.0).is_none(), "back where it was");
    }
}
