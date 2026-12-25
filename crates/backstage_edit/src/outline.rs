//! Editing a path's points (DE-4): what the stage's Points tool does to a
//! shape, as pure functions.
//!
//! A path is edited as its contours: points, and the edge from each to the
//! next. Only what an edit touches changes, so files keep small diffs: a
//! quadratic edge becomes a cubic only once it's bent or its end moves.
//!
//! - **Corner or smooth is worked out, not stored:** a point is smooth when
//!   both its handles are there and lie on one line through it.
//! - **Relief follows:** a relief layer whose outline is the path's gets
//!   the same edit, and so does a line along one of its contours
//!   ([`lines`]); one that already differs is left alone.
//! - Edits that move points keep the structure (how many contours and
//!   points there are), and those that add or remove them don't move the
//!   rest, so an edit can be repeated on other versions of a drawing.

use backstage_core::shape::{PathCmd, ReliefLayer, Shape};
use glam::{Affine2, Vec2};
use std::collections::BTreeMap;

/// Ends closer than this, in local units, are one point: SVG arcs come back
/// to their start with a little rounding.
pub(crate) const SAME: f32 = 1e-3;
/// How far from one line a smooth point's handles may turn: a little
/// always, and more when the handles are so short that an SVG's rounding to
/// two decimals could have done it (this far sideways, in local units).
const SMOOTH_DEGREES: f32 = 1.5;
const ROUNDED_DEGREES: f32 = 10.0;
const ROUNDING: f32 = 0.015;
/// Bending holds an edge no nearer its ends than this: closer, the handles
/// would fly off to keep up.
const BEND_REACH: f32 = 0.15;

/// How far a relief line may stray from its curve, in local units.
const LINE_TOLERANCE: f32 = 0.05;
/// How deep a new groove is, for how wide it is.
const GROOVE_DEPTH: f32 = 1.5;

/// The edge from one point to the next.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Edge {
    Line,
    Quad(Vec2),
    Cubic(Vec2, Vec2),
}

/// One contour: `edges[i]` goes from `points[i]` to the next point, round
/// to the first again when closed.
#[derive(Debug, Clone, PartialEq)]
pub struct Contour {
    points: Vec<Vec2>,
    edges: Vec<Edge>,
    closed: bool,
    /// The file spells out a straight closing edge before its `Close`.
    spelled: bool,
}

/// A path as its contours.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Outline {
    pub contours: Vec<Contour>,
}

/// Which side of a point a handle is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Side {
    /// On the edge that arrives.
    In,
    /// On the edge that leaves.
    Out,
}

impl Side {
    pub const BOTH: [Side; 2] = [Side::In, Side::Out];

    fn other(self) -> Side {
        if self == Side::In { Side::Out } else { Side::In }
    }
}

/// A point of a shape (or the edge that leaves it): its path, contour, and
/// place in the contour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PointId {
    pub path: usize,
    pub contour: usize,
    pub point: usize,
}

/// An edit to a shape's points, in the shape's own space.
#[derive(Debug, Clone, PartialEq)]
pub enum PointEdit {
    /// Moves points, and their handles with them.
    Move { points: Vec<PointId>, delta: Vec2 },
    /// Drags the place `t` along an edge by `delta`; a straight edge
    /// becomes a curve. Smooth ends stay smooth.
    Bend { edge: PointId, t: f32, delta: Vec2 },
    /// Moves a handle. A smooth point's other handle turns with it, unless
    /// `alone`.
    Handle { point: PointId, side: Side, to: Vec2, alone: bool },
    /// Adds a point `t` along each edge, without changing the curve.
    Split { edges: Vec<PointId>, t: f32 },
    /// Removes points, joining the edges on either side. A contour left
    /// with nothing to draw goes too, but never the shape's last.
    Delete { points: Vec<PointId> },
    /// Takes away points' handles.
    Corner { points: Vec<PointId> },
    /// Lines points' handles up, making those that are missing.
    Smooth { points: Vec<PointId> },
}

fn cubic(edge: Edge, from: Vec2, to: Vec2) -> (Vec2, Vec2) {
    match edge {
        Edge::Line => (from, to),
        Edge::Quad(c) => (from + (c - from) * (2.0 / 3.0), to + (c - to) * (2.0 / 3.0)),
        Edge::Cubic(a, b) => (a, b),
    }
}

/// The place `t` along the cubic `p`.
pub fn along(p: [Vec2; 4], t: f32) -> Vec2 {
    let ab = p[0].lerp(p[1], t);
    let bc = p[1].lerp(p[2], t);
    let cd = p[2].lerp(p[3], t);
    ab.lerp(bc, t).lerp(bc.lerp(cd, t), t)
}

impl Contour {
    fn new(start: Vec2) -> Self {
        Self { points: vec![start], edges: Vec::new(), closed: false, spelled: false }
    }

    pub fn points(&self) -> &[Vec2] {
        &self.points
    }

    /// Whether it all lies on one line, so it encloses nothing.
    pub(crate) fn is_straight(&self) -> bool {
        let from = self.points[0];
        let all = || (0..self.edge_count()).flat_map(|e| self.curve(e));
        let far = all().max_by(|a, b| a.distance(from).total_cmp(&b.distance(from))).unwrap_or(from);
        let Some(way) = (far - from).try_normalize() else { return true };
        all().all(|p| way.perp_dot(p - from).abs() <= SAME)
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    /// The points at edge `i`'s ends.
    pub fn ends(&self, i: usize) -> (usize, usize) {
        (i, (i + 1) % self.points.len())
    }

    /// Edge `i` as a cubic Bézier (a line's handles are at its ends).
    pub fn curve(&self, i: usize) -> [Vec2; 4] {
        let (a, b) = self.ends(i);
        let (from, to) = (self.points[a], self.points[b]);
        let (c1, c2) = cubic(self.edges[i], from, to);
        [from, c1, c2, to]
    }

    pub fn is_line(&self, i: usize) -> bool {
        self.edges[i] == Edge::Line
    }

    /// The edge on `side` of `point`, unless an open contour ends there.
    fn edge_at(&self, point: usize, side: Side) -> Option<usize> {
        match side {
            Side::Out => (point < self.edges.len()).then_some(point),
            Side::In if point > 0 => Some(point - 1),
            Side::In => self.closed.then(|| self.edges.len() - 1),
        }
    }

    /// Where `point`'s handle on `side` is, or `None` if it has none.
    pub fn handle(&self, point: usize, side: Side) -> Option<Vec2> {
        let edge = self.edge_at(point, side)?;
        let [_, c1, c2, _] = self.curve(edge);
        let at = if side == Side::Out { c1 } else { c2 };
        (at.distance(self.points[point]) > SAME).then_some(at)
    }

    /// Both handles are there, on one line through the point.
    pub fn is_smooth(&self, point: usize) -> bool {
        let p = self.points[point];
        let (Some(a), Some(b)) = (self.handle(point, Side::In), self.handle(point, Side::Out)) else {
            return false;
        };
        let (a, b) = (p - a, b - p);
        let turn = a.angle_to(b).abs();
        let sideways = a.length().min(b.length()) * turn.sin();
        turn <= SMOOTH_DEGREES.to_radians() || (turn <= ROUNDED_DEGREES.to_radians() && sideways <= ROUNDING)
    }

    /// Whether `point` has an edge on both sides, so it can be smooth.
    pub fn is_inner(&self, point: usize) -> bool {
        self.points.len() > 1 && Side::BOTH.iter().all(|&s| self.edge_at(point, s).is_some())
    }

    /// Puts the handle on `side` of `point` at `to`, making its edge a
    /// cubic. An edge left with neither handle is a line again.
    fn set_handle(&mut self, point: usize, side: Side, to: Vec2) {
        let Some(edge) = self.edge_at(point, side) else { return };
        let [from, mut c1, mut c2, end] = self.curve(edge);
        if side == Side::Out {
            c1 = to
        } else {
            c2 = to
        }
        let straight = c1.distance(from) <= SAME && c2.distance(end) <= SAME;
        self.edges[edge] = if straight { Edge::Line } else { Edge::Cubic(c1, c2) };
    }

    fn move_points(&mut self, points: &[usize], delta: Vec2) {
        // Both ends' handles are read before anything moves.
        for i in 0..self.edges.len() {
            let (a, b) = self.ends(i);
            let (a, b) = (points.contains(&a), points.contains(&b));
            if !(a || b) || self.is_line(i) {
                continue;
            }
            let shift = |c: Vec2, moves: bool| if moves { c + delta } else { c };
            let [_, c1, c2, _] = self.curve(i);
            self.edges[i] = match self.edges[i] {
                // Moved whole, it's still a quadratic.
                Edge::Quad(c) if a && b => Edge::Quad(c + delta),
                _ => Edge::Cubic(shift(c1, a), shift(c2, b)),
            };
        }
        for &p in points {
            self.points[p] += delta;
        }
    }

    fn bend(&mut self, edge: usize, t: f32, delta: Vec2) {
        let t = t.clamp(BEND_REACH, 1.0 - BEND_REACH);
        let (a, b) = self.ends(edge);
        let smooth = (self.is_smooth(a), self.is_smooth(b));
        let [from, mut c1, mut c2, to] = self.curve(edge);
        if self.is_line(edge) {
            (c1, c2) = (from.lerp(to, 1.0 / 3.0), from.lerp(to, 2.0 / 3.0));
        }
        // The smallest move of the two handles that takes `t` with it.
        let s = 1.0 - t;
        let (w1, w2) = (3.0 * s * s * t, 3.0 * s * t * t);
        let share = delta / (w1 * w1 + w2 * w2);
        self.edges[edge] = Edge::Cubic(c1 + share * w1, c2 + share * w2);
        if smooth.0 {
            self.turn_partner(a, Side::Out);
        }
        if smooth.1 {
            self.turn_partner(b, Side::In);
        }
    }

    /// Lines up the handle across `point` from the one on `side`, keeping
    /// its length.
    fn turn_partner(&mut self, point: usize, side: Side) {
        let p = self.points[point];
        if let (Some(lead), Some(partner)) = (self.handle(point, side), self.handle(point, side.other())) {
            let away = (p - lead).normalize_or_zero();
            self.set_handle(point, side.other(), p + away * partner.distance(p));
        }
    }

    fn move_handle(&mut self, point: usize, side: Side, to: Vec2, alone: bool) {
        let smooth = self.is_smooth(point);
        self.set_handle(point, side, to);
        if smooth && !alone {
            self.turn_partner(point, side);
        }
    }

    fn split(&mut self, edge: usize, t: f32) {
        let p = self.curve(edge);
        let (first, second) = match self.edges[edge] {
            Edge::Line => (Edge::Line, Edge::Line),
            Edge::Quad(c) => (Edge::Quad(p[0].lerp(c, t)), Edge::Quad(c.lerp(p[3], t))),
            Edge::Cubic(c1, c2) => {
                let (ab, bc, cd) = (p[0].lerp(c1, t), c1.lerp(c2, t), c2.lerp(p[3], t));
                (Edge::Cubic(ab, ab.lerp(bc, t)), Edge::Cubic(bc.lerp(cd, t), cd))
            }
        };
        let at = if first == Edge::Line { p[0].lerp(p[3], t) } else { along(p, t) };
        self.edges[edge] = first;
        self.edges.insert(edge + 1, second);
        self.points.insert(edge + 1, at);
    }

    fn delete(&mut self, point: usize) {
        let (Some(before), Some(after)) = (self.edge_at(point, Side::In), self.edge_at(point, Side::Out))
        else {
            // An open end: its edge goes with it.
            self.points.remove(point);
            if !self.edges.is_empty() {
                self.edges.remove(point.min(self.edges.len() - 1));
            }
            return;
        };
        if before != after {
            let joined = self.joined(point, before, after);
            self.edges[before] = joined;
        }
        self.edges.remove(after);
        self.points.remove(point);
    }

    /// The one edge in place of `before` and `after`, once `point` between
    /// them goes. Without a smooth point the curve keeps its handles; with
    /// one they grow, so that deleting a point just added changes nothing.
    fn joined(&self, point: usize, before: usize, after: usize) -> Edge {
        if self.is_line(before) && self.is_line(after) {
            return Edge::Line;
        }
        let p = self.points[point];
        let ([from, mut c1, h1, _], [_, h2, mut c2, to]) = (self.curve(before), self.curve(after));
        if self.is_smooth(point) {
            let (a, b) = (h1.distance(p), h2.distance(p));
            let t = (a / (a + b)).clamp(0.1, 0.9);
            c1 = from + (c1 - from) / t;
            c2 = to + (c2 - to) / (1.0 - t);
        }
        Edge::Cubic(c1, c2)
    }

    fn corner(&mut self, point: usize) {
        for side in Side::BOTH {
            if self.handle(point, side).is_some() {
                self.set_handle(point, side, self.points[point]);
            }
        }
    }

    fn smooth(&mut self, point: usize) {
        if !self.is_inner(point) || self.is_smooth(point) {
            return;
        }
        let p = self.points[point];
        let n = self.points.len();
        let (before, after) = (self.points[(point + n - 1) % n], self.points[(point + 1) % n]);
        let (h_in, h_out) = (self.handle(point, Side::In), self.handle(point, Side::Out));
        let toward = |h: Vec2| (h - p).normalize_or_zero();
        // Out along the handles there are, or along the neighbours.
        let mut out = match (h_in, h_out) {
            (Some(i), Some(o)) => toward(o) - toward(i),
            (Some(i), None) => -toward(i),
            (None, Some(o)) => toward(o),
            (None, None) => after - before,
        }
        .normalize_or_zero();
        if out == Vec2::ZERO {
            // Doubled back on itself: across it.
            out = toward(after).perp();
        }
        if out == Vec2::ZERO {
            return;
        }
        let length =
            |handle: Option<Vec2>, next: Vec2| handle.map_or(next.distance(p) / 3.0, |h| h.distance(p));
        let (l_in, l_out) = (length(h_in, before), length(h_out, after));
        self.set_handle(point, Side::In, p - out * l_in);
        self.set_handle(point, Side::Out, p + out * l_out);
    }

    /// Too few points to draw anything.
    fn is_spent(&self) -> bool {
        self.points.len() < 2
            || (self.closed && self.points.len() == 2 && self.edges.iter().all(|e| *e == Edge::Line))
    }

    /// The points of a relief line along the contour: its own, and enough
    /// between them to follow its curves. A closed one comes back to its
    /// start. `None` with no edges, as there's no line.
    fn line(&self) -> Option<Vec<Vec2>> {
        let mut points = vec![*self.points.first()?];
        for i in 0..self.edges.len() {
            let p = self.curve(i);
            if !self.is_line(i) {
                // The most a cubic strays from `steps` even chords is
                // 3/4 of this turn over `steps` squared.
                let turn = (p[0] - 2.0 * p[1] + p[2]).length().max((p[1] - 2.0 * p[2] + p[3]).length());
                let steps = (0.75 * turn / LINE_TOLERANCE).sqrt().ceil().clamp(1.0, 256.0) as usize;
                points.extend((1..steps).map(|s| along(p, s as f32 / steps as f32)));
            }
            points.push(p[3]);
        }
        (points.len() > 1).then_some(points)
    }

    fn write(&self, out: &mut Vec<PathCmd>) {
        let Some(&start) = self.points.first() else { return };
        out.push(PathCmd::MoveTo(start));
        // A last point lying on the first is told from the end of an edge
        // back to it only by the closing line being there too.
        let spelled = self.spelled
            || (self.points.len() > 1 && self.points.last().is_some_and(|p| p.distance(start) <= SAME));
        for (i, edge) in self.edges.iter().enumerate() {
            let to = self.points[self.ends(i).1];
            match *edge {
                Edge::Line if self.closed && !spelled && i + 1 == self.edges.len() => {}
                Edge::Line => out.push(PathCmd::LineTo(to)),
                Edge::Quad(c) => out.push(PathCmd::QuadTo(c, to)),
                Edge::Cubic(a, b) => out.push(PathCmd::CubicTo(a, b, to)),
            }
        }
        if self.closed {
            out.push(PathCmd::Close);
        }
    }
}

impl Outline {
    pub fn of(path: &[PathCmd]) -> Self {
        let mut contours: Vec<Contour> = Vec::new();
        for cmd in path {
            if let PathCmd::MoveTo(p) = *cmd {
                contours.push(Contour::new(p));
                continue;
            }
            // Not drawn before a `MoveTo`, nor after a `Close` without one
            // (as the renderer has it), so not kept either.
            let Some(contour) = contours.last_mut().filter(|c| !c.closed) else { continue };
            let (edge, to) = match *cmd {
                PathCmd::MoveTo(_) => unreachable!("handled above"),
                PathCmd::LineTo(p) => (Edge::Line, p),
                PathCmd::QuadTo(c, p) => (Edge::Quad(c), p),
                PathCmd::CubicTo(a, b, p) => (Edge::Cubic(a, b), p),
                PathCmd::Close => {
                    contour.closed = true;
                    let n = contour.points.len();
                    if n > 1 && contour.points[n - 1].distance(contour.points[0]) <= SAME {
                        // Its last edge already came back to the start.
                        contour.points.pop();
                        contour.spelled = contour.edges.last() == Some(&Edge::Line);
                    } else {
                        contour.edges.push(Edge::Line);
                    }
                    continue;
                }
            };
            contour.edges.push(edge);
            contour.points.push(to);
        }
        Self { contours }
    }

    pub(crate) fn contours(&self) -> &[Contour] {
        &self.contours
    }

    /// With only the contours that `keep` says.
    pub(crate) fn only(mut self, keep: impl Fn(&Contour) -> bool) -> Self {
        self.contours.retain(keep);
        self
    }

    pub fn path(&self) -> Vec<PathCmd> {
        let mut out = Vec::new();
        self.contours.iter().for_each(|c| c.write(&mut out));
        out
    }

    /// The place on the outline nearest `p`: contour, edge, how far along
    /// it, and the distance. Measured after `view`, so `p` and the distance
    /// can be on the screen.
    pub fn nearest(&self, view: Affine2, p: Vec2) -> Option<(usize, usize, f32, f32)> {
        const STEPS: usize = 24;
        let mut best: Option<(usize, usize, f32, f32)> = None;
        for (c, contour) in self.contours.iter().enumerate() {
            for e in 0..contour.edge_count() {
                let curve = contour.curve(e).map(|q| view.transform_point2(q));
                let (t, d) = if contour.is_line(e) {
                    let ab = curve[3] - curve[0];
                    let t = ((p - curve[0]).dot(ab) / ab.length_squared().max(1e-12)).clamp(0.0, 1.0);
                    (t, curve[0].lerp(curve[3], t).distance(p))
                } else {
                    let far = |t: f32| along(curve, t).distance(p);
                    let step = 1.0 / STEPS as f32;
                    let mut t = (0..=STEPS)
                        .map(|i| i as f32 * step)
                        .min_by(|a, b| far(*a).total_cmp(&far(*b)))
                        .unwrap_or(0.0);
                    let mut reach = step / 2.0;
                    for _ in 0..12 {
                        for near in [(t - reach).max(0.0), (t + reach).min(1.0)] {
                            if far(near) < far(t) {
                                t = near;
                            }
                        }
                        reach /= 2.0;
                    }
                    (t, far(t))
                };
                if best.is_none_or(|b| d < b.3) {
                    best = Some((c, e, t, d));
                }
            }
        }
        best
    }
}

/// The points of a relief line along each of `path`'s contours that has an
/// edge.
pub fn lines(path: &[PathCmd]) -> Vec<Vec<Vec2>> {
    Outline::of(path).contours.iter().filter_map(Contour::line).collect()
}

/// Whether relief line `points` runs along `line`, one of [`lines`]'.
pub fn same_line(points: &[Vec2], line: &[Vec2]) -> bool {
    points.len() == line.len() && points.iter().zip(line).all(|(a, b)| a.distance(*b) <= SAME)
}

/// Makes the lines in `relief` that ran along the contours of `before` run
/// along those of `after`, which has other contours: what's left of the one
/// each was on. A contour that was on none of them (a hole just cut) gets a
/// line only if every contour had one.
pub(crate) fn follow_lines(relief: &mut Vec<ReliefLayer>, before: &[PathCmd], after: &[PathCmd]) {
    let old = Outline::of(before);
    let old_lines: Vec<_> = old.contours.iter().map(Contour::line).collect();
    let on = |layer: &ReliefLayer| match layer {
        ReliefLayer::Line { points, .. } => {
            old_lines.iter().position(|l| l.as_ref().is_some_and(|l| same_line(points, l)))
        }
        _ => None,
    };
    let mut had: Vec<usize> = relief.iter().filter_map(on).collect();
    if had.is_empty() {
        return;
    }
    had.sort_unstable();
    had.dedup();
    let all = had.len() == old_lines.iter().flatten().count();
    // Each new line, with the old contour most of its edges are part of.
    let new: Vec<(Option<usize>, Vec<Vec2>)> = Outline::of(after)
        .contours
        .iter()
        .filter_map(|c| Some((c, c.line()?)))
        .map(|(c, line)| {
            let mut shared = vec![0; old.contours.len()];
            for middle in (0..c.edge_count()).map(|e| along(c.curve(e), 0.5)) {
                if let Some((from, _, _, far)) = old.nearest(Affine2::IDENTITY, middle)
                    && far <= LINE_TOLERANCE
                {
                    shared[from] += 1;
                }
            }
            let most = (0..shared.len()).max_by_key(|&i| shared[i]).filter(|&i| shared[i] > 0);
            (most, line)
        })
        .collect();
    let layers = std::mem::take(relief);
    for layer in layers {
        let (Some(from), ReliefLayer::Line { width, amount, .. }) = (on(&layer), &layer) else {
            relief.push(layer);
            continue;
        };
        let (width, amount) = (*width, *amount);
        let mine = |of: Option<usize>| of.map_or(all && from == had[0], |of| of == from);
        let lines = new.iter().filter(|(of, _)| mine(*of));
        relief.extend(lines.map(|(_, points)| ReliefLayer::Line { points: points.clone(), width, amount }));
    }
}

/// Relief that carves `path`'s stroke, `width` wide, as a groove (DE-21):
/// one line for each contour, to the hundredth Properties shows.
pub fn grooves(path: &[PathCmd], width: f32) -> Vec<ReliefLayer> {
    let hundredths = |v: f32| (v * 100.0).round() / 100.0;
    let width = hundredths(width).max(0.01);
    let amount = -hundredths(width * GROOVE_DEPTH);
    lines(path).into_iter().map(|points| ReliefLayer::Line { points, width, amount }).collect()
}

/// How many points each contour of each path has: equal for two shapes
/// when a [`PointId`] of one names the same point of the other.
pub fn structure(shape: &Shape) -> Vec<Vec<usize>> {
    let counts = |o: Outline| o.contours.iter().map(|c| c.points.len()).collect();
    shape.paths.iter().map(|p| counts(Outline::of(&p.path))).collect()
}

/// `shape` after `edit`, or `None` if that changes nothing, names what
/// isn't there, or would leave nothing.
pub fn edited(shape: &Shape, edit: &PointEdit) -> Option<Shape> {
    // A drag back to its start mustn't leave a line written as a curve.
    let moves = |delta: &Vec2| delta.is_finite() && delta.length() > SAME;
    let usable = match edit {
        PointEdit::Move { delta, .. } => moves(delta),
        PointEdit::Bend { t, delta, .. } => t.is_finite() && moves(delta),
        PointEdit::Handle { to, .. } => to.is_finite(),
        PointEdit::Split { t, .. } => *t > 0.0 && *t < 1.0,
        _ => true,
    };
    if !usable {
        return None;
    }
    let named: &[PointId] = match edit {
        PointEdit::Move { points, .. }
        | PointEdit::Delete { points }
        | PointEdit::Corner { points }
        | PointEdit::Smooth { points } => points,
        PointEdit::Split { edges, .. } => edges,
        PointEdit::Bend { edge, .. } => std::slice::from_ref(edge),
        PointEdit::Handle { point, .. } => std::slice::from_ref(point),
    };
    // By path and contour, each point once, in order.
    let mut by_contour: BTreeMap<(usize, usize), Vec<usize>> = BTreeMap::new();
    for id in named {
        by_contour.entry((id.path, id.contour)).or_default().push(id.point);
    }
    let mut outlines: BTreeMap<usize, Outline> = BTreeMap::new();
    let on_edge = matches!(edit, PointEdit::Split { .. } | PointEdit::Bend { .. });
    for ((path, contour), points) in &mut by_contour {
        points.sort_unstable();
        points.dedup();
        let outline = match outlines.entry(*path) {
            std::collections::btree_map::Entry::Occupied(o) => o.into_mut(),
            std::collections::btree_map::Entry::Vacant(v) => {
                v.insert(Outline::of(&shape.paths.get(*path)?.path))
            }
        };
        let c = outline.contours.get_mut(*contour)?;
        let count = if on_edge { c.edges.len() } else { c.points.len() };
        if *points.last()? >= count {
            return None;
        }
        match edit {
            PointEdit::Move { delta, .. } => c.move_points(points, *delta),
            PointEdit::Bend { t, delta, .. } => c.bend(points[0], *t, *delta),
            PointEdit::Handle { side, to, alone, .. } => {
                c.edge_at(points[0], *side)?;
                let from = c.handle(points[0], *side).unwrap_or(c.points[points[0]]);
                if from.distance(*to) <= SAME {
                    return None;
                }
                c.move_handle(points[0], *side, *to, *alone);
            }
            // From the end, so the indices before stay right.
            PointEdit::Split { t, .. } => points.iter().rev().for_each(|&e| c.split(e, *t)),
            PointEdit::Delete { .. } => {
                for &p in points.iter().rev() {
                    if !c.points.is_empty() {
                        c.delete(p);
                    }
                }
            }
            PointEdit::Corner { .. } => points.iter().for_each(|&p| c.corner(p)),
            PointEdit::Smooth { .. } => points.iter().for_each(|&p| c.smooth(p)),
        }
    }

    let mut out = shape.clone();
    let mut gone = Vec::new();
    for (path, mut outline) in outlines {
        let deletes = matches!(edit, PointEdit::Delete { .. });
        let before = &shape.paths[path].path;
        // Each contour's line, and what becomes of it.
        let lines: Vec<_> = Outline::of(before)
            .contours
            .iter()
            .zip(&outline.contours)
            .filter_map(|(old, new)| {
                Some((old.line()?, if deletes && new.is_spent() { None } else { new.line() }))
            })
            .collect();
        if deletes {
            outline.contours.retain(|c| !c.is_spent());
        }
        let after = outline.path();
        if after.is_empty() {
            gone.push(path);
        }
        out.relief.retain_mut(|layer| {
            if let ReliefLayer::Line { points, .. } = layer {
                match lines.iter().find(|(old, _)| same_line(points, old)) {
                    Some((_, Some(new))) => points.clone_from(new),
                    Some((_, None)) => return false,
                    None => {}
                }
            } else if let Some(outline) = outline_mut(layer)
                && outline == before
            {
                outline.clone_from(&after);
            }
            true
        });
        out.paths[path].path = after;
    }
    if !gone.is_empty() {
        for &path in gone.iter().rev() {
            out.paths.remove(path);
        }
        out.relief.retain_mut(|layer| outline_mut(layer).is_none_or(|o| !o.is_empty()));
        if out.paths.is_empty() {
            return None;
        }
    }
    (out != *shape).then_some(out)
}

/// A relief layer's outline, for the kinds that have one.
pub(crate) fn outline_mut(layer: &mut ReliefLayer) -> Option<&mut Vec<PathCmd>> {
    match layer {
        ReliefLayer::Solid { path, .. } | ReliefLayer::Over { path, .. } | ReliefLayer::Soft { path, .. } => {
            Some(path)
        }
        ReliefLayer::Line { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::shape::{ellipse_path, rect_path};
    use backstage_core::{Color, Paint, StyledPath};
    use proptest::prelude::*;

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    fn id(point: usize) -> PointId {
        PointId { path: 0, contour: 0, point }
    }

    /// A shape of one path, with a relief layer made from it and one that
    /// isn't.
    fn shape(path: Vec<PathCmd>) -> Shape {
        let mut shape = Shape::single(path.clone(), Some(Paint::Solid(Color::WHITE)), None);
        shape.relief = vec![
            ReliefLayer::Soft { path, lift: 4.0, width: 3.0 },
            ReliefLayer::Over { path: rect_path(v(1.0, 1.0), v(2.0, 2.0)), lift: 1.0, dome: 1.0 },
        ];
        shape
    }

    fn square() -> Shape {
        shape(rect_path(Vec2::ZERO, v(10.0, 10.0)))
    }

    fn circle() -> Shape {
        shape(ellipse_path(Vec2::ZERO, v(10.0, 10.0)))
    }

    fn contour(shape: &Shape) -> Contour {
        Outline::of(&shape.paths[0].path).contours[0].clone()
    }

    fn close(a: Vec2, b: Vec2) -> bool {
        a.distance(b) < 1e-3
    }

    /// Places all along a contour, evenly by edge.
    fn samples(c: &Contour) -> Vec<Vec2> {
        (0..c.edge_count())
            .flat_map(|e| (0..=20).map(move |i| (e, i as f32 / 20.0)))
            .map(|(e, t)| along(c.curve(e), t))
            .collect()
    }

    /// The farthest any place on `a` is from `b`'s outline.
    fn strays(a: &Shape, b: &Shape) -> f32 {
        let b = Outline::of(&b.paths[0].path);
        let far = |p: Vec2| b.nearest(Affine2::IDENTITY, p).unwrap().3;
        samples(&contour(a)).into_iter().map(far).fold(0.0, f32::max)
    }

    #[test]
    fn a_circles_seam_is_one_point_and_a_square_closes_itself() {
        let c = contour(&circle());
        assert_eq!((c.points().len(), c.edge_count()), (4, 4));
        assert!((0..4).all(|p| c.is_smooth(p)));
        let c = contour(&square());
        assert_eq!((c.points().len(), c.edge_count()), (4, 4));
        assert!((0..4).all(|p| !c.is_smooth(p) && c.handle(p, Side::In).is_none()));
    }

    #[test]
    fn moving_a_point_takes_its_handles_and_relief_follows() {
        let after = edited(&circle(), &PointEdit::Move { points: vec![id(0)], delta: v(5.0, 1.0) }).unwrap();
        let (a, b) = (contour(&circle()), contour(&after));
        assert!(close(b.points()[0], v(15.0, 1.0)));
        for side in Side::BOTH {
            assert!(close(b.handle(0, side).unwrap(), a.handle(0, side).unwrap() + v(5.0, 1.0)));
        }
        assert_eq!(b.curve(1), a.curve(1), "an edge away from it is untouched");
        let ReliefLayer::Soft { path, .. } = &after.relief[0] else { panic!() };
        assert_eq!(*path, after.paths[0].path);
        assert_eq!(after.relief[1], circle().relief[1], "a layer of its own outline stays");
    }

    #[test]
    fn a_line_follows_its_contours_curves() {
        let path = circle().paths[0].path.clone();
        let line = &lines(&path)[0];
        assert!(line.first().unwrap().distance(*line.last().unwrap()) < 1e-3, "back to its start");
        // Neither the points nor the chords between them stray.
        for pair in line.windows(2) {
            for p in [pair[0], pair[0].midpoint(pair[1])] {
                assert!((p.length() - 10.0).abs() < 2.0 * LINE_TOLERANCE, "{p}");
            }
        }
        let square = lines(&square().paths[0].path);
        assert_eq!(square, [[v(0.0, 0.0), v(10.0, 0.0), v(10.0, 10.0), v(0.0, 10.0), v(0.0, 0.0)]]);
        let dot = [PathCmd::MoveTo(v(1.0, 1.0))];
        assert!(lines(&dot).is_empty(), "no edge, no line");
        let open = [PathCmd::MoveTo(v(0.0, 0.0)), PathCmd::LineTo(v(4.0, 0.0))];
        let groove = ReliefLayer::Line { points: vec![v(0.0, 0.0), v(4.0, 0.0)], width: 0.55, amount: -0.83 };
        assert_eq!(grooves(&[&dot[..], &open].concat(), 0.55), [groove]);
    }

    #[test]
    fn grooves_follow_their_contours() {
        // Two contours, carved, and a line of its own.
        let mut path = ellipse_path(Vec2::ZERO, v(10.0, 10.0));
        path.extend([PathCmd::MoveTo(v(30.0, 0.0)), PathCmd::LineTo(v(40.0, 0.0))]);
        let mut shape = Shape::single(path.clone(), None, None);
        shape.relief = grooves(&path, 1.0);
        let own = ReliefLayer::Line { points: vec![v(1.0, 1.0), v(2.0, 2.0)], width: 1.0, amount: 1.0 };
        shape.relief.push(own.clone());
        let on = |contour, point| PointId { path: 0, contour, point };
        let points = |layer: &ReliefLayer| match layer {
            ReliefLayer::Line { points, .. } => points.clone(),
            other => panic!("{other:?}"),
        };

        let bend = PointEdit::Bend { edge: on(0, 1), t: 0.5, delta: v(-3.0, 2.0) };
        let after = edited(&shape, &bend).unwrap();
        assert_eq!(points(&after.relief[0]), lines(&after.paths[0].path)[0]);
        assert_ne!(after.relief[0], shape.relief[0]);
        assert_eq!(after.relief[1..], shape.relief[1..], "the other contour's, and its own");

        let moved = edited(&shape, &PointEdit::Move { points: vec![on(1, 1)], delta: v(0.0, 5.0) }).unwrap();
        assert_eq!(points(&moved.relief[1]), [v(30.0, 0.0), v(40.0, 5.0)]);

        let gone = edited(&shape, &PointEdit::Delete { points: vec![on(1, 0)] }).unwrap();
        assert_eq!(gone.relief, [shape.relief[0].clone(), own], "a contour takes its groove with it");
    }

    #[test]
    fn a_straight_edge_bends_through_the_pointer() {
        // The closing edge too, which the file leaves out while it's straight.
        for edge in 0..4 {
            let mid = |s: &Shape| along(contour(s).curve(edge), 0.5);
            let delta = v(-3.0, 4.0);
            let after = edited(&square(), &PointEdit::Bend { edge: id(edge), t: 0.5, delta }).unwrap();
            assert_eq!(contour(&after).edge_count(), 4);
            assert!(close(mid(&after), v(-3.0, 4.0) + mid(&square())), "edge {edge}");
        }
    }

    #[test]
    fn bending_keeps_smooth_ends_smooth() {
        let after = edited(&circle(), &PointEdit::Bend { edge: id(1), t: 0.4, delta: v(-4.0, 6.0) }).unwrap();
        let c = contour(&after);
        assert!((0..4).all(|p| c.is_smooth(p)));
        assert!(close(along(c.curve(1), 0.4), along(contour(&circle()).curve(1), 0.4) + v(-4.0, 6.0)));
    }

    #[test]
    fn a_smooth_points_handles_turn_together_unless_alone() {
        let to = v(14.0, 7.0);
        let drag = |alone| {
            let edit = PointEdit::Handle { point: id(0), side: Side::Out, to, alone };
            contour(&edited(&circle(), &edit).unwrap())
        };
        let (paired, alone) = (drag(false), drag(true));
        assert!(paired.is_smooth(0));
        let length = |c: &Contour| c.handle(0, Side::In).unwrap().distance(c.points()[0]);
        assert!((length(&paired) - length(&contour(&circle()))).abs() < 1e-3);
        assert!(!alone.is_smooth(0));
        assert_eq!(alone.handle(0, Side::In), contour(&circle()).handle(0, Side::In));
    }

    #[test]
    fn rounding_in_a_file_doesnt_make_a_corner() {
        // Two handles `length` long, `degrees` from one line.
        let turned = |length: f32, degrees: f32| {
            let out = Vec2::from_angle(degrees.to_radians()) * length;
            let path = vec![
                PathCmd::MoveTo(v(-9.0, 5.0)),
                PathCmd::CubicTo(v(-9.0, 0.0), v(-length, 0.0), Vec2::ZERO),
                PathCmd::CubicTo(out, v(9.0, 0.0), v(9.0, 5.0)),
            ];
            Outline::of(&path).contours[0].is_smooth(1)
        };
        assert!(turned(3.0, 1.0) && turned(0.1, 5.2));
        assert!(!turned(3.0, 5.2) && !turned(0.01, 20.0) && !turned(3.0, 180.0));
    }

    #[test]
    fn a_split_keeps_the_curve_and_deleting_the_point_undoes_it() {
        for (start, edge) in [(circle(), 0), (circle(), 3), (square(), 1), (square(), 3)] {
            let split = edited(&start, &PointEdit::Split { edges: vec![id(edge)], t: 0.3 }).unwrap();
            assert_eq!(contour(&split).points().len(), 5);
            assert!(strays(&split, &start) < 1e-2 && strays(&start, &split) < 1e-2);
            let back = edited(&split, &PointEdit::Delete { points: vec![id(edge + 1)] }).unwrap();
            assert_eq!(structure(&back), structure(&start));
            assert!(strays(&back, &start) < 1e-2);
        }
    }

    #[test]
    fn several_edges_split_at_once() {
        let edges = (0..4).map(id).collect();
        let after = edited(&square(), &PointEdit::Split { edges, t: 0.5 }).unwrap();
        let expected = [(0., 0.), (5., 0.), (10., 0.), (10., 5.), (10., 10.), (5., 10.), (0., 10.), (0., 5.)];
        assert_eq!(contour(&after).points(), expected.map(|(x, y)| v(x, y)));
    }

    #[test]
    fn corners_and_smooth_points_switch() {
        let corner = edited(&circle(), &PointEdit::Corner { points: vec![id(0)] }).unwrap();
        let c = contour(&corner);
        assert_eq!((c.handle(0, Side::In), c.handle(0, Side::Out)), (None, None));
        assert!(c.is_smooth(1), "its neighbours keep theirs");
        let smooth = edited(&corner, &PointEdit::Smooth { points: vec![id(0)] }).unwrap();
        assert!(contour(&smooth).is_smooth(0));
        let all = (0..4).map(id).collect::<Vec<_>>();
        let round = edited(&square(), &PointEdit::Smooth { points: all.clone() }).unwrap();
        assert!((0..4).all(|p| contour(&round).is_smooth(p)));
        let sharp = edited(&round, &PointEdit::Corner { points: all }).unwrap();
        assert_eq!(sharp, square(), "with no handles left, its edges are lines again");
    }

    #[test]
    fn an_open_paths_ends_are_corners_and_delete_with_their_edge() {
        let line = shape(vec![
            PathCmd::MoveTo(Vec2::ZERO),
            PathCmd::LineTo(v(5.0, 5.0)),
            PathCmd::QuadTo(v(8.0, 5.0), v(10.0, 0.0)),
        ]);
        assert_eq!(edited(&line, &PointEdit::Smooth { points: vec![id(0)] }), None);
        let after = edited(&line, &PointEdit::Delete { points: vec![id(2)] }).unwrap();
        assert_eq!(after.paths[0].path, line.paths[0].path[..2]);
        let after = edited(&line, &PointEdit::Delete { points: vec![id(0)] }).unwrap();
        assert_eq!(
            after.paths[0].path,
            [PathCmd::MoveTo(v(5.0, 5.0)), PathCmd::QuadTo(v(8.0, 5.0), v(10.0, 0.0))]
        );
    }

    #[test]
    fn a_contour_with_too_few_points_goes_but_not_the_last() {
        let two = vec![id(0), id(1)];
        assert_eq!(edited(&square(), &PointEdit::Delete { points: two.clone() }), None);
        // A hole goes, and leaves the rest.
        let mut holed = rect_path(Vec2::ZERO, v(10.0, 10.0));
        let outer = holed.clone();
        holed.extend(rect_path(v(2.0, 2.0), v(3.0, 3.0)));
        let hole = |point| PointId { path: 0, contour: 1, point };
        let after = edited(&shape(holed), &PointEdit::Delete { points: vec![hole(0), hole(2)] }).unwrap();
        assert_eq!(after.paths[0].path, outer);
        // A whole path goes, with the relief made from it.
        let mut pair = square();
        let other = ellipse_path(v(20.0, 0.0), v(3.0, 3.0));
        pair.paths.push(StyledPath::new(other.clone(), None, None));
        let after = edited(&pair, &PointEdit::Delete { points: two }).unwrap();
        assert_eq!((after.paths.len(), after.relief.len()), (1, 1));
        assert_eq!(after.paths[0].path, other);
    }

    #[test]
    fn edits_of_what_isnt_there_change_nothing() {
        let s = square();
        let far = PointId { path: 1, contour: 0, point: 0 };
        for points in [vec![id(4)], vec![far], vec![]] {
            assert_eq!(edited(&s, &PointEdit::Move { points, delta: Vec2::ONE }), None);
        }
        let nan = v(f32::NAN, 0.0);
        assert_eq!(edited(&s, &PointEdit::Move { points: vec![id(0)], delta: nan }), None);
        assert_eq!(edited(&s, &PointEdit::Move { points: vec![id(0)], delta: Vec2::ZERO }), None);
        assert_eq!(edited(&s, &PointEdit::Corner { points: vec![id(0)] }), None);
    }

    #[test]
    fn a_point_dropped_on_its_neighbour_stays_a_point() {
        // The last on the first too, where the file leaves out the edge
        // between them.
        for (point, onto) in [(3, 0), (0, 3), (1, 0), (2, 3)] {
            let c = contour(&square());
            let delta = c.points()[onto] - c.points()[point];
            let after = edited(&square(), &PointEdit::Move { points: vec![id(point)], delta }).unwrap();
            assert_eq!(structure(&after), structure(&square()), "{point} onto {onto}");
            let back = edited(&after, &PointEdit::Move { points: vec![id(point)], delta: -delta }).unwrap();
            assert_eq!(contour(&back).points(), c.points(), "{point} off {onto}");
        }
    }

    #[test]
    fn a_drag_back_to_its_start_changes_nothing() {
        let quad = shape(vec![
            PathCmd::MoveTo(Vec2::ZERO),
            PathCmd::QuadTo(v(5.0, 8.0), v(10.0, 0.0)),
            PathCmd::LineTo(v(5.0, -5.0)),
            PathCmd::Close,
        ]);
        for edge in 0..3 {
            let edit = PointEdit::Bend { edge: id(edge), t: 0.5, delta: Vec2::ZERO };
            assert_eq!(edited(&quad, &edit), None, "edge {edge}");
        }
        assert_eq!(edited(&quad, &PointEdit::Move { points: vec![id(0)], delta: Vec2::ZERO }), None);
        let to = contour(&quad).handle(0, Side::Out).unwrap();
        let edit = PointEdit::Handle { point: id(0), side: Side::Out, to, alone: false };
        assert_eq!(edited(&quad, &edit), None);
    }

    #[test]
    fn what_the_renderer_skips_isnt_brought_to_life() {
        let mut path = rect_path(Vec2::ZERO, v(4.0, 4.0));
        let drawn = path.clone();
        path.push(PathCmd::LineTo(v(9.0, 9.0)));
        path.insert(0, PathCmd::LineTo(v(-9.0, 0.0)));
        assert_eq!(Outline::of(&path).path(), drawn);
    }

    #[test]
    fn nearest_measures_on_the_screen() {
        let o = Outline::of(&square().paths[0].path);
        let view = Affine2::from_scale(v(10.0, 1.0));
        let (c, e, t, d) = o.nearest(view, v(50.0, -2.0)).unwrap();
        assert_eq!((c, e), (0, 0));
        assert!((t - 0.5).abs() < 1e-4 && (d - 2.0).abs() < 1e-4);
    }

    fn command() -> impl Strategy<Value = PathCmd> {
        let p = || (-50i32..50, -50i32..50).prop_map(|(x, y)| v(x as f32, y as f32));
        prop_oneof![
            p().prop_map(PathCmd::MoveTo),
            p().prop_map(PathCmd::LineTo),
            (p(), p()).prop_map(|(a, b)| PathCmd::QuadTo(a, b)),
            (p(), p(), p()).prop_map(|(a, b, c)| PathCmd::CubicTo(a, b, c)),
            Just(PathCmd::Close),
        ]
    }

    fn any_edit() -> impl Strategy<Value = PointEdit> {
        let some = || prop::collection::vec((0usize..3, 0usize..6), 1..4);
        (0..7, some(), 0.05f32..0.95, -20.0f32..20.0, any::<bool>()).prop_map(|(which, ids, t, x, flag)| {
            let points: Vec<_> =
                ids.iter().map(|&(contour, point)| PointId { path: 0, contour, point }).collect();
            let (first, delta) = (points[0], v(x, -x / 2.0));
            let side = if flag { Side::In } else { Side::Out };
            match which {
                0 => PointEdit::Move { points, delta },
                1 => PointEdit::Bend { edge: first, t, delta },
                2 => PointEdit::Handle { point: first, side, to: delta, alone: flag },
                3 => PointEdit::Split { edges: points, t },
                4 => PointEdit::Delete { points },
                5 => PointEdit::Corner { points },
                _ => PointEdit::Smooth { points },
            }
        })
    }

    proptest! {
        /// Whatever the path, reading it is stable, and edits leave it
        /// finite with its relief still its outline.
        #[test]
        fn random_edits_keep_a_path_sound(
            start in prop::collection::vec(command(), 1..14),
            edits in prop::collection::vec(any_edit(), 1..8),
        ) {
            let mut path = vec![PathCmd::MoveTo(Vec2::ZERO)];
            path.extend(start);
            let once = Outline::of(&path).path();
            prop_assert_eq!(&Outline::of(&once).path(), &once);
            let mut s = shape(once);
            for edit in &edits {
                if let Some(next) = edited(&s, edit) {
                    if !matches!(edit, PointEdit::Split { .. } | PointEdit::Delete { .. }) {
                        prop_assert_eq!(structure(&next), structure(&s));
                    }
                    s = next;
                }
                let ReliefLayer::Soft { path, .. } = &s.relief[0] else { panic!() };
                prop_assert_eq!(path, &s.paths[0].path);
                let o = Outline::of(&s.paths[0].path);
                for c in &o.contours {
                    prop_assert!(samples(c).iter().all(|p| p.is_finite()));
                }
            }
        }
    }
}
