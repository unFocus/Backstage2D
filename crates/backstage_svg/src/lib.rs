//! SVG import (DE-1 in `docs/specs/drawing-and-relief-editing.md`).
//!
//! [`import`] reads an SVG (or SVGZ) file into a tree of nodes: each SVG
//! group becomes a `Group` node (its transform and opacity on the node), and
//! each path becomes its own `Shape` node with one styled path. usvg
//! resolves CSS, `use`, units, the viewBox, and basic shapes into paths
//! first. What has no counterpart here is dropped and counted as a
//! [`Warning`]: text, images, filters, clip paths, masks, patterns, dashes,
//! and the like.
//!
//! Only the editor links this crate (`dependency_boundaries.rs`): shipped
//! games never parse SVG.

#![forbid(unsafe_code)]

use backstage_core::{
    BlendMode, Color, CompId, Composition, FillRule, GradientStop, LineCap, LineJoin, Node, NodeId, NodeKind,
    Paint, PathCmd, Props, Shape, Stroke, StyledPath, Transform, Vec2,
};
use std::collections::BTreeMap;
use std::fmt;
use std::io::Read;
use std::str::FromStr;
use svgtypes::{Length, LengthUnit, PathParser, PathSegment};
use usvg::roxmltree::Document;
use usvg::tiny_skia_path::PathSegment as Drawn;

/// An arc, circle, or rounded corner with a larger radius is refused. usvg cuts
/// one into more curves the larger it is: about 150 at this size, 80,000 at
/// 1e28, and without end at infinity.
const MAX_RADIUS: f64 = 1e12;
/// The most an SVGZ file may unpack to: a small one could fill the memory.
const MAX_UNZIPPED: u64 = 64 * 1024 * 1024;
/// A path with more commands in a row than this that draw nothing is refused: a
/// close after a close, or an arc too short to turn. usvg goes a call deeper for
/// each: a thousand overflow a small stack in a debug build, and tens of
/// thousands any.
const MAX_EMPTY: usize = 100;
/// An arc whose ends are closer than this, for a radius of 1, may turn by less
/// than an `f64` can tell from nothing (about 1e-16), and then has no curves.
const SHORTEST_ARC: f64 = 1e-12;

/// An SVG read into nodes, without IDs yet.
#[derive(Debug, Clone, PartialEq)]
pub struct Imported {
    /// The file's size in pixels (its `width` and `height`, or its viewBox).
    pub size: Vec2,
    /// The root group: the viewBox's transform, and the file's content.
    pub root: Item,
    /// What was dropped or approximated, by kind, in kind order.
    pub warnings: Vec<Warning>,
}

/// A node and the nodes under it. `node.children` is empty: IDs come later.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub node: Node,
    pub children: Vec<Item>,
}

/// Something the import dropped or drew differently, and how many times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Warning {
    pub kind: WarningKind,
    pub count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum WarningKind {
    /// `<text>` elements, which need fonts: dropped.
    Text,
    /// `<image>` elements: dropped.
    Image,
    /// Groups with filters: drawn without them.
    Filter,
    /// Groups with clip paths: drawn unclipped.
    ClipPath,
    /// Groups with masks: drawn unmasked.
    Mask,
    /// Pattern fills and strokes: dropped.
    Pattern,
    /// Dashed strokes: drawn solid.
    Dash,
    /// Gradients that reflect or repeat: drawn padded.
    Spread,
    /// Blend modes with no counterpart: drawn normally.
    BlendMode,
    /// Paths that paint their stroke under their fill: stroke drawn on top.
    StrokeFirst,
    /// Radial gradients stretched or skewed into ellipses: drawn circular.
    EllipticalGradient,
    /// Radial gradients with a focal point: drawn centred.
    FocalPoint,
    /// Groups flattened to nothing (a transform with no inverse): dropped.
    Degenerate,
}

impl fmt::Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use WarningKind::*;
        let (one, many) = match self.kind {
            Text => ("text element dropped (text needs a font)", "text elements dropped (text needs a font)"),
            Image => ("image dropped", "images dropped"),
            Filter => ("group drawn without its filter", "groups drawn without their filters"),
            ClipPath => ("group drawn without its clip path", "groups drawn without their clip paths"),
            Mask => ("group drawn without its mask", "groups drawn without their masks"),
            Pattern => ("pattern paint dropped", "pattern paints dropped"),
            Dash => ("dashed stroke drawn solid", "dashed strokes drawn solid"),
            Spread => ("repeating gradient drawn padded", "repeating gradients drawn padded"),
            BlendMode => ("unsupported blend mode drawn normally", "unsupported blend modes drawn normally"),
            StrokeFirst => ("stroke drawn over its fill", "strokes drawn over their fills"),
            EllipticalGradient => {
                ("elliptical gradient drawn circular", "elliptical gradients drawn circular")
            }
            FocalPoint => ("radial gradient's focal point ignored", "radial gradients' focal points ignored"),
            Degenerate => ("group with a flat transform dropped", "groups with flat transforms dropped"),
        };
        write!(f, "{} {}", self.count, if self.count == 1 { one } else { many })
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("not a readable SVG file: {0}")]
    Parse(#[from] usvg::Error),
    #[error("an arc or radius in the file is too large to draw")]
    HugeRadius,
    #[error("a path in the file has over {MAX_EMPTY} commands in a row that draw nothing")]
    ManyEmpty,
    #[error("the file unpacks to over {} MiB", MAX_UNZIPPED >> 20)]
    TooLarge,
    #[error("the file draws nothing")]
    Empty,
}

/// Reads an SVG or SVGZ file. `name` names the root group.
pub fn import(bytes: &[u8], name: &str) -> Result<Imported, ImportError> {
    // No resolvers: external and embedded images are never loaded (an
    // SVG must not make the editor read other files), and they're
    // counted as dropped below.
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|_, _, _, _| None),
            resolve_string: Box::new(|_, _, _| None),
        },
    };
    let unzipped;
    let bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
        unzipped = unzip(bytes)?;
        &unzipped[..]
    } else {
        bytes
    };
    let text = std::str::from_utf8(bytes).map_err(|_| usvg::Error::NotAnUtf8Str)?;
    let options = usvg::roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = Document::parse_with_options(text, options).map_err(usvg::Error::ParsingFailed)?;
    // By name in any namespace: usvg skips the ones it doesn't know, and
    // `node.attribute` would return whichever comes first.
    for d in doc.descendants().flat_map(|n| n.attributes()).filter(|a| a.name() == "d") {
        check_path(d.value())?;
    }
    if largest_radius(&doc) > MAX_RADIUS {
        return Err(ImportError::HugeRadius);
    }
    let tree = usvg::Tree::from_xmltree(&doc, &usvg::Options::default(), &resolvers)?;
    let mut cx = Cx::default();
    // usvg drops text without its `text` feature, and images without a
    // resolver: count them in the document itself.
    count_dropped_elements(&doc, &mut cx);
    let mut root = cx.group(tree.root(), name.to_owned());
    let Some(root_item) = root.take() else { return Err(ImportError::Empty) };
    if root_item.children.is_empty() {
        return Err(ImportError::Empty);
    }
    let size = Vec2::new(tree.size().width(), tree.size().height());
    let warnings = cx.warnings.into_iter().map(|(kind, count)| Warning { kind, count }).collect();
    Ok(Imported { size, root: root_item, warnings })
}

impl Imported {
    /// The import as composition `id`, with root node `root`, its other
    /// nodes numbered by `ids` in tree order (parents first).
    pub fn into_composition(self, id: CompId, root: NodeId, mut ids: impl FnMut() -> NodeId) -> Composition {
        let mut comp = Composition::new(id, self.root.node.name.clone(), root);
        fn add(item: Item, id: NodeId, comp: &mut Composition, ids: &mut dyn FnMut() -> NodeId) {
            let children: Vec<_> = item.children.into_iter().map(|child| (ids(), child)).collect();
            let node = Node { children: children.iter().map(|(id, _)| *id).collect(), ..item.node };
            comp.nodes.insert(id, node);
            for (child_id, child) in children {
                add(child, child_id, comp, ids);
            }
        }
        add(self.root, root, &mut comp, &mut ids);
        comp
    }
}

#[derive(Default)]
struct Cx {
    warnings: BTreeMap<WarningKind, usize>,
    groups: usize,
    paths: usize,
}

impl Cx {
    fn warn(&mut self, kind: WarningKind) {
        *self.warnings.entry(kind).or_default() += 1;
    }

    /// A group and what's under it, or `None` if nothing in it draws.
    fn group(&mut self, group: &usvg::Group, name: String) -> Option<Item> {
        if !group.filters().is_empty() {
            self.warn(WarningKind::Filter);
        }
        if group.clip_path().is_some() {
            self.warn(WarningKind::ClipPath);
        }
        if group.mask().is_some() {
            self.warn(WarningKind::Mask);
        }
        let Some(transform) = decompose(group.transform()) else {
            self.warn(WarningKind::Degenerate);
            return None;
        };
        let blend = match group.blend_mode() {
            usvg::BlendMode::Normal => BlendMode::Normal,
            usvg::BlendMode::Multiply => BlendMode::Multiply,
            usvg::BlendMode::Screen => BlendMode::Screen,
            usvg::BlendMode::Overlay => BlendMode::Overlay,
            usvg::BlendMode::Darken => BlendMode::Darken,
            usvg::BlendMode::Lighten => BlendMode::Lighten,
            usvg::BlendMode::PlusLighter => BlendMode::Add,
            _ => {
                self.warn(WarningKind::BlendMode);
                BlendMode::Normal
            }
        };
        let mut children = Vec::new();
        for child in group.children() {
            let item = match child {
                usvg::Node::Group(g) => {
                    self.groups += 1;
                    let name = named(g.id(), "group", self.groups);
                    self.group(g, name)
                }
                usvg::Node::Path(p) => self.path(p),
                // Counted from the document, which sees them all.
                usvg::Node::Image(_) | usvg::Node::Text(_) => None,
            };
            children.extend(item);
        }
        if children.is_empty() {
            return None;
        }
        let rest = Props { transform, opacity: group.opacity().get(), blend, ..Props::default() };
        Some(Item { node: Node::new(name, NodeKind::Group).with_rest(rest), children })
    }

    fn path(&mut self, path: &usvg::Path) -> Option<Item> {
        self.paths += 1;
        let name = named(path.id(), "path", self.paths);
        if path.paint_order() == usvg::PaintOrder::StrokeAndFill
            && path.fill().is_some()
            && path.stroke().is_some()
        {
            self.warn(WarningKind::StrokeFirst);
        }
        let cmds = path_cmds(path.data());
        let (fill, fill_rule) = match path.fill() {
            Some(fill) => {
                let rule = match fill.rule() {
                    usvg::FillRule::NonZero => FillRule::NonZero,
                    usvg::FillRule::EvenOdd => FillRule::EvenOdd,
                };
                (self.paint(fill.paint(), fill.opacity().get()), rule)
            }
            None => (None, FillRule::NonZero),
        };
        let stroke = path.stroke().and_then(|s| {
            if s.dasharray().is_some() {
                self.warn(WarningKind::Dash);
            }
            let paint = self.paint(s.paint(), s.opacity().get())?;
            let cap = match s.linecap() {
                usvg::LineCap::Butt => LineCap::Butt,
                usvg::LineCap::Round => LineCap::Round,
                usvg::LineCap::Square => LineCap::Square,
            };
            let join = match s.linejoin() {
                usvg::LineJoin::Miter | usvg::LineJoin::MiterClip => LineJoin::Miter,
                usvg::LineJoin::Round => LineJoin::Round,
                usvg::LineJoin::Bevel => LineJoin::Bevel,
            };
            Some(Stroke { paint, width: s.width().get(), cap, join, miter_limit: s.miterlimit().get() })
        });
        if fill.is_none() && stroke.is_none() {
            return None;
        }
        let styled = StyledPath { fill_rule, ..StyledPath::new(cmds, fill, stroke) };
        let mut node = Node::new(name, NodeKind::Shape(Shape { paths: vec![styled], relief: Vec::new() }));
        node.rest.visible = path.is_visible();
        Some(Item { node, children: Vec::new() })
    }

    /// A paint with `opacity` folded into its alpha. `None` for patterns.
    fn paint(&mut self, paint: &usvg::Paint, opacity: f32) -> Option<Paint> {
        let stops = |cx: &mut Self, base: &usvg::BaseGradient| {
            if base.spread_method() != usvg::SpreadMethod::Pad {
                cx.warn(WarningKind::Spread);
            }
            base.stops()
                .iter()
                .map(|s| GradientStop {
                    offset: s.offset().get(),
                    color: color(s.color(), s.opacity().get() * opacity),
                })
                .collect::<Vec<_>>()
        };
        Some(match paint {
            usvg::Paint::Color(c) => Paint::Solid(color(*c, opacity)),
            usvg::Paint::LinearGradient(g) => {
                let (start, end) =
                    linear_in_user_space(g.transform(), Vec2::new(g.x1(), g.y1()), Vec2::new(g.x2(), g.y2()));
                Paint::LinearGradient { start, end, stops: stops(self, g) }
            }
            usvg::Paint::RadialGradient(g) => {
                if (g.fx(), g.fy()) != (g.cx(), g.cy()) || g.fr().get() > 0.0 {
                    self.warn(WarningKind::FocalPoint);
                }
                let (center, radius, exact) =
                    radial_in_user_space(g.transform(), Vec2::new(g.cx(), g.cy()), g.r().get());
                if !exact {
                    self.warn(WarningKind::EllipticalGradient);
                }
                Paint::RadialGradient { center, radius, stops: stops(self, g) }
            }
            usvg::Paint::Pattern(_) => {
                self.warn(WarningKind::Pattern);
                return None;
            }
        })
    }
}

fn named(id: &str, kind: &str, n: usize) -> String {
    if id.is_empty() { format!("{kind} {n}") } else { id.to_owned() }
}

fn color(c: usvg::Color, alpha: f32) -> Color {
    Color { a: alpha.clamp(0.0, 1.0), ..Color::rgb8(c.red, c.green, c.blue) }
}

fn path_cmds(path: &usvg::tiny_skia_path::Path) -> Vec<PathCmd> {
    let v = |p: usvg::tiny_skia_path::Point| Vec2::new(p.x, p.y);
    path.segments()
        .map(|segment| match segment {
            Drawn::MoveTo(p) => PathCmd::MoveTo(v(p)),
            Drawn::LineTo(p) => PathCmd::LineTo(v(p)),
            Drawn::QuadTo(c, p) => PathCmd::QuadTo(v(c), v(p)),
            Drawn::CubicTo(c1, c2, p) => PathCmd::CubicTo(v(c1), v(c2), v(p)),
            Drawn::Close => PathCmd::Close,
        })
        .collect()
}

/// A 2D affine matrix as a node's `Transform`: rotation, then a skew along
/// x, then scale (`local_matrix` with no skew along y and no pivot), which
/// any invertible matrix has exactly. A mirror comes out as a negative
/// scale along y. `None` for a matrix that flattens everything.
pub fn decompose(m: usvg::Transform) -> Option<Transform> {
    // x' = sx·x + kx·y + tx, y' = ky·x + sy·y + ty.
    let (a, b, c, d) = (m.sx, m.ky, m.kx, m.sy);
    let scale_x = a.hypot(b);
    if !m.is_finite() || !scale_x.is_finite() || scale_x <= 0.0 {
        return None;
    }
    let angle = b.atan2(a);
    let (sin, cos) = angle.sin_cos();
    // R⁻¹·M is upper triangular: [[scale_x, tan(skew)·scale_y], [0, scale_y]].
    let scale_y = -c * sin + d * cos;
    if scale_y.abs() <= f32::EPSILON * scale_x {
        return None;
    }
    let skew = ((c * cos + d * sin) / scale_y).atan();
    Some(Transform {
        position: Vec2::new(m.tx, m.ty),
        rotation: angle.to_degrees(),
        scale: Vec2::new(scale_x, scale_y),
        skew: Vec2::new(skew.to_degrees(), 0.0),
        pivot: Vec2::ZERO,
    })
}

fn apply(m: usvg::Transform, p: Vec2) -> Vec2 {
    Vec2::new(m.sx * p.x + m.kx * p.y + m.tx, m.ky * p.x + m.sy * p.y + m.ty)
}

/// A linear gradient from `start` to `end` in gradient space, mapped by
/// `m` into the path's space, exactly. A linear gradient stays linear under
/// any affine map, though its axis turns unless the map is a similarity:
/// the value at `u` is `dot(m⁻¹·u − start, d) / |d|²`, so it runs along
/// `g = m⁻ᵀ·d / |d|²` from `m·start`, reaching 1 at `m·start + g / |g|²`.
pub fn linear_in_user_space(m: usvg::Transform, start: Vec2, end: Vec2) -> (Vec2, Vec2) {
    let d = end - start;
    let det = m.sx * m.sy - m.kx * m.ky;
    let from = apply(m, start);
    if d.length_squared() == 0.0 || det == 0.0 || !det.is_finite() {
        return (from, apply(m, end));
    }
    // m⁻ᵀ = [[sy, −ky], [−kx, sx]] / det.
    let g = Vec2::new(m.sy * d.x - m.ky * d.y, -m.kx * d.x + m.sx * d.y) / det / d.length_squared();
    (from, from + g / g.length_squared())
}

/// A radial gradient's centre and radius in the path's space, and whether
/// that's exact: only a similarity keeps a circle a circle. Otherwise the
/// radius is the one with the same area.
pub fn radial_in_user_space(m: usvg::Transform, center: Vec2, radius: f32) -> (Vec2, f32, bool) {
    let (x, y) = (Vec2::new(m.sx, m.ky), Vec2::new(m.kx, m.sy));
    let det = (m.sx * m.sy - m.kx * m.ky).abs();
    let tolerance = 1e-4 * x.length_squared().max(y.length_squared());
    let exact = (x.length_squared() - y.length_squared()).abs() <= tolerance && x.dot(y).abs() <= tolerance;
    (apply(m, center), radius * det.sqrt(), exact)
}

/// Counts the `<text>` and `<image>` elements in the document, which usvg
/// drops without telling.
fn count_dropped_elements(doc: &Document, cx: &mut Cx) {
    const SVG: &str = "http://www.w3.org/2000/svg";
    for node in doc.descendants().filter(|n| n.tag_name().namespace() == Some(SVG)) {
        match node.tag_name().name() {
            // Text inside text (`tspan`, `textPath`) is part of its `text`.
            "text" => cx.warn(WarningKind::Text),
            "image" => cx.warn(WarningKind::Image),
            _ => {}
        }
    }
}

fn unzip(bytes: &[u8]) -> Result<Vec<u8>, ImportError> {
    let mut out = Vec::new();
    let mut reader = flate2::read::GzDecoder::new(bytes).take(MAX_UNZIPPED + 1);
    reader.read_to_end(&mut out).map_err(|_| usvg::Error::MalformedGZip)?;
    if reader.limit() == 0 { Err(ImportError::TooLarge) } else { Ok(out) }
}

/// Refuses a path with an arc past [`MAX_RADIUS`] or too many commands in
/// a row that draw nothing. It reads the path as usvg does, up to the first
/// mistake.
fn check_path(d: &str) -> Result<(), ImportError> {
    let (mut start, mut at) = ((0.0, 0.0), (0.0, 0.0));
    let mut empty = 0;
    for segment in PathParser::from(d).map_while(Result::ok) {
        let from = if segment.is_abs() { (0.0, 0.0) } else { at };
        let to = match segment {
            PathSegment::ClosePath { .. } => start,
            PathSegment::HorizontalLineTo { x, .. } => (from.0 + x, at.1),
            PathSegment::VerticalLineTo { y, .. } => (at.0, from.1 + y),
            PathSegment::MoveTo { x, y, .. }
            | PathSegment::LineTo { x, y, .. }
            | PathSegment::CurveTo { x, y, .. }
            | PathSegment::SmoothCurveTo { x, y, .. }
            | PathSegment::Quadratic { x, y, .. }
            | PathSegment::SmoothQuadratic { x, y, .. }
            | PathSegment::EllipticalArc { x, y, .. } => (from.0 + x, from.1 + y),
        };
        let mut draws = !matches!(segment, PathSegment::ClosePath { .. });
        if let PathSegment::EllipticalArc { rx, ry, x_axis_rotation, .. } = segment {
            let (radius, length) = arc(at, to, (rx, ry), x_axis_rotation);
            draws = length >= SHORTEST_ARC;
            // Not a number, too, which numbers past an `f64`'s range make.
            if radius.is_nan() || radius > MAX_RADIUS {
                return Err(ImportError::HugeRadius);
            }
        }
        empty = if draws { 0 } else { empty + 1 };
        if empty > MAX_EMPTY {
            return Err(ImportError::ManyEmpty);
        }
        if let PathSegment::MoveTo { .. } = segment {
            start = to;
        }
        at = to;
    }
    Ok(())
}

/// The larger radius an arc is drawn with, and how far apart its ends are if its
/// radii were 1, at most 1. Radii too small to reach from end to end are enlarged
/// until they do (SVG 1.1, F.6.6).
fn arc(from: (f64, f64), to: (f64, f64), (rx, ry): (f64, f64), rotation: f64) -> (f64, f64) {
    let (rx, ry) = (rx.abs(), ry.abs());
    // Drawn as a straight line, as usvg decides it.
    if rx <= 1e-5 || ry <= 1e-5 || from == to {
        return (0.0, 1.0);
    }
    let (sin, cos) = rotation.to_radians().sin_cos();
    let (x, y) = ((from.0 - to.0) / 2.0, (from.1 - to.1) / 2.0);
    let scale = ((cos * x + sin * y) / rx).hypot((cos * y - sin * x) / ry);
    // Not `max`, which would lose a scale that isn't a number.
    (rx.max(ry) * if scale <= 1.0 { 1.0 } else { scale }, scale.min(1.0))
}

/// The largest radius a circle, an ellipse, or a rounded corner could have. It's
/// exact for a plain number. One relative to the font size or the viewport is
/// taken at the largest that could be anywhere in the file: finding its own would
/// mean resolving CSS and `use` as usvg does.
fn largest_radius(doc: &Document) -> f64 {
    let attributes = || doc.descendants().flat_map(|n| n.attributes().map(move |a| (n, a)));
    let mut largest = 0f64;
    let (mut of_font, mut of_viewport) = (0f64, 0f64);
    for (_, a) in attributes().filter(|(_, a)| matches!(a.name(), "r" | "rx" | "ry")) {
        let Ok(length) = Length::from_str(a.value()) else { continue };
        let n = length.number.abs();
        match length.unit {
            LengthUnit::Em | LengthUnit::Ex => of_font = of_font.max(n),
            LengthUnit::Percent => of_viewport = of_viewport.max(n / 100.0),
            _ => largest = largest.max(pixels(length)),
        }
    }
    if of_font == 0.0 && of_viewport == 0.0 {
        return largest;
    }

    // The largest font size: the largest given in absolute units, times the
    // largest relative one for each element it could be nested in. `use` can
    // nest elements deeper than they are in the file.
    let (mut font, mut nested) = (16f64, 1f64);
    let inline =
        attributes().filter(|(_, a)| matches!(a.name(), "font-size" | "style")).map(|(_, a)| a.value());
    let sheets = doc.descendants().filter(|n| n.tag_name().name() == "style");
    for text in inline.chain(sheets.flat_map(|n| n.descendants()).filter_map(|n| n.text())) {
        for length in sizes(text) {
            match length {
                Size::Absolute(n) => font = font.max(n),
                Size::Relative(n) => nested = nested.max(n),
            }
        }
    }
    let elements = || doc.descendants().filter(|n| n.is_element());
    let depth = if elements().any(|n| n.tag_name().name() == "use") {
        elements().count()
    } else {
        elements().map(|n| n.ancestors().count()).max().unwrap_or(0)
    };
    let font = font * nested.powf(depth as f64);

    // The largest viewport, likewise. Only these elements make one.
    let (mut viewport, mut nested) = (100f64, 1f64);
    for (node, a) in attributes() {
        match a.name() {
            "viewBox" => {
                for length in sizes(a.value()) {
                    let (Size::Absolute(n) | Size::Relative(n)) = length;
                    viewport = viewport.max(n);
                }
            }
            "width" | "height" if matches!(node.tag_name().name(), "svg" | "symbol" | "use") => {
                let Ok(length) = Length::from_str(a.value()) else { continue };
                let n = length.number.abs();
                match length.unit {
                    LengthUnit::Em | LengthUnit::Ex => viewport = viewport.max(n * font),
                    LengthUnit::Percent => nested = nested.max(n / 100.0),
                    _ => viewport = viewport.max(pixels(length)),
                }
            }
            _ => {}
        }
    }
    let depth = elements().filter(|n| matches!(n.tag_name().name(), "svg" | "symbol")).count();
    let viewport = viewport * nested.powf(depth as f64);
    // None of them, times a size past an `f64`'s range, isn't a number.
    let times = |n: f64, size: f64| if n == 0.0 { 0.0 } else { n * size };
    largest.max(times(of_font, font)).max(times(of_viewport, viewport))
}

/// An absolute length in pixels, at usvg's 96 to the inch.
fn pixels(length: Length) -> f64 {
    let scale = match length.unit {
        LengthUnit::In => 96.0,
        LengthUnit::Cm => 96.0 / 2.54,
        LengthUnit::Mm => 96.0 / 25.4,
        LengthUnit::Pt => 96.0 / 72.0,
        LengthUnit::Pc => 16.0,
        _ => 1.0,
    };
    length.number.abs() * scale
}

/// A size found in CSS, whatever its sign: in pixels, or as a multiple of
/// another.
#[derive(Debug, PartialEq)]
enum Size {
    Absolute(f64),
    Relative(f64),
}

/// Every size in some CSS or a list of numbers, whatever it's for. Names,
/// colours, and IDs aren't sizes, whatever digits they have.
fn sizes(text: &str) -> Vec<Size> {
    let bytes = text.as_bytes();
    let run = |mut at: usize, of: fn(&u8) -> bool| {
        while bytes.get(at).is_some_and(of) {
            at += 1;
        }
        at
    };
    let in_name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_') || !b.is_ascii();
    let mut found = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        at = run(at, u8::is_ascii_digit);
        if bytes.get(at) == Some(&b'.') {
            at = run(at + 1, u8::is_ascii_digit);
        }
        // An exponent, unless it's the start of `em`.
        if at > start && matches!(bytes.get(at), Some(b'e' | b'E')) {
            let sign = matches!(bytes.get(at + 1), Some(b'+' | b'-')) as usize;
            let end = run(at + 1 + sign, u8::is_ascii_digit);
            if end > at + 1 + sign {
                at = end;
            }
        }
        if at == start {
            // A name or a `#` colour, or anything else, one byte at a time.
            at = match bytes[at] {
                b'#' => run(at + 1, in_name),
                b if b.is_ascii_alphabetic() || b == b'_' || !b.is_ascii() => {
                    let end = run(at, in_name);
                    // `larger` and `x-large` multiply the size around them.
                    if text.get(at..end).is_some_and(|name| name.contains("large")) {
                        found.push(Size::Relative(1.2f64.powi(3)));
                    }
                    end
                }
                _ => at + 1,
            };
            continue;
        }
        let Ok(number) = text[start..at].parse::<f64>() else { continue };
        let unit = run(at, |b| b.is_ascii_alphabetic() || *b == b'%');
        found.push(match &text[at..unit] {
            "em" | "ex" => Size::Relative(number),
            "%" => Size::Relative(number / 100.0),
            unit => match Length::from_str(&format!("1{unit}")) {
                Ok(one) => Size::Absolute(number * pixels(one)),
                Err(_) => Size::Absolute(number),
            },
        });
        at = unit;
    }
    found
}
