//! Vector artwork: paths with fills and strokes.

use crate::geom::{Color, Vec2};
use crate::id::MaterialId;
use serde::{Deserialize, Serialize};

/// Bezier circle approximation constant: control-point distance per radius.
const KAPPA: f32 = 0.552_284_8;

/// A vector drawing: styled paths, painted in order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Shape {
    pub paths: Vec<StyledPath>,
    /// Sculpted depth (ADR 0011): height layers in the shape's own space,
    /// applied in painter's order, from which a lit project's renderer
    /// bakes normals. With none, the shape is flat. Unlit projects ignore it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relief: Vec<ReliefLayer>,
}

/// One step of a shape's height field, in its own units. Layers apply in
/// order, each over what the ones before it made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ReliefLayer {
    /// Covers what's beneath with a new surface at `level`, domed by `lift`
    /// over `dome` units in from its edge (0: a flat top). An arm in front
    /// of a torso.
    Solid { path: Vec<PathCmd>, level: f32, lift: f32, dome: f32 },
    /// Adds to what's beneath, keeping its form: a strap lying on a torso,
    /// or with a negative `lift`, a dent. Domed as `Solid` is.
    Over { path: Vec<PathCmd>, lift: f32, dome: f32 },
    /// A soft swell, with no rim at its edge, reaching `lift` `width` units
    /// in: a cheek, a pillowed pane.
    Soft { path: Vec<PathCmd>, lift: f32, width: f32 },
    /// A soft line `width` either side of `points`, raised by `amount`, or
    /// grooved if that's negative: a fold, a crease, a thread.
    Line { points: Vec<Vec2>, width: f32, amount: f32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StyledPath {
    pub path: Vec<PathCmd>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<Paint>,
    /// Which parts of the path the fill covers where it crosses itself.
    #[serde(default, skip_serializing_if = "is_default")]
    pub fill_rule: FillRule,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Stroke>,
    /// How it answers light, from the project's materials; matte without.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<MaterialId>,
}

impl StyledPath {
    pub fn new(path: Vec<PathCmd>, fill: Option<Paint>, stroke: Option<Stroke>) -> Self {
        Self { path, fill, fill_rule: FillRule::default(), stroke, material: None }
    }

    pub fn with_material(mut self, material: MaterialId) -> Self {
        self.material = Some(material);
        self
    }
}

/// SVG's fill rules: where a path crosses itself or holds another
/// contour, nonzero fills what any winding covers, and even-odd leaves
/// holes where an even number of contours overlap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FillRule {
    #[default]
    NonZero,
    EvenOdd,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub enum PathCmd {
    MoveTo(Vec2),
    LineTo(Vec2),
    QuadTo(Vec2, Vec2),
    CubicTo(Vec2, Vec2, Vec2),
    Close,
}

/// How many of a gradient's stops are drawn; the renderer drops the rest.
pub const MAX_GRADIENT_STOPS: usize = 8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Paint {
    Solid(Color),
    LinearGradient { start: Vec2, end: Vec2, stops: Vec<GradientStop> },
    RadialGradient { center: Vec2, radius: f32, stops: Vec<GradientStop> },
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    /// Position along the gradient, 0..=1.
    pub offset: f32,
    pub color: Color,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stroke {
    pub paint: Paint,
    pub width: f32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub cap: LineCap,
    #[serde(default, skip_serializing_if = "is_default")]
    pub join: LineJoin,
    #[serde(default = "default_miter_limit", skip_serializing_if = "is_default_miter_limit")]
    pub miter_limit: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LineCap {
    #[default]
    Round,
    Butt,
    Square,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LineJoin {
    #[default]
    Round,
    Miter,
    Bevel,
}

fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}
fn default_miter_limit() -> f32 {
    4.0
}
fn is_default_miter_limit(v: &f32) -> bool {
    *v == default_miter_limit()
}

impl Stroke {
    pub fn solid(color: Color, width: f32) -> Self {
        Self {
            paint: Paint::Solid(color),
            width,
            cap: LineCap::default(),
            join: LineJoin::default(),
            miter_limit: default_miter_limit(),
        }
    }
}

impl Shape {
    pub fn single(path: Vec<PathCmd>, fill: Option<Paint>, stroke: Option<Stroke>) -> Self {
        Self { paths: vec![StyledPath::new(path, fill, stroke)], relief: Vec::new() }
    }

    /// An axis-aligned rectangle with its top-left corner at `origin`.
    pub fn rect(origin: Vec2, size: Vec2, fill: Option<Paint>, stroke: Option<Stroke>) -> Self {
        Self::single(rect_path(origin, size), fill, stroke)
    }

    /// An ellipse centered on `center`.
    pub fn ellipse(center: Vec2, radii: Vec2, fill: Option<Paint>, stroke: Option<Stroke>) -> Self {
        Self::single(ellipse_path(center, radii), fill, stroke)
    }
}

pub fn rect_path(origin: Vec2, size: Vec2) -> Vec<PathCmd> {
    let (x0, y0, x1, y1) = (origin.x, origin.y, origin.x + size.x, origin.y + size.y);
    vec![
        PathCmd::MoveTo(Vec2::new(x0, y0)),
        PathCmd::LineTo(Vec2::new(x1, y0)),
        PathCmd::LineTo(Vec2::new(x1, y1)),
        PathCmd::LineTo(Vec2::new(x0, y1)),
        PathCmd::Close,
    ]
}

/// Four cubic arcs, starting at the rightmost point and going clockwise.
pub fn ellipse_path(c: Vec2, r: Vec2) -> Vec<PathCmd> {
    let k = r * KAPPA;
    let p = |x: f32, y: f32| c + Vec2::new(x, y);
    vec![
        PathCmd::MoveTo(p(r.x, 0.0)),
        PathCmd::CubicTo(p(r.x, k.y), p(k.x, r.y), p(0.0, r.y)),
        PathCmd::CubicTo(p(-k.x, r.y), p(-r.x, k.y), p(-r.x, 0.0)),
        PathCmd::CubicTo(p(-r.x, -k.y), p(-k.x, -r.y), p(0.0, -r.y)),
        PathCmd::CubicTo(p(k.x, -r.y), p(r.x, -k.y), p(r.x, 0.0)),
        PathCmd::Close,
    ]
}
