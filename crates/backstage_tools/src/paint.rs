//! A shape's fills and strokes in the Properties panel (EP-19): what each
//! path is painted with, and the edits that change it.
//!
//! Paint is part of a shape's art, so every edit is a `SetNodeKind` with
//! the whole shape, which undoes exactly. The model and the edits are plain
//! data, tested without GTK; [`crate::properties`] shows them.

use crate::properties::moved;
use crate::relief::control_box;
use backstage_core::shape::MAX_GRADIENT_STOPS;
use backstage_core::{
    Color, CompId, GradientStop, LineCap, LineJoin, NodeId, NodeKind, Paint, PathCmd, Project, Stroke,
    StyledPath, Vec2,
};
use backstage_edit::{Command, Entry};

/// Which of a path's paints.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Fill,
    Stroke,
}

/// What kind of paint, in the order the dropdown lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaintKind {
    None,
    Solid,
    Linear,
    Radial,
}

impl PaintKind {
    pub const ALL: [PaintKind; 4] = [PaintKind::None, PaintKind::Solid, PaintKind::Linear, PaintKind::Radial];

    pub fn of(paint: Option<&Paint>) -> Self {
        match paint {
            None => PaintKind::None,
            Some(Paint::Solid(_)) => PaintKind::Solid,
            Some(Paint::LinearGradient { .. }) => PaintKind::Linear,
            Some(Paint::RadialGradient { .. }) => PaintKind::Radial,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            PaintKind::None => "None",
            PaintKind::Solid => "Solid",
            PaintKind::Linear => "Linear",
            PaintKind::Radial => "Radial",
        }
    }
}

/// The caps and joins, as their dropdowns list them.
pub const CAPS: [LineCap; 3] = [LineCap::Round, LineCap::Butt, LineCap::Square];
pub const JOINS: [LineJoin; 3] = [LineJoin::Round, LineJoin::Miter, LineJoin::Bevel];

/// One of a gradient's numbers, in the shape's units.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    StartX,
    StartY,
    EndX,
    EndY,
    CenterX,
    CenterY,
    Radius,
}

impl End {
    pub const ALL: [End; 7] =
        [End::StartX, End::StartY, End::EndX, End::EndY, End::CenterX, End::CenterY, End::Radius];

    pub fn label(self) -> &'static str {
        match self {
            End::StartX => "Start X",
            End::StartY => "Start Y",
            End::EndX => "End X",
            End::EndY => "End Y",
            End::CenterX => "Center X",
            End::CenterY => "Center Y",
            End::Radius => "Radius",
        }
    }

    /// `paint`'s value of this number, if its kind has it.
    pub fn get(self, paint: &Paint) -> Option<f32> {
        match (self, paint) {
            (End::StartX, Paint::LinearGradient { start, .. }) => Some(start.x),
            (End::StartY, Paint::LinearGradient { start, .. }) => Some(start.y),
            (End::EndX, Paint::LinearGradient { end, .. }) => Some(end.x),
            (End::EndY, Paint::LinearGradient { end, .. }) => Some(end.y),
            (End::CenterX, Paint::RadialGradient { center, .. }) => Some(center.x),
            (End::CenterY, Paint::RadialGradient { center, .. }) => Some(center.y),
            (End::Radius, Paint::RadialGradient { radius, .. }) => Some(*radius),
            _ => None,
        }
    }

    fn slot(self, paint: &mut Paint) -> Option<&mut f32> {
        match (self, paint) {
            (End::StartX, Paint::LinearGradient { start, .. }) => Some(&mut start.x),
            (End::StartY, Paint::LinearGradient { start, .. }) => Some(&mut start.y),
            (End::EndX, Paint::LinearGradient { end, .. }) => Some(&mut end.x),
            (End::EndY, Paint::LinearGradient { end, .. }) => Some(&mut end.y),
            (End::CenterX, Paint::RadialGradient { center, .. }) => Some(&mut center.x),
            (End::CenterY, Paint::RadialGradient { center, .. }) => Some(&mut center.y),
            (End::Radius, Paint::RadialGradient { radius, .. }) => Some(radius),
            _ => None,
        }
    }
}

/// Decimals the fields show: a gradient's ends, a stop's offset, and a
/// stroke's width and miter limit.
pub const END_DIGITS: u32 = 1;
pub const OFFSET_DIGITS: u32 = 2;
pub const STROKE_DIGITS: u32 = 2;

/// A path's paints, as Properties shows them.
#[derive(Debug, Clone, PartialEq)]
pub struct PathView {
    /// "1 · fill", "2 · fill and stroke", …
    pub label: String,
    pub fill: Option<Paint>,
    pub stroke: Option<Stroke>,
}

impl PathView {
    pub fn paint(&self, part: Part) -> Option<&Paint> {
        match part {
            Part::Fill => self.fill.as_ref(),
            Part::Stroke => self.stroke.as_ref().map(|s| &s.paint),
        }
    }
}

/// A shape's paths, as Properties shows them.
#[derive(Debug, Clone, PartialEq)]
pub struct PaintSlot {
    pub paths: Vec<PathView>,
}

impl PaintSlot {
    /// For shapes with at least one path.
    pub fn build(kind: &NodeKind) -> Option<Self> {
        let NodeKind::Shape(shape) = kind else { return None };
        if shape.paths.is_empty() {
            return None;
        }
        let view = |(i, p): (usize, &StyledPath)| {
            let paints = match (&p.fill, &p.stroke) {
                (Some(_), Some(_)) => "fill and stroke",
                (Some(_), None) => "fill",
                (None, Some(_)) => "stroke",
                (None, None) => "no paint",
            };
            PathView {
                label: format!("{} · {paints}", i + 1),
                fill: p.fill.clone(),
                stroke: p.stroke.clone(),
            }
        };
        Some(PaintSlot { paths: shape.paths.iter().enumerate().map(view).collect() })
    }
}

/// A gradient's stops; empty for a solid colour.
pub fn stops(paint: &Paint) -> &[GradientStop] {
    match paint {
        Paint::Solid(_) => &[],
        Paint::LinearGradient { stops, .. } | Paint::RadialGradient { stops, .. } => stops,
    }
}

/// The colour the paint's button shows: a solid's own, or stop `stop`'s.
pub fn color(paint: &Paint, stop: usize) -> Option<Color> {
    match paint {
        Paint::Solid(color) => Some(*color),
        _ => stops(paint).get(stop).map(|s| s.color),
    }
}

/// Where stop `stop` can move without passing its neighbours (nor jumping,
/// if an imported one lies outside them already).
pub fn offset_range(stops: &[GradientStop], stop: usize) -> (f32, f32) {
    let own = stops.get(stop).map_or(0.0, |s| s.offset);
    let below = stop.checked_sub(1).and_then(|i| stops.get(i)).map_or(0.0, |s| s.offset);
    let above = stops.get(stop + 1).map_or(1.0, |s| s.offset);
    (below.min(own), above.max(own))
}

/// Where a stop added beside `stop` goes: after it, or before the last.
pub fn added_at(stops: &[GradientStop], stop: usize) -> usize {
    (stop + 1).min(stops.len().saturating_sub(1))
}

pub fn can_add(stops: &[GradientStop]) -> bool {
    (2..MAX_GRADIENT_STOPS).contains(&stops.len())
}

pub fn can_remove(stops: &[GradientStop]) -> bool {
    stops.len() > 2
}

/// A change to one path's paint, as Properties asks for it. Numbers count
/// only if they change what the field shows.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PaintEdit {
    Kind(Part, PaintKind),
    /// A solid's colour, or this stop's.
    Color(Part, usize, Color),
    Offset(Part, usize, f64),
    /// A stop beside this one, halfway to the next (the last: from the one
    /// before).
    AddStop(Part, usize),
    RemoveStop(Part, usize),
    End(Part, End, f64),
    Width(f64),
    Cap(LineCap),
    Join(LineJoin),
    MiterLimit(f64),
}

/// A `SetNodeKind` making `edit` to path `path` of `node`, or `None` if it
/// changes nothing, or `node` isn't a shape (or what it names isn't there).
pub fn paint_edit(
    project: &Project,
    comp: CompId,
    node: NodeId,
    path: usize,
    edit: PaintEdit,
) -> Option<Entry> {
    let current = &project.compositions.get(&comp)?.nodes.get(&node)?.kind;
    let NodeKind::Shape(shape) = current else { return None };
    let mut shape = shape.clone();
    apply(shape.paths.get_mut(path)?, edit)?;
    let kind = NodeKind::Shape(shape);
    (kind != *current).then(|| Entry::Do(Command::SetNodeKind { comp, node, kind: Box::new(kind) }))
}

fn apply(path: &mut StyledPath, edit: PaintEdit) -> Option<()> {
    match edit {
        PaintEdit::Kind(part, kind) => set_kind(path, part, kind),
        PaintEdit::Color(part, stop, new) => {
            let slot = match paint_mut(path, part)? {
                Paint::Solid(color) => color,
                gradient => &mut stops_mut(gradient)?.get_mut(stop)?.color,
            };
            // As files keep it, so a saved project reads back the same.
            let [r, g, b, a] = new.to_rgba8();
            if slot.to_rgba8() != [r, g, b, a] {
                *slot = Color::rgba8(r, g, b, a);
            }
            Some(())
        }
        PaintEdit::Offset(part, stop, offset) => {
            let stops = stops_mut(paint_mut(path, part)?)?;
            let (lo, hi) = offset_range(stops, stop);
            set(&mut stops.get_mut(stop)?.offset, offset.clamp(lo as f64, hi as f64), OFFSET_DIGITS)
        }
        PaintEdit::AddStop(part, stop) => {
            let stops = stops_mut(paint_mut(path, part)?)?;
            if stop >= stops.len() || !can_add(stops) {
                return None;
            }
            let at = added_at(stops, stop);
            let new = halfway(stops[at - 1], stops[at]);
            stops.insert(at, new);
            Some(())
        }
        PaintEdit::RemoveStop(part, stop) => {
            let stops = stops_mut(paint_mut(path, part)?)?;
            if stop >= stops.len() || !can_remove(stops) {
                return None;
            }
            stops.remove(stop);
            Some(())
        }
        PaintEdit::End(part, end, value) => {
            let value = if end == End::Radius { value.clamp(0.0, f64::MAX) } else { value };
            set(end.slot(paint_mut(path, part)?)?, value, END_DIGITS)
        }
        PaintEdit::Width(width) => {
            set(&mut path.stroke.as_mut()?.width, width.clamp(0.0, f64::MAX), STROKE_DIGITS)
        }
        PaintEdit::MiterLimit(limit) => {
            set(&mut path.stroke.as_mut()?.miter_limit, limit.clamp(1.0, f64::MAX), STROKE_DIGITS)
        }
        PaintEdit::Cap(cap) => {
            path.stroke.as_mut()?.cap = cap;
            Some(())
        }
        PaintEdit::Join(join) => {
            path.stroke.as_mut()?.join = join;
            Some(())
        }
    }
}

/// Sets `slot` if `value` shows as something else in a field of `digits`.
fn set(slot: &mut f32, value: f64, digits: u32) -> Option<()> {
    if !value.is_finite() || !moved(*slot, value, digits) {
        return None;
    }
    *slot = value as f32;
    Some(())
}

fn paint_mut(path: &mut StyledPath, part: Part) -> Option<&mut Paint> {
    match part {
        Part::Fill => path.fill.as_mut(),
        Part::Stroke => path.stroke.as_mut().map(|s| &mut s.paint),
    }
}

fn stops_mut(paint: &mut Paint) -> Option<&mut Vec<GradientStop>> {
    match paint {
        Paint::Solid(_) => None,
        Paint::LinearGradient { stops, .. } | Paint::RadialGradient { stops, .. } => Some(stops),
    }
}

fn halfway(a: GradientStop, b: GradientStop) -> GradientStop {
    let mid = |a: f32, b: f32| (a + b) / 2.0;
    let (c, d) = (a.color, b.color);
    let color = Color { r: mid(c.r, d.r), g: mid(c.g, d.g), b: mid(c.b, d.b), a: mid(c.a, d.a) };
    let [r, g, b8, alpha] = color.to_rgba8();
    GradientStop { offset: mid(a.offset, b.offset), color: Color::rgba8(r, g, b8, alpha) }
}

/// Gives `part` a paint of `kind`, keeping what the old one had: its colour
/// or its stops. A new gradient spans the path.
fn set_kind(path: &mut StyledPath, part: Part, kind: PaintKind) -> Option<()> {
    let old = match part {
        Part::Fill => path.fill.clone(),
        Part::Stroke => path.stroke.as_ref().map(|s| s.paint.clone()),
    };
    if PaintKind::of(old.as_ref()) == kind {
        return None;
    }
    let first = old.as_ref().and_then(|p| color(p, 0)).unwrap_or(Color::BLACK);
    let kept = || match old.as_ref().map(stops) {
        Some(stops) if !stops.is_empty() => stops.to_vec(),
        _ => vec![
            GradientStop { offset: 0.0, color: first },
            GradientStop { offset: 1.0, color: Color { a: 0.0, ..first } },
        ],
    };
    let new = match kind {
        PaintKind::None => None,
        PaintKind::Solid => Some(Paint::Solid(first)),
        PaintKind::Linear => {
            let (start, end) = span(&path.path);
            Some(Paint::LinearGradient { start, end, stops: kept() })
        }
        PaintKind::Radial => {
            let (center, radius) = disc(&path.path);
            Some(Paint::RadialGradient { center, radius, stops: kept() })
        }
    };
    match part {
        Part::Fill => path.fill = new,
        Part::Stroke => {
            path.stroke = match (new, path.stroke.take()) {
                (None, _) => None,
                (Some(paint), Some(stroke)) => Some(Stroke { paint, ..stroke }),
                (Some(paint), None) => Some(Stroke { paint, ..Stroke::solid(Color::BLACK, 1.0) }),
            }
        }
    }
    Some(())
}

/// To the tenth the fields show, so they show a new gradient exactly.
fn tenth(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

/// Across the path's middle, left to right, or top to bottom if it's too
/// narrow for the fields to show a width. Never from a point to itself,
/// which would draw as one flat colour.
fn span(path: &[PathCmd]) -> (Vec2, Vec2) {
    let (lo, hi) = control_box(path);
    let mid = (lo + hi) / 2.0;
    let (left, right, top, bottom) = (tenth(lo.x), tenth(hi.x), tenth(lo.y), tenth(hi.y));
    if right > left {
        (Vec2::new(left, tenth(mid.y)), Vec2::new(right, tenth(mid.y)))
    } else if bottom > top {
        (Vec2::new(tenth(mid.x), top), Vec2::new(tenth(mid.x), bottom))
    } else {
        (Vec2::new(left, top), Vec2::new(tenth(left + 0.1), top))
    }
}

/// From the path's middle to its farther side.
fn disc(path: &[PathCmd]) -> (Vec2, f32) {
    let (lo, hi) = control_box(path);
    let mid = (lo + hi) / 2.0;
    let size = hi - lo;
    (Vec2::new(tenth(mid.x), tenth(mid.y)), tenth(size.x.max(size.y) / 2.0).max(0.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::Shape;
    use backstage_core::sample::{self, ids::*};

    const RED: Color = Color::rgb8(0xff, 0, 0);
    const BLUE: Color = Color::rgb8(0, 0, 0xff);

    /// The bounce sample with the ground a red 40 × 20 box at (10, 20), and
    /// a second path, a blue line.
    fn project() -> Project {
        let mut project = sample::bounce();
        let box_path = backstage_core::shape::rect_path(Vec2::new(10.0, 20.0), Vec2::new(40.0, 20.0));
        let line = vec![PathCmd::MoveTo(Vec2::new(5.0, 0.0)), PathCmd::LineTo(Vec2::new(5.0, 30.0))];
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.get_mut(&GROUND).unwrap().kind = NodeKind::Shape(Shape {
            paths: vec![
                StyledPath::new(box_path, Some(Paint::Solid(RED)), None),
                StyledPath::new(line, None, Some(Stroke::solid(BLUE, 3.0))),
            ],
            ..Shape::default()
        });
        project
    }

    fn path(project: &Project, i: usize) -> StyledPath {
        match &project.compositions[&STAGE].nodes[&GROUND].kind {
            NodeKind::Shape(shape) => shape.paths[i].clone(),
            other => panic!("not a shape: {other:?}"),
        }
    }

    fn try_edit(project: &Project, i: usize, edit: PaintEdit) -> Option<Entry> {
        paint_edit(project, STAGE, GROUND, i, edit)
    }

    /// Applies `edit`, checks that it undoes exactly and leaves the other
    /// path alone, and returns the edited project.
    fn edited(project: &Project, i: usize, edit: PaintEdit) -> Project {
        let Some(Entry::Do(cmd)) = try_edit(project, i, edit) else { panic!("no edit for {edit:?}") };
        let mut after = project.clone();
        let inverse = cmd.apply(&mut after).unwrap();
        let mut undone = after.clone();
        inverse.apply(&mut undone).unwrap();
        assert_eq!(undone, *project, "{edit:?} undoes exactly");
        assert_eq!(path(&after, 1 - i), path(project, 1 - i), "{edit:?} left the other path alone");
        after
    }

    fn fill_stops(project: &Project) -> Vec<(f32, Color)> {
        stops(path(project, 0).fill.as_ref().unwrap()).iter().map(|s| (s.offset, s.color)).collect()
    }

    #[test]
    fn paths_are_listed_by_what_paints_them() {
        let project = project();
        let kind = &project.compositions[&STAGE].nodes[&GROUND].kind;
        let slot = PaintSlot::build(kind).unwrap();
        let labels: Vec<_> = slot.paths.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["1 · fill", "2 · stroke"]);
        assert_eq!(slot.paths[1].paint(Part::Stroke), Some(&Paint::Solid(BLUE)));
        let ball = &project.compositions[&STAGE].nodes[&FREE_BALL].kind;
        assert_eq!(PaintSlot::build(ball), None, "an instance");
        assert_eq!(PaintSlot::build(&NodeKind::Shape(Shape::default())), None, "no paths");
    }

    #[test]
    fn colours_change_as_files_keep_them() {
        let project = project();
        let near = Color { r: 0.1234, g: 0.5, b: 0.9, a: 0.5 };
        let after = edited(&project, 0, PaintEdit::Color(Part::Fill, 0, near));
        let Some(Paint::Solid(color)) = path(&after, 0).fill else { panic!() };
        assert_eq!(color, color.to_string().parse().unwrap(), "reads back the same");
        assert_eq!(color.to_rgba8(), near.to_rgba8());
        assert_eq!(try_edit(&after, 0, PaintEdit::Color(Part::Fill, 0, near)), None, "shown already");
        assert_eq!(try_edit(&project, 0, PaintEdit::Color(Part::Stroke, 0, near)), None, "no stroke");
    }

    #[test]
    fn a_solid_becomes_a_gradient_across_its_path_and_back() {
        let project = project();
        let linear = edited(&project, 0, PaintEdit::Kind(Part::Fill, PaintKind::Linear));
        let clear = Color::rgba8(0xff, 0, 0, 0);
        let faded =
            vec![GradientStop { offset: 0.0, color: RED }, GradientStop { offset: 1.0, color: clear }];
        assert_eq!(
            path(&linear, 0).fill,
            Some(Paint::LinearGradient {
                start: Vec2::new(10.0, 30.0),
                end: Vec2::new(50.0, 30.0),
                stops: faded.clone()
            })
        );
        let radial = edited(&linear, 0, PaintEdit::Kind(Part::Fill, PaintKind::Radial));
        let expected = Paint::RadialGradient { center: Vec2::new(30.0, 30.0), radius: 20.0, stops: faded };
        assert_eq!(path(&radial, 0).fill, Some(expected), "the same stops");
        let solid = edited(&radial, 0, PaintEdit::Kind(Part::Fill, PaintKind::Solid));
        assert_eq!(path(&solid, 0).fill, Some(Paint::Solid(RED)), "the first stop's colour");
        assert_eq!(try_edit(&project, 0, PaintEdit::Kind(Part::Fill, PaintKind::Solid)), None);
        let none = edited(&project, 0, PaintEdit::Kind(Part::Fill, PaintKind::None));
        assert_eq!(path(&none, 0).fill, None);
    }

    #[test]
    fn a_vertical_lines_gradient_runs_down_it_and_keeps_its_stroke() {
        let mut project = project();
        let NodeKind::Shape(shape) =
            &mut project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap().kind
        else {
            panic!()
        };
        shape.paths[1].stroke.as_mut().unwrap().cap = LineCap::Butt;
        let after = edited(&project, 1, PaintEdit::Kind(Part::Stroke, PaintKind::Linear));
        let stroke = path(&after, 1).stroke.unwrap();
        assert_eq!((stroke.width, stroke.cap), (3.0, LineCap::Butt));
        let Paint::LinearGradient { start, end, .. } = stroke.paint else { panic!() };
        assert_eq!((start, end), (Vec2::new(5.0, 0.0), Vec2::new(5.0, 30.0)));
    }

    #[test]
    fn a_new_linear_gradient_never_starts_where_it_ends() {
        let line = |x: f32, y: f32| {
            span(&[PathCmd::MoveTo(Vec2::new(5.0, 0.0)), PathCmd::LineTo(Vec2::new(5.0 + x, y))])
        };
        let down = (Vec2::new(5.0, 0.0), Vec2::new(5.0, 30.0));
        assert_eq!(line(0.02, 30.0), down, "too narrow to show a width");
        assert_eq!(line(0.0, 0.0), (Vec2::new(5.0, 0.0), Vec2::new(5.1, 0.0)), "a dot");
        assert_eq!(line(0.02, 0.02), (Vec2::new(5.0, 0.0), Vec2::new(5.1, 0.0)));
    }

    #[test]
    fn a_new_stroke_is_thin_and_black_and_its_fields_change_alone() {
        let project = project();
        let with = edited(&project, 0, PaintEdit::Kind(Part::Stroke, PaintKind::Solid));
        let new = Stroke::solid(Color::BLACK, 1.0);
        assert_eq!(path(&with, 0).stroke, Some(new.clone()));
        for (edit, expected) in [
            (PaintEdit::Width(2.5), Stroke { width: 2.5, ..new.clone() }),
            (PaintEdit::Cap(LineCap::Square), Stroke { cap: LineCap::Square, ..new.clone() }),
            (PaintEdit::Join(LineJoin::Miter), Stroke { join: LineJoin::Miter, ..new.clone() }),
            (PaintEdit::MiterLimit(10.0), Stroke { miter_limit: 10.0, ..new.clone() }),
        ] {
            assert_eq!(path(&edited(&with, 0, edit), 0).stroke, Some(expected));
            assert_eq!(try_edit(&project, 0, edit), None, "{edit:?} without a stroke");
        }
        for same in [
            PaintEdit::Width(1.001),
            PaintEdit::Cap(LineCap::Round),
            PaintEdit::Join(LineJoin::Round),
            PaintEdit::MiterLimit(4.0),
            PaintEdit::Width(f64::NAN),
        ] {
            assert_eq!(try_edit(&with, 0, same), None, "{same:?} shows no change");
        }
        let gone = edited(&with, 0, PaintEdit::Kind(Part::Stroke, PaintKind::None));
        assert_eq!(path(&gone, 0).stroke, None);
    }

    #[test]
    fn stops_are_added_halfway_up_to_the_renderers_limit_and_removed_down_to_two() {
        let project = edited(&project(), 0, PaintEdit::Kind(Part::Fill, PaintKind::Linear));
        assert_eq!(try_edit(&project, 0, PaintEdit::RemoveStop(Part::Fill, 0)), None, "two stay");
        let mut full = edited(&project, 0, PaintEdit::AddStop(Part::Fill, 0));
        assert_eq!(fill_stops(&full)[1], (0.5, Color::rgba8(0xff, 0, 0, 128)));
        let last = edited(&full, 0, PaintEdit::AddStop(Part::Fill, 2));
        assert_eq!(fill_stops(&last)[2].0, 0.75, "beside the last goes before it");
        let removed = edited(&full, 0, PaintEdit::RemoveStop(Part::Fill, 0));
        assert_eq!(fill_stops(&removed)[0].0, 0.5);
        while fill_stops(&full).len() < MAX_GRADIENT_STOPS {
            full = edited(&full, 0, PaintEdit::AddStop(Part::Fill, 0));
        }
        assert_eq!(try_edit(&full, 0, PaintEdit::AddStop(Part::Fill, 0)), None);
        assert_eq!(try_edit(&full, 0, PaintEdit::AddStop(Part::Fill, 99)), None, "no such stop");
    }

    #[test]
    fn a_stop_moves_only_between_its_neighbours() {
        let project = edited(&project(), 0, PaintEdit::Kind(Part::Fill, PaintKind::Linear));
        let project = edited(&project, 0, PaintEdit::AddStop(Part::Fill, 0));
        let moved = edited(&project, 0, PaintEdit::Offset(Part::Fill, 1, 0.25));
        assert_eq!(fill_stops(&moved)[1].0, 0.25);
        let past = edited(&moved, 0, PaintEdit::Offset(Part::Fill, 0, 0.9));
        assert_eq!(fill_stops(&past)[0].0, 0.25, "stopped at the next");
        let close = edited(&project, 0, PaintEdit::Offset(Part::Fill, 1, 0.254));
        let close = edited(&close, 0, PaintEdit::Offset(Part::Fill, 0, 0.246));
        let beyond = PaintEdit::Offset(Part::Fill, 0, 0.9);
        assert_eq!(try_edit(&close, 0, beyond), None, "stopped where it shows the same");
        assert_eq!(try_edit(&moved, 0, PaintEdit::Offset(Part::Fill, 1, 0.251)), None, "shows the same");
        let odd = [0.8, 0.3].map(|offset| GradientStop { offset, color: RED });
        assert_eq!(offset_range(&odd, 0), (0.0, 0.8), "an imported one out of order doesn't jump");
    }

    #[test]
    fn a_gradients_ends_change_one_number_and_only_its_own_kinds() {
        let project = edited(&project(), 0, PaintEdit::Kind(Part::Fill, PaintKind::Radial));
        let after = edited(&project, 0, PaintEdit::End(Part::Fill, End::Radius, 7.5));
        let Some(Paint::RadialGradient { center, radius, .. }) = path(&after, 0).fill else { panic!() };
        assert_eq!((center, radius), (Vec2::new(30.0, 30.0), 7.5));
        let none = edited(&project, 0, PaintEdit::End(Part::Fill, End::Radius, -3.0));
        let Some(Paint::RadialGradient { radius, .. }) = path(&none, 0).fill else { panic!() };
        assert_eq!(radius, 0.0, "never negative");
        assert_eq!(try_edit(&project, 0, PaintEdit::End(Part::Fill, End::StartX, 7.5)), None, "not linear");
        assert_eq!(try_edit(&project, 0, PaintEdit::End(Part::Fill, End::CenterX, 30.04)), None);
    }

    #[test]
    fn missing_paths_and_other_nodes_have_nothing_to_edit() {
        let project = project();
        let edit = PaintEdit::Kind(Part::Fill, PaintKind::Linear);
        assert_eq!(try_edit(&project, 2, edit), None);
        assert_eq!(paint_edit(&project, STAGE, FREE_BALL, 0, edit), None);
    }
}
