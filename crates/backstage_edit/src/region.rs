//! The areas paths enclose, and joining, cutting, and intersecting them
//! (DE-3). `linesweeper` does the curve work and keeps true curves. It can
//! still get an outline that crosses itself wrong, so every result is
//! checked against what went in, and a wrong one is never used.

use crate::outline::{Outline, SAME};
use backstage_core::geom::Vec2;
use backstage_core::shape::{FillRule, PathCmd};
use kurbo::{Affine, BezPath, ParamCurve, ParamCurveNearest, PathEl, PathSeg, Point, Shape as _};
use linesweeper::BinaryOp;

/// A contour thinner than about twice this is nothing: what's left between
/// two edges that are nearly the same.
const SLIVER: f64 = 5e-3;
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

/// An area with holes: closed contours that don't cross, filled where the
/// winding isn't zero (even-odd fills the same).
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
        let rule = match rule {
            FillRule::NonZero => linesweeper::FillRule::NonZero,
            FillRule::EvenOdd => linesweeper::FillRule::EvenOdd,
        };
        solve(&out, &BezPath::new(), rule, Op::Union)
    }

    pub fn is_empty(&self) -> bool {
        self.path.elements().is_empty()
    }

    pub fn combined(&self, other: &Self, op: Op) -> Result<Self, Failed> {
        solve(&self.path, &other.path, linesweeper::FillRule::NonZero, op)
    }

    /// Whether the two share some area. Sharing an edge isn't enough.
    pub fn overlaps(&self, other: &Self) -> Result<bool, Failed> {
        if self.is_empty() || other.is_empty() {
            return Ok(false);
        }
        let shared = self.path.bounding_box().intersect(other.path.bounding_box());
        if shared.width() <= f64::from(SAME) || shared.height() <= f64::from(SAME) {
            return Ok(false);
        }
        Ok(!self.combined(other, Op::Intersect)?.is_empty())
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
    let corners: Vec<Point> = a.segments().chain(b.segments()).map(|s| s.start()).collect();
    let attempt = |&degrees: &f64| {
        let turn = Affine::rotate(degrees.to_radians());
        let (a_turned, b_turned) = (turned(a, turn), turned(b, turn));
        let contours = linesweeper::binary_op(&a_turned, &b_turned, rule, binary).ok()?;
        let mut path = BezPath::new();
        for contour in contours.contours() {
            let (area, around) = (contour.path.area().abs(), contour.path.perimeter(0.1));
            if area > SLIVER * around {
                let segs = contour.path.segments().map(|s| turn.inverse() * s).collect();
                write(tidy(segs, &corners), &mut path);
            }
        }
        matches(a, b, rule, op, &path).then_some(Region { path })
    };
    TURNS.iter().find_map(attempt).ok_or(Failed)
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

/// Contours as short straight steps, for telling inside from outside.
struct Steps(Vec<Vec<Point>>);

impl Steps {
    fn of(path: &BezPath, tolerance: f64) -> Self {
        let mut contours: Vec<Vec<Point>> = Vec::new();
        kurbo::flatten(path.iter(), tolerance, |e| match e {
            PathEl::MoveTo(p) => contours.push(vec![p]),
            PathEl::LineTo(p) => contours.last_mut().expect("starts with a move").push(p),
            _ => {}
        });
        Self(contours)
    }

    fn winding(&self, p: Point) -> i32 {
        let mut winding = 0;
        for contour in &self.0 {
            for (i, a) in contour.iter().enumerate() {
                let b = contour[(i + 1) % contour.len()];
                if (a.y <= p.y) != (b.y <= p.y) && a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x) > p.x {
                    winding += if b.y > a.y { 1 } else { -1 };
                }
            }
        }
        winding
    }
}

/// Whether `out` is `op` of `a` and `b`, at places either side of every
/// edge and spread over the whole. Places too near an edge that went in to
/// tell are left out.
fn matches(a: &BezPath, b: &BezPath, rule: linesweeper::FillRule, op: Op, out: &BezPath) -> bool {
    const SPREAD: u32 = 256;
    let mut bounds = a.bounding_box();
    if !b.elements().is_empty() {
        bounds = bounds.union(b.bounding_box());
    }
    let near = 5e-4 * bounds.width().max(bounds.height()).max(f64::from(SAME));
    let [sa, sb, so] = [a, b, out].map(|p| Steps::of(p, near / 5.0));
    let right = |p: Point| {
        let (a_has, b_has) = (rule.is_inside(sa.winding(p)), rule.is_inside(sb.winding(p)));
        let wanted = match op {
            Op::Union => a_has || b_has,
            Op::Subtract => a_has && !b_has,
            Op::Intersect => a_has && b_has,
        };
        (so.winding(p) != 0) == wanted
            || a.segments().chain(b.segments()).any(|s| s.nearest(p, NEAREST).distance_sq <= near * near)
    };
    // Every edge that comes out is part of one that went in: a crossing in
    // the wrong place pulls its edges off.
    let on = (1e-5 * bounds.width().max(bounds.height())).max(ON_EDGE);
    let from_edges = out.segments().all(|s| {
        [0.0, 0.25, 0.5, 0.75].iter().all(|&t| {
            let p = s.eval(t);
            a.segments().chain(b.segments()).any(|i| i.nearest(p, NEAREST).distance_sq <= on * on)
        })
    });
    let edges = a.segments().chain(b.segments()).chain(out.segments()).all(|s| {
        [0.25, 0.5, 0.75].iter().all(|&t| {
            let along = s.eval(t + 0.01) - s.eval(t - 0.01);
            let length = along.hypot();
            let side = if length > 0.0 { along.turn_90() * (2.0 * near / length) } else { return true };
            right(s.eval(t) + side) && right(s.eval(t) - side)
        })
    });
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
        && edges
        && (1..=SPREAD).all(|i| {
            right(Point::new(
                bounds.x0 + bounds.width() * halton(i, 2),
                bounds.y0 + bounds.height() * halton(i, 3),
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::shape::{ellipse_path, rect_path};
    use proptest::prelude::*;

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    fn region(path: &[PathCmd]) -> Region {
        Region::of(path, FillRule::NonZero).unwrap()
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
        assert!((area(&Region::of(&path, FillRule::NonZero).unwrap()) - 100.0).abs() < 1e-3);
        assert!((area(&Region::of(&path, FillRule::EvenOdd).unwrap()) - 75.0).abs() < 1e-3);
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
        assert!(!matches(&a.path, &b.path, linesweeper::FillRule::NonZero, Op::Union, &wrong));
        a.combined(&b, Op::Union).unwrap();
    }

    #[test]
    fn a_wrong_result_is_caught() {
        let (a, b) = (rect(0.0, 0.0, 100.0, 100.0), rect(20.0, 20.0, 3.0, 3.0));
        let wrong = |out: &Region| {
            !matches(&a.path, &b.path, linesweeper::FillRule::NonZero, Op::Subtract, &out.path)
        };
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
        #![proptest_config(ProptestConfig::with_cases(64))]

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
}
