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
use usvg::roxmltree::Document;
use usvg::tiny_skia_path::PathSegment;

/// Larger numbers in a path or a radius are refused. usvg cuts an arc into more
/// curves the larger it is: about 150 at this size, and without end at infinity,
/// which is what it makes of a number past an `f32`'s range.
const MAX_NUMBER: f64 = 1e12;
/// A path closed more times than this in a row is refused. Once is all that
/// draws anything, and usvg goes a call deeper for each: a thousand
/// overflow a small stack in a debug build, and tens of thousands any.
const MAX_CLOSES: usize = 100;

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
    #[error("a path or radius in the file has a number too large to draw")]
    HugeNumber,
    #[error("a path in the file is closed over {MAX_CLOSES} times in a row")]
    ManyCloses,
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
        unzipped = usvg::decompress_svgz(bytes)?;
        &unzipped[..]
    } else {
        bytes
    };
    let text = std::str::from_utf8(bytes).map_err(|_| usvg::Error::NotAnUtf8Str)?;
    let options = usvg::roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let doc = Document::parse_with_options(text, options).map_err(usvg::Error::ParsingFailed)?;
    if has_a_huge_number(&doc) {
        return Err(ImportError::HugeNumber);
    }
    if doc.descendants().filter_map(|n| n.attribute("d")).any(|d| closes_in_a_row(d) > MAX_CLOSES) {
        return Err(ImportError::ManyCloses);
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
            PathSegment::MoveTo(p) => PathCmd::MoveTo(v(p)),
            PathSegment::LineTo(p) => PathCmd::LineTo(v(p)),
            PathSegment::QuadTo(c, p) => PathCmd::QuadTo(v(c), v(p)),
            PathSegment::CubicTo(c1, c2, p) => PathCmd::CubicTo(v(c1), v(c2), v(p)),
            PathSegment::Close => PathCmd::Close,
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

/// Whether a path or a radius has a number past [`MAX_NUMBER`].
fn has_a_huge_number(doc: &Document) -> bool {
    doc.descendants()
        .flat_map(|node| node.attributes())
        .filter(|a| matches!(a.name(), "d" | "r" | "rx" | "ry"))
        .any(|a| largest_number(a.value()) > MAX_NUMBER)
}

/// The most close commands in a row in a path.
fn closes_in_a_row(path: &str) -> usize {
    let (mut run, mut most) = (0, 0);
    for b in path.bytes() {
        match b {
            b'z' | b'Z' => run += 1,
            b' ' | b'\t' | b'\n' | b'\r' | b',' => {}
            _ => run = 0,
        }
        most = most.max(run);
    }
    most
}

/// The largest number in a list as SVG writes them, where separators may be
/// left out (`1-2.5.5e3`), whatever its sign.
fn largest_number(list: &str) -> f64 {
    let bytes = list.as_bytes();
    let digits = |mut at: usize| {
        while bytes.get(at).is_some_and(u8::is_ascii_digit) {
            at += 1;
        }
        at
    };
    let (mut at, mut largest) = (0, 0f64);
    while at < bytes.len() {
        let start = at;
        at = digits(at);
        if bytes.get(at) == Some(&b'.') {
            at = digits(at + 1);
        }
        if at > start && matches!(bytes.get(at), Some(b'e' | b'E')) {
            let sign = matches!(bytes.get(at + 1), Some(b'+' | b'-')) as usize;
            let end = digits(at + 1 + sign);
            if end > at + 1 + sign {
                at = end;
            }
        }
        // `None` inside a character that isn't ASCII.
        largest = largest.max(list.get(start..at).and_then(|n| n.parse().ok()).unwrap_or(0.0));
        if at == start {
            at += 1;
        }
    }
    largest
}
