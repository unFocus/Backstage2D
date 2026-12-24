//! Hit testing and bounds for scene items, on the CPU with the same lyon
//! paths the renderer tessellates, so what you see is what you hit. The
//! editing stage uses these for picking and selection boxes.

use crate::tessellate::{TOLERANCE, lyon_path};
use crate::text::Typesetter;
use backstage_core::{DrawContent, DrawItem, PathCmd, Shape, StyledPath};
use glam::Vec2;
use lyon::algorithms::aabb::bounding_box;
use lyon::algorithms::hit_test::hit_test_path;
use lyon::math::point;
use lyon::path::PathEvent;
use lyon::path::iterator::PathIterator;

/// An axis-aligned rectangle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Rect {
    /// The smallest rectangle holding every point, or `None` for none.
    pub fn around(points: impl IntoIterator<Item = Vec2>) -> Option<Rect> {
        let mut points = points.into_iter();
        let first = points.next()?;
        Some(
            points
                .fold(Rect { min: first, max: first }, |r, p| Rect { min: r.min.min(p), max: r.max.max(p) }),
        )
    }

    pub fn union(self, other: Rect) -> Rect {
        Rect { min: self.min.min(other.min), max: self.max.max(other.max) }
    }

    /// Whether `point` is inside or on the edge.
    pub fn contains(self, point: Vec2) -> bool {
        self.min.cmple(point).all() && point.cmple(self.max).all()
    }

    /// Whether the two overlap or touch.
    pub fn intersects(self, other: Rect) -> bool {
        self.min.cmple(other.max).all() && other.min.cmple(self.max).all()
    }

    /// Clockwise from the top-left (y down).
    pub fn corners(self) -> [Vec2; 4] {
        [self.min, Vec2::new(self.max.x, self.min.y), self.max, Vec2::new(self.min.x, self.max.y)]
    }
}

/// Whether stage point `p` hits `item`: inside a filled path, or within
/// half a stroke's width (plus `slop`, in stage units) of a stroked one,
/// or inside a line of text's box (its advance, and the font's ascent to
/// descent, so the gaps between letters hit too). Bitmaps aren't drawn
/// yet, so they never hit.
pub fn hit_item(item: &DrawItem, p: Vec2, slop: f32, typesetter: &Typesetter) -> bool {
    let det = item.transform.matrix2.determinant();
    if det.abs() < 1e-12 {
        return false; // Scaled to nothing.
    }
    let local = item.transform.inverse().transform_point2(p);
    // Slop is in stage units; scale it into local ones (an average for a
    // non-uniform scale).
    let local_slop = slop / det.abs().sqrt();
    match &item.content {
        &DrawContent::Shape(shape) => hit_shape(shape, local, local_slop),
        DrawContent::Text { .. } => text_box(item, typesetter)
            .is_some_and(|r| r.min.cmple(local + local_slop).all() && local.cmple(r.max + local_slop).all()),
        DrawContent::Bitmap(_) => false,
    }
}

/// A text item's box in its own space. `None` if its font can't be used.
fn text_box(item: &DrawItem, typesetter: &Typesetter) -> Option<Rect> {
    let DrawContent::Text { text, string } = &item.content else { return None };
    let (min, max) = typesetter.layout(text, string)?.bounds(text.align);
    Some(Rect { min, max })
}

fn hit_shape(shape: &Shape, p: Vec2, slop: f32) -> bool {
    shape.paths.iter().any(|styled| (styled.fill.is_some() && covers(styled, p)) || strokes(styled, p, slop))
}

/// Whether a fill of the path covers `p`.
fn covers(styled: &StyledPath, p: Vec2) -> bool {
    let rule = crate::tessellate::lyon_fill_rule(styled.fill_rule);
    hit_test_path(&point(p.x, p.y), lyon_path(&styled.path).iter(), rule, TOLERANCE)
}

/// Whether the path's stroke, if it has one, is within `slop` of `p`.
fn strokes(styled: &StyledPath, p: Vec2, slop: f32) -> bool {
    let near = |width: f32| distance_to(&lyon_path(&styled.path), p) <= width / 2.0 + slop;
    styled.stroke.as_ref().is_some_and(|s| near(s.width))
}

/// The path of a shape that a fill bucket at stage point `p` paints (DE-6):
/// the topmost one that covers `p`, by its fill rule, or whose stroke is
/// within `slop` stage units. A path with only a stroke counts where its
/// closed contours do: the open ones, and those enclosing nothing, are lines,
/// and let the click through, as a path with no paint does. `None` for
/// anything but a shape.
pub fn fillable_path(item: &DrawItem, p: Vec2, slop: f32) -> Option<usize> {
    let &DrawContent::Shape(shape) = &item.content else { return None };
    let det = item.transform.matrix2.determinant();
    if det.abs() < 1e-12 {
        return None; // Scaled to nothing.
    }
    let local = item.transform.inverse().transform_point2(p);
    let slop = slop / det.abs().sqrt();
    shape.paths.iter().rposition(|styled| {
        let hit = |styled: &StyledPath| covers(styled, local) || strokes(styled, local, slop);
        match (&styled.fill, &styled.stroke) {
            (Some(_), _) => hit(styled),
            (None, Some(_)) => hit(&StyledPath { path: enclosing(&styled.path), ..styled.clone() }),
            (None, None) => false,
        }
    })
}

/// The contours of `path` that are closed and enclose something.
fn enclosing(path: &[PathCmd]) -> Vec<PathCmd> {
    path.chunk_by(|_, next| !matches!(next, PathCmd::MoveTo(_)))
        .filter(|contour| contour.contains(&PathCmd::Close) && !flat(contour))
        .flatten()
        .copied()
        .collect()
}

/// Whether a contour's points and handles all lie on one line (to within a
/// ten-thousandth of its length), so it encloses nothing.
fn flat(contour: &[PathCmd]) -> bool {
    let points: Vec<Vec2> = contour
        .iter()
        .flat_map(|cmd| match *cmd {
            PathCmd::MoveTo(p) | PathCmd::LineTo(p) => vec![p],
            PathCmd::QuadTo(a, p) => vec![a, p],
            PathCmd::CubicTo(a, b, p) => vec![a, b, p],
            PathCmd::Close => vec![],
        })
        .collect();
    let Some(&first) = points.first() else { return true };
    let far = points
        .iter()
        .map(|p| *p - first)
        .max_by(|a, b| a.length_squared().total_cmp(&b.length_squared()))
        .unwrap_or_default();
    let along = far.normalize_or_zero();
    points.iter().all(|p| along.perp_dot(*p - first).abs() <= far.length() * 1e-4)
}

/// Distance from `p` to the nearest point on `path`'s outline.
fn distance_to(path: &lyon::path::Path, p: Vec2) -> f32 {
    let v = |q: lyon::math::Point| Vec2::new(q.x, q.y);
    let mut best = f32::INFINITY;
    for event in path.iter().flattened(TOLERANCE) {
        let (from, to) = match event {
            PathEvent::Line { from, to } => (from, to),
            PathEvent::End { last, first, close: true } => (last, first),
            _ => continue,
        };
        best = best.min(segment_distance(p, v(from), v(to)));
    }
    best
}

fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let len2 = ab.length_squared();
    let t = if len2 > 0.0 { ((p - a).dot(ab) / len2).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

/// `item`'s bounds on the stage: its shape's tight local bounds, grown by
/// half the widest stroke, or its text's box, then transformed. `None` for
/// an empty shape, a bitmap, or text in a font that can't be used.
pub fn item_bounds(item: &DrawItem, typesetter: &Typesetter) -> Option<Rect> {
    item_bounds_in(item, glam::Affine2::IDENTITY, typesetter)
}

/// `item`'s bounds in another space: `to` maps stage coordinates there
/// (say, a node's inverse world transform, for its own box).
pub fn item_bounds_in(item: &DrawItem, to: glam::Affine2, typesetter: &Typesetter) -> Option<Rect> {
    let local = match &item.content {
        &DrawContent::Shape(shape) => shape_bounds(shape)?,
        DrawContent::Text { .. } => text_box(item, typesetter)?,
        DrawContent::Bitmap(_) => return None,
    };
    let m = to * item.transform;
    Rect::around(local.corners().map(|c| m.transform_point2(c)))
}

fn shape_bounds(shape: &Shape) -> Option<Rect> {
    shape
        .paths
        .iter()
        .filter(|s| s.path.len() > 1)
        .map(|styled| {
            let b = bounding_box(lyon_path(&styled.path).iter());
            let grow = styled.stroke.as_ref().map_or(0.0, |s| s.width / 2.0);
            Rect {
                min: Vec2::new(b.min.x, b.min.y) - Vec2::splat(grow),
                max: Vec2::new(b.max.x, b.max.y) + Vec2::splat(grow),
            }
        })
        .reduce(Rect::union)
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::{BlendMode, Color, ColorTransform, NodeId, Paint, Stroke};
    use glam::Affine2;

    /// No fonts: enough for shapes.
    fn none() -> Typesetter {
        Typesetter::new()
    }

    fn item(shape: &Shape, transform: Affine2) -> DrawItem<'_> {
        DrawItem {
            instance: None,
            top: NodeId::from_raw(1),
            node: NodeId::from_raw(1),
            transform,
            opacity: 1.0,
            color: ColorTransform::default(),
            blend: BlendMode::default(),
            content: DrawContent::Shape(shape),
        }
    }

    #[test]
    fn text_hits_its_line_box() {
        use crate::text::tests::{FONT, typesetter};
        let t = typesetter();
        let mut text = backstage_core::Text::new("", FONT, 40.0, Color::BLACK);
        text.align = backstage_core::Align::Center;
        let empty = Shape::default();
        let mut item = item(&empty, Affine2::from_translation(Vec2::new(200.0, 100.0)));
        item.content = DrawContent::Text { text: &text, string: "Score".into() };
        let layout = t.layout(&text, "Score").unwrap();
        let half = layout.advance / 2.0;
        assert!(hit_item(&item, Vec2::new(200.0, 90.0), 0.0, &t), "the middle, above the baseline");
        assert!(hit_item(&item, Vec2::new(200.0 - half + 1.0, 100.0 + layout.descent - 1.0), 0.0, &t));
        assert!(!hit_item(&item, Vec2::new(200.0 + half + 2.0, 90.0), 0.0, &t), "past the end");
        assert!(hit_item(&item, Vec2::new(200.0 + half + 2.0, 90.0), 3.0, &t), "within the slop");
        assert!(!hit_item(&item, Vec2::new(200.0, 100.0 - layout.ascent - 2.0), 0.0, &t), "above the line");
        assert!(!hit_item(&item, Vec2::new(200.0, 90.0), 0.0, &none()), "no font, no hit");

        let b = item_bounds(&item, &t).unwrap();
        assert!((b.min - Vec2::new(200.0 - half, 100.0 - layout.ascent)).length() < 1e-3, "{b:?}");
        assert!((b.max - Vec2::new(200.0 + half, 100.0 + layout.descent)).length() < 1e-3, "{b:?}");
        assert_eq!(item_bounds(&item, &none()), None);
    }

    fn red() -> Option<Paint> {
        Some(Paint::Solid(Color::rgb8(255, 0, 0)))
    }

    #[test]
    fn fills_hit_inside_their_outline_only() {
        let disc = Shape::ellipse(Vec2::ZERO, Vec2::splat(10.0), red(), None);
        let disc = item(&disc, Affine2::from_translation(Vec2::new(100.0, 50.0)));
        assert!(hit_item(&disc, Vec2::new(100.0, 50.0), 0.0, &none()), "centre");
        assert!(hit_item(&disc, Vec2::new(109.0, 50.0), 0.0, &none()), "just inside the edge");
        assert!(!hit_item(&disc, Vec2::new(111.0, 50.0), 0.0, &none()), "just outside");
        assert!(!hit_item(&disc, Vec2::new(108.0, 58.0), 0.0, &none()), "inside the bounding box's corner");
    }

    #[test]
    fn fills_hit_by_their_fill_rule() {
        use crate::tessellate::tests::framed;
        let nonzero = framed(backstage_core::FillRule::NonZero);
        let even_odd = framed(backstage_core::FillRule::EvenOdd);
        let (nonzero, even_odd) = (item(&nonzero, Affine2::IDENTITY), item(&even_odd, Affine2::IDENTITY));
        assert!(hit_item(&nonzero, Vec2::new(5.0, 5.0), 0.0, &none()), "nonzero fills the middle");
        assert!(!hit_item(&even_odd, Vec2::new(5.0, 5.0), 0.0, &none()), "even-odd leaves a hole");
        assert!(hit_item(&even_odd, Vec2::new(1.0, 5.0), 0.0, &none()), "but fills the frame");
    }

    #[test]
    fn a_bucket_finds_the_topmost_path_it_can_fill() {
        use backstage_core::shape::rect_path;
        let black = || Some(Stroke::solid(Color::BLACK, 2.0));
        let line = vec![PathCmd::MoveTo(Vec2::new(0.0, 5.0)), PathCmd::LineTo(Vec2::new(40.0, 5.0))];
        let shape = Shape {
            paths: vec![
                StyledPath::new(rect_path(Vec2::ZERO, Vec2::new(40.0, 20.0)), red(), None),
                StyledPath::new(rect_path(Vec2::splat(4.0), Vec2::splat(12.0)), None, black()),
                StyledPath::new(line, None, black()),
            ],
            relief: Vec::new(),
        };
        let moved = item(&shape, Affine2::from_translation(Vec2::splat(100.0)));
        let at = |x: f32, y: f32, slop| fillable_path(&moved, Vec2::new(100.0 + x, 100.0 + y), slop);
        assert_eq!(at(30.0, 10.0, 0.0), Some(0), "the box");
        assert_eq!(at(10.0, 10.0, 0.0), Some(1), "inside an outline with no fill");
        assert_eq!(at(3.5, 10.0, 0.0), Some(1), "the outer half of its stroke");
        assert_eq!(at(30.0, 5.0, 0.0), Some(0), "through an open line");
        assert_eq!(at(50.0, 10.0, 0.0), None, "beside it all");

        let holed = crate::tessellate::tests::framed(backstage_core::FillRule::EvenOdd);
        let holed = item(&holed, Affine2::IDENTITY);
        assert_eq!(fillable_path(&holed, Vec2::splat(5.0), 0.0), None, "a hole isn't the path's");
        assert_eq!(fillable_path(&holed, Vec2::new(1.0, 5.0), 0.0), Some(0));
    }

    /// What a bucket finds at (`x`, `y`) with `path` over a red box.
    fn bucket_over_a_box(path: Vec<PathCmd>, stroke: Option<Stroke>, x: f32, y: f32) -> Option<usize> {
        use backstage_core::shape::rect_path;
        let shape = Shape {
            paths: vec![
                StyledPath::new(rect_path(Vec2::ZERO, Vec2::splat(50.0)), red(), None),
                StyledPath::new(path, None, stroke),
            ],
            relief: Vec::new(),
        };
        fillable_path(&item(&shape, Affine2::IDENTITY), Vec2::new(x, y), 1.0)
    }

    #[test]
    fn a_bucket_ignores_paths_with_no_paint() {
        let path = backstage_core::shape::rect_path(Vec2::ZERO, Vec2::splat(20.0));
        assert_eq!(bucket_over_a_box(path.clone(), None, 10.0, 10.0), Some(0));
        let stroke = Some(Stroke::solid(Color::BLACK, 2.0));
        assert_eq!(bucket_over_a_box(path, stroke, 10.0, 10.0), Some(1));
    }

    #[test]
    fn a_bucket_lets_open_contours_beside_closed_ones_through() {
        let mut path = backstage_core::shape::rect_path(Vec2::ZERO, Vec2::splat(10.0));
        path.push(PathCmd::MoveTo(Vec2::new(20.0, 0.0)));
        path.push(PathCmd::CubicTo(Vec2::new(20.0, 20.0), Vec2::new(40.0, 20.0), Vec2::new(40.0, 0.0)));
        let at = |x, y| bucket_over_a_box(path.clone(), Some(Stroke::solid(Color::BLACK, 2.0)), x, y);
        assert_eq!(at(5.0, 5.0), Some(1), "in the closed one");
        assert_eq!(at(30.0, 5.0), Some(0), "in the open one's mouth");
        assert_eq!(at(30.0, 15.0), Some(0), "on the open one's stroke");
    }

    #[test]
    fn a_bucket_lets_closed_paths_that_enclose_nothing_through() {
        let v = Vec2::new;
        let line = vec![PathCmd::MoveTo(v(5.0, 5.0)), PathCmd::LineTo(v(35.0, 15.0)), PathCmd::Close];
        let at = |path| bucket_over_a_box(path, Some(Stroke::solid(Color::BLACK, 2.0)), 20.0, 10.0);
        assert_eq!(at(line.clone()), Some(0));
        let mut bent = line;
        bent.insert(2, PathCmd::LineTo(v(20.0, 30.0)));
        assert_eq!(at(bent), Some(1), "a triangle does enclose something");
    }

    #[test]
    fn strokes_hit_within_half_their_width_plus_slop() {
        let ring =
            Shape::ellipse(Vec2::ZERO, Vec2::splat(10.0), None, Some(Stroke::solid(Color::BLACK, 4.0)));
        let ring = item(&ring, Affine2::IDENTITY);
        assert!(!hit_item(&ring, Vec2::ZERO, 0.0, &none()), "an unfilled middle");
        assert!(hit_item(&ring, Vec2::new(11.9, 0.0), 0.0, &none()), "on the stroke");
        assert!(!hit_item(&ring, Vec2::new(13.0, 0.0), 0.0, &none()), "past it");
        assert!(hit_item(&ring, Vec2::new(13.0, 0.0), 1.5, &none()), "within the slop");
    }

    #[test]
    fn transforms_map_the_point_into_the_shape() {
        // 20 × 10 rect at the origin, scaled 2×, turned 90° clockwise,
        // moved to (100, 100): it covers x 80..100, y 100..140.
        let rect = Shape::rect(Vec2::ZERO, Vec2::new(20.0, 10.0), red(), None);
        let m = Affine2::from_translation(Vec2::splat(100.0))
            * Affine2::from_angle(90f32.to_radians())
            * Affine2::from_scale(Vec2::splat(2.0));
        let rect = item(&rect, m);
        assert!(hit_item(&rect, Vec2::new(90.0, 120.0), 0.0, &none()));
        assert!(!hit_item(&rect, Vec2::new(110.0, 120.0), 0.0, &none()));
        assert!(!hit_item(&rect, Vec2::new(90.0, 145.0), 0.0, &none()));

        let b = item_bounds(&rect, &none()).unwrap();
        assert!(b.min.abs_diff_eq(Vec2::new(80.0, 100.0), 1e-3), "{b:?}");
        assert!(b.max.abs_diff_eq(Vec2::new(100.0, 140.0), 1e-3), "{b:?}");
    }

    #[test]
    fn bounds_are_tight_and_include_strokes() {
        let disc =
            Shape::ellipse(Vec2::ZERO, Vec2::splat(10.0), red(), Some(Stroke::solid(Color::BLACK, 2.0)));
        let b = item_bounds(&item(&disc, Affine2::IDENTITY), &none()).unwrap();
        // Tight: the curve, not its control points (which reach 10 too
        // here, but would overshoot on a diagonal arc).
        assert!(b.min.abs_diff_eq(Vec2::splat(-11.0), 1e-3), "{b:?}");
        assert!(b.max.abs_diff_eq(Vec2::splat(11.0), 1e-3), "{b:?}");
        assert_eq!(item_bounds(&item(&Shape::default(), Affine2::IDENTITY), &none()), None, "empty");
    }

    #[test]
    fn rects_intersect_when_they_overlap_or_touch() {
        let r = |x0, y0, x1, y1| Rect { min: Vec2::new(x0, y0), max: Vec2::new(x1, y1) };
        let a = r(0.0, 0.0, 10.0, 10.0);
        assert!(a.intersects(r(5.0, 5.0, 20.0, 20.0)));
        assert!(a.intersects(r(2.0, 2.0, 3.0, 3.0)), "inside");
        assert!(r(2.0, 2.0, 3.0, 3.0).intersects(a), "around");
        assert!(a.intersects(r(10.0, 0.0, 20.0, 10.0)), "touching");
        assert!(!a.intersects(r(11.0, 0.0, 20.0, 10.0)), "beside");
        assert!(!a.intersects(r(0.0, 11.0, 10.0, 20.0)), "below");
    }

    #[test]
    fn squashed_flat_items_never_hit() {
        let rect = Shape::rect(Vec2::ZERO, Vec2::splat(10.0), red(), None);
        let flat = item(&rect, Affine2::from_scale(Vec2::new(1.0, 0.0)));
        assert!(!hit_item(&flat, Vec2::new(5.0, 0.0), 1.0, &none()));
    }
}
