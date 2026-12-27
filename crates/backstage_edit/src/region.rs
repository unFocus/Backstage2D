//! The areas paths enclose, and joining, cutting, and intersecting them
//! (DE-3). `linesweeper` does the curve work and keeps true curves. It can
//! still get an outline that crosses itself wrong, so every result is
//! checked against what went in, and a wrong one is never used.

use crate::outline::{Outline, SAME};
use backstage_core::geom::Vec2;
use backstage_core::shape::{FillRule, PathCmd};
use kurbo::{Affine, BezPath, ParamCurve, ParamCurveNearest, PathEl, PathSeg, Point, Rect, Shape as _};
use linesweeper::BinaryOp;

/// Art smaller than this across is enlarged to it before the solver has it.
/// The limits below are for art at least this size.
const NORMAL: f64 = 100.0;
/// A contour thinner than about twice this is nothing: what's left between
/// two edges that are nearly the same.
const SLIVER: f64 = 5e-3;
/// Edges closer than this are meant to touch: rounding puts them a little
/// apart, which the solver would take for a gap.
const TOUCHING: f64 = 2e-3;
/// How far an edge that comes out may be from the one it's part of.
const ON_EDGE: f64 = 5e-3;
/// The accuracy to ask `kurbo` for the nearest place on a curve with: asked
/// for less, it can be out by far more.
const NEAREST: f64 = 1e-9;
/// The angles the art is turned to, in degrees, until a result is right. The
/// solver sweeps down the page, so a crossing it misplaces at one angle comes
/// out right at another.
const TURNS: [f64; 5] = [0.0, 37.0, 101.0, 163.0, 229.0];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Union,
    Subtract,
    Intersect,
}

/// The curve work failed, or its result didn't match what went in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed;

/// An area with holes: closed contours, filled where the winding isn't zero.
/// One that was combined has contours that don't cross, and even-odd fills it
/// the same.
#[derive(Debug, Clone, Default)]
pub struct Region {
    path: BezPath,
}

impl Region {
    /// What `path` fills by `rule`. Open contours close, as a fill has them.
    pub fn of(path: &[PathCmd], rule: FillRule) -> Result<Self, Failed> {
        let mut out = BezPath::new();
        let mut open = false;
        // Through an outline: it leaves out what isn't drawn.
        for cmd in Outline::of(path).path() {
            match cmd {
                PathCmd::MoveTo(p) => {
                    if std::mem::replace(&mut open, true) {
                        out.close_path();
                    }
                    out.move_to(point(p));
                }
                PathCmd::LineTo(p) => out.line_to(point(p)),
                PathCmd::QuadTo(c, p) => out.quad_to(point(c), point(p)),
                PathCmd::CubicTo(a, b, p) => out.curve_to(point(a), point(b), point(p)),
                PathCmd::Close => {
                    out.close_path();
                    open = false;
                }
            }
        }
        if open {
            out.close_path();
        }
        match rule {
            // As the solver takes it.
            FillRule::NonZero if out.elements().iter().all(PathEl::is_finite) => Ok(Self { path: out }),
            FillRule::NonZero => Err(Failed),
            FillRule::EvenOdd => solve(&out, &BezPath::new(), linesweeper::FillRule::EvenOdd, Op::Union),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.path.elements().is_empty()
    }

    pub fn combined(&self, other: &Self, op: Op) -> Result<Self, Failed> {
        solve(&self.path, &other.path, linesweeper::FillRule::NonZero, op)
    }

    /// Whether the boxes around the two share some area: if not, neither do
    /// they, and there are no curves to work out.
    pub fn near(&self, other: &Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        let (a, b) = (self.path.bounding_box(), other.path.bounding_box());
        let size = a.width().max(a.height()).min(b.width().max(b.height()));
        let shared = a.intersect(b);
        shared.width().min(shared.height()) > 1e-5 * size
    }

    /// Whether the two share some area. Sharing an edge isn't enough.
    pub fn overlaps(&self, other: &Self) -> Result<bool, Failed> {
        if self.is_empty() || other.is_empty() {
            return Ok(false);
        }
        if !self.near(other) {
            return Ok(false);
        }
        Ok(!self.combined(other, Op::Intersect)?.is_empty())
    }

    #[cfg(test)]
    pub fn area(&self) -> f32 {
        kurbo::Shape::area(&self.path).abs() as f32
    }

    pub fn path(&self) -> Vec<PathCmd> {
        let to = |p: Point| Vec2::new(p.x as f32, p.y as f32);
        let cmd = |e: &PathEl| match *e {
            PathEl::MoveTo(p) => PathCmd::MoveTo(to(p)),
            PathEl::LineTo(p) => PathCmd::LineTo(to(p)),
            PathEl::QuadTo(c, p) => PathCmd::QuadTo(to(c), to(p)),
            PathEl::CurveTo(a, b, p) => PathCmd::CubicTo(to(a), to(b), to(p)),
            PathEl::ClosePath => PathCmd::Close,
        };
        self.path.elements().iter().map(cmd).collect()
    }
}

fn point(p: Vec2) -> Point {
    Point::new(p.x.into(), p.y.into())
}

fn solve(a: &BezPath, b: &BezPath, rule: linesweeper::FillRule, op: Op) -> Result<Region, Failed> {
    if a.elements().iter().chain(b.elements()).any(|e| !e.is_finite()) {
        return Err(Failed);
    }
    if a.elements().is_empty() && b.elements().is_empty() {
        return Ok(Region::default());
    }
    let binary = match op {
        Op::Union => BinaryOp::Union,
        Op::Subtract => BinaryOp::Difference,
        Op::Intersect => BinaryOp::Intersection,
    };
    let mut bounds = a.bounding_box();
    if !b.elements().is_empty() {
        bounds = bounds.union(b.bounding_box());
    }
    // Small art is worked out enlarged, so the limits here mean the same for
    // it. By a power of two, which changes no digits.
    let size = bounds.width().max(bounds.height());
    let enlarge = if size > 0.0 { (NORMAL / size).log2().ceil().clamp(0.0, 64.0).exp2() } else { 1.0 };
    let (a, b) = (&turned(a, Affine::scale(enlarge)), &turned(b, Affine::scale(enlarge)));
    let checked = Checked::new(a, b, rule);
    let b = &snapped(b, a);
    let a = &snapped(a, b);
    let corners: Vec<Point> = a.segments().chain(b.segments()).map(|s| s.start()).collect();
    let attempt = |a: &BezPath, b: &BezPath, degrees: f64| {
        let turn = Affine::rotate(degrees.to_radians());
        let (a_turned, b_turned) = (turned(a, turn), turned(b, turn));
        let contours = linesweeper::binary_op(&a_turned, &b_turned, rule, binary).ok()?;
        let mut path = BezPath::new();
        let contours: Vec<_> = contours.contours().collect();
        // Each with what's right inside it: a thin ring is two contours, and
        // so is a thin gap around a piece.
        let mut thin = vec![false; contours.len()];
        for i in 0..contours.len() {
            let inside = || (0..contours.len()).filter(|&c| contours[c].parent.is_some_and(|p| p.0 == i));
            let size = |c: usize| (contours[c].path.area().abs(), contours[c].path.perimeter(0.1));
            let (mut area, mut around) = size(i);
            thin[i] |= area <= SLIVER * around;
            for (hole, edge) in inside().map(size) {
                (area, around) = (area - hole, around + edge);
            }
            if area <= SLIVER * around {
                thin[i] = true;
                inside().for_each(|c| thin[c] = true);
            }
        }
        for (contour, thin) in contours.iter().zip(thin) {
            if !thin {
                let segs = contour.path.segments().map(|s| turn.inverse() * s).collect();
                write(tidy(segs, &corners), &mut path);
            }
        }
        checked.allows(op, &path).then(|| Region { path: turned(&path, Affine::scale(1.0 / enlarge)) })
    };
    let at_any_angle = |a: &BezPath, b: &BezPath| TURNS.iter().find_map(|&degrees| attempt(a, b, degrees));
    // Cut curves come back with more points, so whole ones go first.
    at_any_angle(a, b).or_else(|| at_any_angle(&bending_one_way(a), &bending_one_way(b))).ok_or(Failed)
}

/// `path` with its curves cut where they change which way they bend: the same
/// line, with more points on it. Beside a tight S that nearly doubles back,
/// the solver can misplace a crossing whichever way the art is turned, but
/// hardly ever on the pieces.
fn bending_one_way(path: &BezPath) -> BezPath {
    let mut out = BezPath::new();
    for contour in path.elements().split_inclusive(|e| matches!(e, PathEl::ClosePath)) {
        for (i, seg) in kurbo::segments(contour.iter().copied()).enumerate() {
            if i == 0 {
                out.move_to(seg.start());
            }
            let mut cuts = match seg {
                PathSeg::Cubic(c) => c.inflections().to_vec(),
                PathSeg::Line(_) | PathSeg::Quad(_) => Vec::new(),
            };
            // One right at an end would only leave a speck.
            cuts.retain(|t| (0.01..=0.99).contains(t));
            cuts.sort_by(f64::total_cmp);
            let (mut t, mut last) = (0.0, seg.start());
            for (next, p) in cuts.into_iter().map(|t| (t, seg.eval(t))).chain([(1.0, seg.end())]) {
                out.push(to(from(seg.subsegment(t..next), last), p).as_path_el());
                (t, last) = (next, p);
            }
        }
        out.close_path();
    }
    out
}

/// `path` with its points put onto the edges of `to` that they touch, and
/// points of its own where it touches one of `to`'s, so edges the two share
/// are the same edge.
fn snapped(path: &BezPath, to: &BezPath) -> BezPath {
    let near = |a: Point, b: Point| a.distance_squared(b) <= TOUCHING * TOUCHING;
    let ends: Vec<Point> = to.segments().map(|s| s.start()).collect();
    let ends = Bands::new(ends.into_iter().map(|p| (p.y - TOUCHING, p.y + TOUCHING, p)).collect());
    let boxed = |s: PathSeg| {
        let around = s.bounding_box().inflate(TOUCHING, TOUCHING);
        (around.y0, around.y1, (around, s))
    };
    let edges = Bands::new(to.segments().map(boxed).collect());
    let onto = |p: Point| {
        if let Some(&end) = ends.at(p.y).iter().find(|&&end| near(end, p)) {
            return end;
        }
        let nearest = |s: &PathSeg| s.eval(s.nearest(p, NEAREST).t);
        let around = edges.at(p.y).iter().filter(|(around, _)| around.contains(p));
        around.map(|(_, s)| nearest(s)).find(|&on| near(on, p)).unwrap_or(p)
    };
    let mut out = BezPath::new();
    let mut start = Point::ZERO;
    for contour in path.elements().split_inclusive(|e| matches!(e, PathEl::ClosePath)) {
        for seg in kurbo::segments(contour.iter().copied()) {
            let seg = self::to(from(seg, onto(seg.start())), onto(seg.end()));
            if !matches!(out.elements().last(), None | Some(PathEl::ClosePath)) {
                debug_assert_eq!(start, seg.start());
            } else {
                out.move_to(seg.start());
            }
            start = seg.end();
            // Where it passes by a point of `to`.
            let around = seg.bounding_box().inflate(TOUCHING, TOUCHING);
            let mut passed: Vec<(f64, Point)> = ends
                .between(around.y0, around.y1)
                .filter(|&p| around.contains(p) && !near(p, seg.start()) && !near(p, seg.end()))
                .map(|p| (seg.nearest(p, NEAREST), p))
                .filter(|(at, _)| at.distance_sq <= TOUCHING * TOUCHING)
                .map(|(at, p)| (at.t, p))
                .collect();
            passed.sort_by(|a, b| a.0.total_cmp(&b.0));
            passed.dedup_by(|a, b| a.0 == b.0);
            let (mut t, mut last) = (0.0, seg.start());
            for (next, p) in passed.into_iter().chain([(1.0, seg.end())]) {
                out.push(self::to(from(seg.subsegment(t..next), last), p).as_path_el());
                (t, last) = (next, p);
            }
        }
        out.close_path();
    }
    out
}

fn turned(path: &BezPath, turn: Affine) -> BezPath {
    // Unturned art stays exactly as it was.
    if turn == Affine::IDENTITY { path.clone() } else { turn * path }
}

fn write(segs: Vec<PathSeg>, out: &mut BezPath) {
    let Some(first) = segs.first() else { return };
    out.move_to(first.start());
    let last = segs.len() - 1;
    for (i, seg) in segs.iter().enumerate() {
        match seg {
            // `Close` draws it.
            PathSeg::Line(_) if i == last => {}
            seg => out.push(seg.as_path_el()),
        }
    }
    out.close_path();
}

/// A contour without the specks the solver leaves beside crossings, and with
/// straight edges written as lines. Points of the art that went in
/// (`corners`) stay just where they were.
fn tidy(segs: Vec<PathSeg>, corners: &[Point]) -> Vec<PathSeg> {
    let near = f64::from(SAME);
    let placed = |p: Point| corners.iter().any(|c| c.distance(p) <= near);
    let mut out: Vec<PathSeg> = Vec::new();
    for seg in segs {
        let seg = straightened(seg);
        // The next one starts where the last one ended, whatever was
        // dropped in between.
        let seg = out.last().map_or(seg, |last| from(seg, last.end()));
        if is_speck(seg) {
            if let Some(last) = out.last_mut().filter(|last| placed(seg.end()) && !placed(last.end())) {
                *last = to(*last, seg.end());
            }
            continue;
        }
        out.push(seg);
    }
    if let (Some(first), Some(last)) = (out.first().map(|s| s.start()), out.last_mut()) {
        *last = to(*last, first);
    }
    out
}

/// An edge too short to see, which the solver leaves beside a crossing.
fn is_speck(seg: PathSeg) -> bool {
    let c = seg.to_cubic();
    c.p0.distance(c.p1) + c.p1.distance(c.p2) + c.p2.distance(c.p3) <= ON_EDGE
}

fn from(seg: PathSeg, p: Point) -> PathSeg {
    match seg {
        PathSeg::Line(mut l) => {
            l.p0 = p;
            l.into()
        }
        PathSeg::Quad(mut q) => {
            q.p0 = p;
            q.into()
        }
        PathSeg::Cubic(mut c) => {
            c.p0 = p;
            c.into()
        }
    }
}

fn to(seg: PathSeg, p: Point) -> PathSeg {
    from(seg.reverse(), p).reverse()
}

/// A curve that is a straight line, as one.
fn straightened(seg: PathSeg) -> PathSeg {
    let c = seg.to_cubic();
    let line = kurbo::Line::new(c.p0, c.p3);
    let on = |p: Point| line.nearest(p, NEAREST).distance_sq <= 1e-10;
    if on(c.p1) && on(c.p2) { line.into() } else { seg }
}

/// Things sorted by how far down the page they are, so finding those at one
/// height doesn't mean going through all of them.
struct Bands<T> {
    top: f64,
    height: f64,
    bands: Vec<Vec<T>>,
}

impl<T: Copy> Bands<T> {
    /// Each of `items` with its top and bottom.
    fn new(items: Vec<(f64, f64, T)>) -> Self {
        let top = items.iter().map(|i| i.0).fold(f64::INFINITY, f64::min);
        let bottom = items.iter().map(|i| i.1).fold(f64::NEG_INFINITY, f64::max);
        let count = items.len().clamp(1, 4096);
        let height = ((bottom - top) / count as f64).max(1e-9);
        let mut bands = Self { top, height, bands: vec![Vec::new(); count] };
        for (from, to, item) in items {
            for band in bands.index(from)..=bands.index(to) {
                bands.bands[band].push(item);
            }
        }
        bands
    }

    fn index(&self, y: f64) -> usize {
        // Above the first is 0: a float too small for an integer is its least.
        (((y - self.top) / self.height) as usize).min(self.bands.len() - 1)
    }

    /// Everything that reaches somewhere from `y0` to `y1`, maybe more than
    /// once, and maybe some that doesn't.
    fn between(&self, y0: f64, y1: f64) -> impl Iterator<Item = T> {
        self.bands[self.index(y0)..=self.index(y1)].iter().flatten().copied()
    }

    /// Everything that reaches `y`, and maybe some that doesn't.
    fn at(&self, y: f64) -> &[T] {
        &self.bands[self.index(y)]
    }
}

/// Contours as short straight steps, for telling inside from outside.
struct Steps(Bands<(Point, Point)>);

impl Steps {
    fn of(path: &BezPath, tolerance: f64) -> Self {
        let mut steps = Vec::new();
        let (mut start, mut last) = (Point::ZERO, Point::ZERO);
        let mut step = |a: Point, b: Point| steps.push((a.y.min(b.y), a.y.max(b.y), (a, b)));
        // Every contour here ends with a `Close`.
        kurbo::flatten(path.iter(), tolerance, |e| match e {
            PathEl::MoveTo(p) => (start, last) = (p, p),
            PathEl::LineTo(p) => {
                step(last, p);
                last = p;
            }
            _ => {
                step(last, start);
                last = start;
            }
        });
        Self(Bands::new(steps))
    }

    fn winding(&self, p: Point) -> i32 {
        let mut winding = 0;
        for (a, b) in self.0.at(p.y) {
            if (a.y <= p.y) != (b.y <= p.y) && a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) > p.x {
                winding += if b.y > a.y { 1 } else { -1 };
            }
        }
        winding
    }
}

/// What went into the solver, for checking what comes out.
struct Checked {
    rule: linesweeper::FillRule,
    bounds: Rect,
    /// Places nearer an edge than this are too near it to tell which side
    /// they're on.
    near: f64,
    a: Steps,
    b: Steps,
    segs: Vec<PathSeg>,
    /// The edges that went in with the boxes around them, `near` wider.
    edges: Bands<(Rect, PathSeg)>,
}

impl Checked {
    fn new(a: &BezPath, b: &BezPath, rule: linesweeper::FillRule) -> Self {
        let mut bounds = a.bounding_box();
        if !b.elements().is_empty() {
            bounds = bounds.union(b.bounding_box());
        }
        let near = 5e-4 * bounds.width().max(bounds.height()).max(f64::from(SAME));
        let segs: Vec<PathSeg> = a.segments().chain(b.segments()).collect();
        let reach = near.max(ON_EDGE);
        let boxed = |s: &PathSeg| {
            let around = s.bounding_box().inflate(reach, reach);
            (around.y0, around.y1, (around, *s))
        };
        let edges = Bands::new(segs.iter().map(boxed).collect());
        let [a, b] = [a, b].map(|p| Steps::of(p, near / 5.0));
        Self { rule, bounds, near, a, b, segs, edges }
    }

    /// Whether an edge that went in passes within `far` of `p`.
    fn by_an_edge(&self, p: Point, far: f64) -> bool {
        let edges = self.edges.at(p.y).iter().filter(|(around, _)| around.contains(p));
        edges.into_iter().any(|(_, s)| s.nearest(p, NEAREST).distance_sq <= far * far)
    }

    /// Whether `out` is `op` of what went in: every edge of it part of one
    /// that went in, and the right places inside, either side of every edge
    /// and spread over the whole.
    fn allows(&self, op: Op, out: &BezPath) -> bool {
        const SPREAD: u32 = 256;
        let (near, bounds) = (self.near, self.bounds);
        let steps = Steps::of(out, near / 5.0);
        let right = |p: Point| {
            let has = |s: &Steps| self.rule.is_inside(s.winding(p));
            let wanted = match op {
                Op::Union => has(&self.a) || has(&self.b),
                Op::Subtract => has(&self.a) && !has(&self.b),
                Op::Intersect => has(&self.a) && has(&self.b),
            };
            (steps.winding(p) != 0) == wanted || self.by_an_edge(p, near)
        };
        // A crossing in the wrong place pulls its edges off the ones they
        // were part of.
        let on = (1e-5 * bounds.width().max(bounds.height())).max(ON_EDGE);
        let from_edges =
            out.segments().all(|s| [0.0, 0.25, 0.5, 0.75].iter().all(|&t| self.by_an_edge(s.eval(t), on)));
        let sides = |s: PathSeg| {
            [0.25, 0.5, 0.75].iter().all(|&t| {
                let along = s.eval(t + 0.01) - s.eval(t - 0.01);
                let length = along.hypot();
                let side = if length > 0.0 { along.turn_90() * (2.0 * near / length) } else { return true };
                right(s.eval(t) + side) && right(s.eval(t) - side)
            })
        };
        // Halton's sequence: spread evenly, and the same every time.
        let halton = |mut i: u32, base: u32| {
            let (mut f, mut r) = (1.0, 0.0);
            while i > 0 {
                f /= f64::from(base);
                r += f * f64::from(i % base);
                i /= base;
            }
            r
        };
        from_edges
            && self.segs.iter().copied().chain(out.segments()).all(sides)
            && (1..=SPREAD).all(|i| {
                right(Point::new(
                    bounds.x0 + bounds.width() * halton(i, 2),
                    bounds.y0 + bounds.height() * halton(i, 3),
                ))
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::cases;
    use backstage_core::shape::{ellipse_path, rect_path};
    use proptest::prelude::*;

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    fn region(path: &[PathCmd]) -> Region {
        solved(path, FillRule::NonZero)
    }

    /// Without contours that cross, so its area can be measured.
    fn solved(path: &[PathCmd], rule: FillRule) -> Region {
        Region::of(path, rule).unwrap().combined(&Region::default(), Op::Union).unwrap()
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Region {
        region(&rect_path(v(x, y), v(w, h)))
    }

    fn ellipse(x: f32, y: f32, w: f32, h: f32) -> Region {
        region(&ellipse_path(v(x, y), v(w, h)))
    }

    fn area(r: &Region) -> f64 {
        r.path.area().abs()
    }

    fn points(r: &Region) -> usize {
        r.path.segments().count()
    }

    #[test]
    fn a_hole_keeps_its_curves_and_adds_no_points() {
        let body = rect(0.0, 0.0, 100.0, 100.0);
        let round = ellipse(50.0, 50.0, 20.0, 20.0);
        let cut = body.combined(&round, Op::Subtract).unwrap();
        assert_eq!(points(&cut), 4 + 4);
        assert!((area(&cut) - (area(&body) - area(&round))).abs() < 0.1);
        let curves = cut.path().iter().filter(|c| matches!(c, PathCmd::CubicTo(..))).count();
        assert_eq!(curves, 4);
    }

    /// The solver leaves a speck of a curve beside a crossing here.
    #[test]
    fn a_bite_out_of_an_edge_adds_only_the_points_it_needs() {
        let body = rect(0.0, 0.0, 100.0, 100.0);
        let cut = body.combined(&ellipse(100.0, 50.0, 20.0, 30.0), Op::Subtract).unwrap();
        // The corners, where the two cross, and the ellipse's leftmost.
        assert_eq!(points(&cut), 4 + 2 + 1);
    }

    #[test]
    fn edges_that_touch_join_and_dont_overlap() {
        let (a, b) = (rect(0.0, 0.0, 50.0, 50.0), rect(50.0, 0.0, 40.0, 50.0));
        assert!(!a.overlaps(&b).unwrap());
        let both = a.combined(&b, Op::Union).unwrap();
        assert!((area(&both) - 4500.0).abs() < 1e-3);
        assert_eq!(both.path().iter().filter(|c| matches!(c, PathCmd::Close)).count(), 1);
    }

    #[test]
    fn a_shape_less_itself_is_nothing() {
        let a = ellipse(3.0, 4.0, 40.0, 30.0);
        assert!(a.combined(&a, Op::Subtract).unwrap().is_empty());
        assert!((area(&a.combined(&a, Op::Union).unwrap()) - area(&a)).abs() < 0.1);
    }

    #[test]
    fn a_fill_rule_decides_whats_inside() {
        // Both the same way round: a hole only by even-odd.
        let mut path = rect_path(Vec2::ZERO, v(10.0, 10.0));
        path.extend(rect_path(v(2.0, 2.0), v(5.0, 5.0)));
        assert!((area(&solved(&path, FillRule::NonZero)) - 100.0).abs() < 1e-3);
        assert!((area(&solved(&path, FillRule::EvenOdd)) - 75.0).abs() < 1e-3);
    }

    /// The solver puts a crossing of these a quarter of a unit away.
    #[test]
    fn a_misplaced_crossing_is_solved_at_another_angle() {
        let curve = [
            PathCmd::MoveTo(v(-2.7049, 11.8464)),
            PathCmd::CubicTo(v(-5.6246, 11.1247), v(-12.9962, 12.2257), v(-15.0184, 7.1614)),
            PathCmd::CubicTo(v(-17.0406, 2.0971), v(-17.758, -17.8176), v(-14.8383, -18.5392)),
            PathCmd::LineTo(v(5.0, 7.1614)),
            PathCmd::Close,
        ];
        let corner = [
            PathCmd::MoveTo(v(-12.1525, 39.1516)),
            PathCmd::LineTo(v(-12.6094, -3.7374)),
            PathCmd::LineTo(v(5.0, 18.1028)),
            PathCmd::Close,
        ];
        let (a, b) = (region(&curve), region(&corner));
        let straight = linesweeper::binary_op(
            &a.path,
            &b.path,
            linesweeper::FillRule::NonZero,
            linesweeper::BinaryOp::Union,
        );
        let mut wrong = BezPath::new();
        straight.unwrap().contours().for_each(|c| wrong.extend(c.path.elements().iter().copied()));
        // If this fails, the solver was fixed: `TURNS` may be able to go.
        assert!(!Checked::new(&a.path, &b.path, linesweeper::FillRule::NonZero).allows(Op::Union, &wrong));
        a.combined(&b, Op::Union).unwrap();
    }

    #[test]
    fn a_wrong_result_is_caught() {
        let (a, b) = (rect(0.0, 0.0, 100.0, 100.0), rect(20.0, 20.0, 3.0, 3.0));
        let checked = Checked::new(&a.path, &b.path, linesweeper::FillRule::NonZero);
        let wrong = |out: &Region| !checked.allows(Op::Subtract, &out.path);
        assert!(wrong(&a), "the small hole is missing");
        assert!(wrong(&Region::default()));
        assert!(!wrong(&a.combined(&b, Op::Subtract).unwrap()));
    }

    fn blob() -> impl Strategy<Value = Region> {
        (prop::collection::vec(5.0f32..40.0, 3..8), -30.0f32..30.0, -30.0f32..30.0, any::<bool>()).prop_map(
            |(radii, x, y, curved)| {
                let n = radii.len();
                let at = |i: usize| {
                    let a = (i % n) as f32 / n as f32 * std::f32::consts::TAU;
                    v(x, y) + v(a.cos(), a.sin()) * radii[i % n]
                };
                let mut path = vec![PathCmd::MoveTo(at(0))];
                for i in 0..n {
                    let (a, b, c, d) = (at(i + n - 1), at(i), at(i + 1), at(i + 2));
                    path.push(if curved {
                        PathCmd::CubicTo(b + (c - a) / 6.0, c - (d - b) / 6.0, c)
                    } else {
                        PathCmd::LineTo(c)
                    });
                }
                path.push(PathCmd::Close);
                region(&path)
            },
        )
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(cases(64)))]

        /// Cut and joined again and again, each on what the last one made.
        #[test]
        fn areas_add_up(first in blob(), others in prop::collection::vec(blob(), 1..6)) {
            let mut now = first;
            for other in others {
                let [union, less, shared] =
                    [Op::Union, Op::Subtract, Op::Intersect].map(|op| now.combined(&other, op).unwrap());
                let slack = 1.0;
                prop_assert!((area(&less) + area(&shared) - area(&now)).abs() < slack);
                prop_assert!((area(&union) - area(&less) - area(&other)).abs() < slack);
                // As a file would have it.
                now = region(&if area(&less) > area(&shared) { less } else { union }.path());
            }
        }
    }

    #[test]
    fn curves_are_cut_where_they_change_their_bend() {
        let s = PathCmd::CubicTo(v(100.0, 0.0), v(0.0, 100.0), v(100.0, 100.0));
        let arc = PathCmd::CubicTo(v(80.0, 140.0), v(20.0, 140.0), v(0.0, 100.0));
        let whole = region(&[PathCmd::MoveTo(Vec2::ZERO), s, arc, PathCmd::Close]).path;
        let cut = bending_one_way(&whole);
        assert_eq!((whole.segments().count(), cut.segments().count()), (3, 4), "only the S is cut");
        let middle = Point::new(50.0, 50.0);
        assert!(cut.segments().any(|s| s.start().distance(middle) < 1e-6), "in its middle: {cut:?}");
        assert!((cut.area() - whole.area()).abs() < 1e-6, "the same shape");
        assert_eq!(bending_one_way(&cut), cut, "nothing left to cut");
    }

    /// The same art drawn small and scaled up combines as well.
    #[test]
    fn size_doesnt_matter() {
        for size in [1000.0, 1.0, 0.1, 0.01f32] {
            let mut failed = 0;
            for i in 0..200 {
                let r = |k: i32| ((i * 37 + k * 101) % 97) as f32 / 97.0;
                let blob = |k: i32| {
                    let path = ellipse_path(
                        v(r(k), r(k + 1)) * size,
                        v(0.1 + r(k + 2), 0.1 + r(k + 3)) * 0.5 * size,
                    );
                    Region::of(&path, FillRule::NonZero)
                };
                let both = blob(1).and_then(|a| a.combined(&blob(5)?, Op::Union));
                failed += usize::from(both.is_err());
            }
            assert_eq!(failed, 0, "at {size}");
        }
        assert!(!region(&rect_path(Vec2::ZERO, v(1.0, 0.009))).is_empty());
    }

    /// Rounding puts edges that should be one a little apart.
    #[test]
    fn shapes_that_touch_join_at_any_angle() {
        for i in 0..400 {
            let r = |k: i32| ((i * 37 + k * 101) % 97) as f32 / 97.0;
            let turn = glam::Affine2::from_scale_angle_translation(
                Vec2::splat(0.3 + r(1) * 3.0),
                r(2) * 6.0,
                v(r(3), r(4)) * 500.0,
            );
            let (w, h, gap) = (10.0 + 60.0 * r(5), 10.0 + 60.0 * r(6), if i % 2 == 0 { 0.0 } else { 1e-5 });
            let put = |path| region(&crate::edit::mapped(path, |p| turn.transform_point2(p)));
            let a = put(rect_path(Vec2::ZERO, v(w, h)));
            // As tall, taller, or shorter.
            let (y, tall) = [(0.0, h), (-5.0, h + 10.0), (2.0, h - 5.0)][i as usize % 3];
            let b = put(rect_path(v(w + gap, y), v(20.0, tall)));
            let both = a.combined(&b, Op::Union).unwrap().path();
            let contours = both.iter().filter(|c| matches!(c, PathCmd::Close)).count();
            assert_eq!(contours, 1, "case {i}");
        }
    }

    #[test]
    fn a_ring_too_thin_to_see_is_nothing() {
        for i in 0..400 {
            let r = |k: i32| ((i * 37 + k * 101) % 97) as f32 / 97.0;
            let turn = glam::Affine2::from_angle_translation(r(2) * 6.0, v(r(3), r(4)) * 500.0);
            let put = |inset: f32| {
                let size = v(10.0 + 60.0 * r(5), 10.0 + 60.0 * r(6)) - inset;
                region(&crate::edit::mapped(ellipse_path(Vec2::ZERO, size), |p| turn.transform_point2(p)))
            };
            let (a, b) = (put(0.0), put([0.0, 1e-5, 1e-4, 1e-3][i as usize % 4]));
            assert!(a.combined(&b, Op::Subtract).unwrap().is_empty(), "case {i}");
        }
        let ring = ellipse(0.0, 0.0, 50.0, 50.0).combined(&ellipse(0.0, 0.0, 49.9, 49.9), Op::Subtract);
        assert!(!ring.unwrap().is_empty(), "thin, but there to see");
    }
}
