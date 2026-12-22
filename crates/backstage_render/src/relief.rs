//! Relief (ADR 0011): a shape's authored height layers, baked on the CPU
//! into a map of normals and height in the shape's own space. A lit
//! project's art pass samples it and turns the normals with the item, so
//! relief moves, turns, and mirrors with what it belongs to.
//!
//! Ported from the lit vectors experiment (`examples/lit_vectors/`, round 2),
//! where height layers in painter's order proved the right source: heights
//! stack, normals don't.

use crate::tessellate::lyon_path;
use backstage_core::{PathCmd, ReliefLayer, Shape};
use glam::Vec2;
use lyon::path::PathEvent;
use lyon::path::iterator::PathIterator;

/// Texels per local unit, unless the map's longest side would pass
/// [`MAX_SIDE`].
const TEXELS_PER_UNIT: f32 = 2.0;
const MAX_SIDE: f32 = 512.0;
/// The longest side of a map baked while its shape is dragged.
const DRAFT_SIDE: f32 = 128.0;
/// The most a bake may measure ([`draft_work`]) and still keep up with a
/// drag.
const DRAFT_WORK: f32 = 4e6;
/// How finely layer outlines are flattened, in local units.
const LAYER_TOLERANCE: f32 = 0.2;
/// Light blurs over the finished height soften each hard step into a slope
/// that can catch light.
const BLUR_PASSES: usize = 2;
const BLUR_RADIUS: usize = 1;
/// How wide a hard edge blends, in texels: steeper staircases into dashes.
const EDGE_TEXELS: f32 = 1.5;

/// A shape's baked relief.
#[derive(Debug, Clone, PartialEq)]
pub struct Relief {
    pub size: (u32, u32),
    /// Local coordinates of the map's top-left corner.
    pub origin: Vec2,
    /// Local units per texel.
    pub texel: f32,
    /// Per texel: normal x, normal y (y down, as the art), height in local
    /// units, and 1.
    pub texels: Vec<[f32; 4]>,
}

impl Relief {
    /// No relief: one texel, flat, facing the viewer.
    pub fn flat() -> Self {
        Self { size: (1, 1), origin: Vec2::ZERO, texel: 1.0, texels: vec![[0.0, 0.0, 0.0, 1.0]] }
    }

    fn at(&self, p: Vec2) -> [f32; 4] {
        let q = ((p - self.origin) / self.texel).floor();
        let x = (q.x.max(0.0) as u32).min(self.size.0 - 1);
        let y = (q.y.max(0.0) as u32).min(self.size.1 - 1);
        self.texels[(y * self.size.0 + x) as usize]
    }

    /// The height at local point `p`.
    pub fn height_at(&self, p: Vec2) -> f32 {
        self.at(p)[2]
    }

    /// The normal's xy at local point `p`.
    pub fn normal_at(&self, p: Vec2) -> Vec2 {
        let t = self.at(p);
        Vec2::new(t[0], t[1])
    }

    /// The texels as `Rgba16Float` bytes, for upload.
    pub fn half_bytes(&self) -> Vec<u8> {
        self.texels.iter().flatten().flat_map(|&v| half_bits(v).to_le_bytes()).collect()
    }
}

/// A straight-line copy of a filled path's outline.
pub struct Outline(Vec<(Vec2, Vec2)>);

impl Outline {
    /// Flattened to `tolerance`: coarser is faster to measure against.
    pub fn within(cmds: &[PathCmd], tolerance: f32) -> Self {
        let v = |q: lyon::math::Point| Vec2::new(q.x, q.y);
        let mut segments = Vec::new();
        for event in lyon_path(cmds).iter().flattened(tolerance) {
            match event {
                PathEvent::Line { from, to } => segments.push((v(from), v(to))),
                // A fill closes every subpath, even an open one.
                PathEvent::End { last, first, .. } if last != first => segments.push((v(last), v(first))),
                _ => {}
            }
        }
        Self(segments)
    }

    /// The corners of its bounding box, or `None` if it's empty.
    pub fn bounds(&self) -> Option<(Vec2, Vec2)> {
        let mut points = self.0.iter().flat_map(|s| [s.0, s.1]);
        let first = points.next()?;
        Some(points.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p))))
    }

    /// How far inside the outline `p` is, or 0 outside (non-zero winding).
    pub fn depth(&self, p: Vec2) -> f32 {
        let mut winding = 0;
        let mut nearest = f32::INFINITY;
        for &(a, b) in &self.0 {
            let ab = b - a;
            let t = ((p - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
            nearest = nearest.min((a + ab * t).distance_squared(p));
            let side = ab.perp_dot(p - a);
            if a.y <= p.y && b.y > p.y && side > 0.0 {
                winding += 1;
            } else if a.y > p.y && b.y <= p.y && side < 0.0 {
                winding -= 1;
            }
        }
        if winding == 0 { 0.0 } else { nearest.sqrt() }
    }
}

/// The dome's profile: a quarter circle `bevel` wide and `bevel` high, flat
/// beyond that. `distance` is measured inward from the edge.
pub fn dome(distance: f32, bevel: f32) -> f32 {
    if distance <= 0.0 || bevel <= 0.0 {
        return 0.0;
    }
    let t = (distance / bevel).min(1.0);
    bevel * (1.0 - (1.0 - t) * (1.0 - t)).sqrt()
}

/// A layer, flattened and ready to measure against.
enum Layer {
    Solid { outline: Outline, level: f32, lift: f32, dome: f32 },
    Over { outline: Outline, lift: f32, dome: f32 },
    Soft { outline: Outline, lift: f32, width: f32 },
    Line { points: Vec<Vec2>, width: f32, amount: f32 },
}

impl Layer {
    fn of(layer: &ReliefLayer) -> Self {
        let outline = |path: &[PathCmd]| Outline::within(path, LAYER_TOLERANCE);
        match layer {
            ReliefLayer::Solid { path, level, lift, dome } => {
                Layer::Solid { outline: outline(path), level: *level, lift: *lift, dome: *dome }
            }
            ReliefLayer::Over { path, lift, dome } => {
                Layer::Over { outline: outline(path), lift: *lift, dome: *dome }
            }
            ReliefLayer::Soft { path, lift, width } => {
                Layer::Soft { outline: outline(path), lift: *lift, width: *width }
            }
            ReliefLayer::Line { points, width, amount } => {
                Layer::Line { points: points.clone(), width: *width, amount: *amount }
            }
        }
    }

    /// The local corners of what this layer can change.
    fn bounds(&self) -> Option<(Vec2, Vec2)> {
        match self {
            Layer::Solid { outline, .. } | Layer::Over { outline, .. } | Layer::Soft { outline, .. } => {
                outline.bounds()
            }
            Layer::Line { points, width, .. } => {
                let first = *points.first()?;
                let (lo, hi) = points.iter().fold((first, first), |(lo, hi), &p| (lo.min(p), hi.max(p)));
                Some((lo - Vec2::splat(*width), hi + Vec2::splat(*width)))
            }
        }
    }

    /// The new height at `p`, over `below`. A part's edge blends over `edge`
    /// units, so that a hard step doesn't staircase at the map's resolution.
    fn apply(&self, p: Vec2, below: f32, edge: f32) -> f32 {
        // A dome normalized to 1, so `lift` alone sets how tall it stands.
        let rise = |depth: f32, dome: f32| {
            if dome > 0.0 { self::dome(depth, dome) / dome } else { (depth / edge).min(1.0) }
        };
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        match self {
            Layer::Solid { outline, level, lift, dome } => {
                let depth = outline.depth(p);
                if depth <= 0.0 {
                    return below;
                }
                let surface = level + lift * rise(depth, *dome);
                below + (surface - below) * (depth / edge).min(1.0)
            }
            Layer::Over { outline, lift, dome } => below + lift * rise(outline.depth(p), *dome),
            Layer::Soft { outline, lift, width } => {
                below + lift * smooth((outline.depth(p) / width.max(1e-6)).min(1.0))
            }
            Layer::Line { points, width, amount } => {
                let nearest = match points.as_slice() {
                    [only] => only.distance(p),
                    _ => points
                        .windows(2)
                        .map(|s| segment_distance(p, s[0], s[1]))
                        .fold(f32::INFINITY, f32::min),
                };
                below + amount * smooth((1.0 - nearest / width.max(1e-6)).max(0.0))
            }
        }
    }
}

fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

/// Bakes `shape`'s relief layers, or `None` if it has none (it's flat).
pub fn bake(shape: &Shape) -> Option<Relief> {
    bake_layers(&shape.relief, MAX_SIDE)
}

/// [`bake`] for a shape changing every frame: the same map, unless it
/// would take too long to keep up, and then a coarser one.
pub fn bake_draft(shape: &Shape) -> Option<Relief> {
    let layers = flatten(&shape.relief);
    let slow = draft_work(&layers) > DRAFT_WORK;
    bake_flat(&layers, if slow { DRAFT_SIDE } else { MAX_SIDE })
}

/// How much a full bake of `layers` measures: each layer's texels times its
/// outline's segments.
fn draft_work(layers: &[Layer]) -> f32 {
    let work = |layer: &Layer| {
        let (lo, hi) = layer.bounds()?;
        let size = hi - lo;
        let texels = TEXELS_PER_UNIT.min(MAX_SIDE / size.max_element().max(1.0));
        let segments = match layer {
            Layer::Solid { outline, .. } | Layer::Over { outline, .. } | Layer::Soft { outline, .. } => {
                outline.0.len()
            }
            Layer::Line { points, .. } => points.len(),
        };
        Some(size.x * size.y * texels * texels * segments as f32)
    };
    layers.iter().filter_map(work).sum()
}

/// [`bake`] for `layers`, with the map's longest side at most `max_side`
/// texels.
pub fn bake_layers(layers: &[ReliefLayer], max_side: f32) -> Option<Relief> {
    bake_flat(&flatten(layers), max_side)
}

fn flatten(layers: &[ReliefLayer]) -> Vec<Layer> {
    layers.iter().map(Layer::of).collect()
}

fn bake_flat(layers: &[Layer], max_side: f32) -> Option<Relief> {
    let (min, max) =
        layers.iter().filter_map(Layer::bounds).reduce(|(lo, hi), (l, h)| (lo.min(l), hi.max(h)))?;
    let span = (max - min).max_element().max(1.0);
    let texel = (1.0 / TEXELS_PER_UNIT).max(span / max_side);
    // Room for the blur and the slopes to reach past the outermost edge.
    let margin = (BLUR_RADIUS * BLUR_PASSES + 2) as f32 * texel;
    let origin = min - Vec2::splat(margin);
    let extent = max - min + Vec2::splat(2.0 * margin);
    let (w, h) = ((extent.x / texel).ceil() as usize + 1, (extent.y / texel).ceil() as usize + 1);

    let mut field = vec![0.0; w * h];
    let edge = EDGE_TEXELS * texel;
    for layer in layers {
        let Some((lo, hi)) = layer.bounds() else { continue };
        let first = ((lo - origin) / texel).floor().max(Vec2::ZERO);
        let last = ((hi - origin) / texel).ceil();
        for y in first.y as usize..(last.y.max(0.0) as usize + 1).min(h) {
            for x in first.x as usize..(last.x.max(0.0) as usize + 1).min(w) {
                let p = origin + (Vec2::new(x as f32, y as f32) + 0.5) * texel;
                field[y * w + x] = layer.apply(p, field[y * w + x], edge);
            }
        }
    }
    for _ in 0..BLUR_PASSES {
        blur(&mut field, (w, h), BLUR_RADIUS);
    }
    let texels = relief_texels(&field, (w, h), texel);
    Some(Relief { size: (w as u32, h as u32), origin, texel, texels })
}

/// One box blur pass along each axis.
pub fn blur(height: &mut [f32], (w, h): (usize, usize), radius: usize) {
    let mut line = Vec::new();
    let mut pass = |height: &mut [f32], count: usize, len: usize, at: &dyn Fn(usize, usize) -> usize| {
        for i in 0..count {
            line.clear();
            line.extend((0..len).map(|j| height[at(i, j)]));
            // The window before the first step, which adds its leading edge.
            let mut sum: f32 = line[..radius.min(len)].iter().sum();
            for j in 0..len {
                if j + radius < len {
                    sum += line[j + radius];
                }
                if j > radius {
                    sum -= line[j - radius - 1];
                }
                // Windows are short near the ends, so average what they hold.
                let first = j.saturating_sub(radius);
                let last = (j + radius).min(len - 1);
                height[at(i, j)] = sum / (last - first + 1) as f32;
            }
        }
    };
    pass(height, h, w, &|y, x| y * w + x);
    pass(height, w, h, &|x, y| y * w + x);
}

/// Normals from a height field's slopes, with the height alongside.
fn relief_texels(height: &[f32], (w, h): (usize, usize), texel: f32) -> Vec<[f32; 4]> {
    let sample = |x: i64, y: i64| {
        let x = x.clamp(0, w as i64 - 1) as usize;
        let y = y.clamp(0, h as i64 - 1) as usize;
        height[y * w + x]
    };
    let mut texels = Vec::with_capacity(w * h);
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            // Height rises inward, so the surface faces down the slope.
            let slope = Vec2::new(sample(x + 1, y) - sample(x - 1, y), sample(x, y + 1) - sample(x, y - 1))
                / (2.0 * texel);
            let normal = (-slope).extend(1.0).normalize();
            texels.push([normal.x, normal.y, sample(x, y), 1.0]);
        }
    }
    texels
}

/// A 32-bit float as an `Rgba16Float` component. Values too small to matter
/// flush to zero, and relief never overflows.
pub fn half_bits(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    if exponent <= 0 {
        return sign;
    }
    if exponent >= 31 {
        return sign | 0x7c00;
    }
    sign | ((exponent as u16) << 10) | ((bits >> 13) & 0x3ff) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::shape::rect_path;

    fn square(from: f32, to: f32) -> Vec<PathCmd> {
        rect_path(Vec2::splat(from), Vec2::splat(to - from))
    }

    fn bake(layers: &[ReliefLayer]) -> Relief {
        bake_layers(layers, MAX_SIDE).unwrap()
    }

    fn line(from: Vec2, to: Vec2, width: f32, amount: f32) -> ReliefLayer {
        ReliefLayer::Line { points: vec![from, to], width, amount }
    }

    #[test]
    fn a_draft_is_coarse_only_when_a_full_map_is_slow() {
        let disc = |radius: f32| {
            let path = backstage_core::shape::ellipse_path(Vec2::ZERO, Vec2::splat(radius));
            Shape { relief: vec![ReliefLayer::Soft { path, lift: 6.0, width: 10.0 }], ..Default::default() }
        };
        let (small, big) = (disc(20.0), disc(400.0));
        assert_eq!(bake_draft(&small), super::bake(&small));
        let longest = |r: Relief| r.size.0.max(r.size.1) as f32;
        let (draft, full) = (longest(bake_draft(&big).unwrap()), longest(super::bake(&big).unwrap()));
        assert!(full > MAX_SIDE && (DRAFT_SIDE..DRAFT_SIDE * 1.25).contains(&draft), "{draft} of {full}");
    }

    #[test]
    fn no_layers_is_no_relief() {
        assert_eq!(bake_layers(&[], MAX_SIDE), None);
        assert_eq!(super::bake(&Shape::default()), None);
    }

    #[test]
    fn a_part_on_top_adds_to_what_it_lies_on() {
        let relief = bake(&[
            ReliefLayer::Solid { path: square(10.0, 110.0), level: 4.0, lift: 0.0, dome: 0.0 },
            ReliefLayer::Over { path: square(40.0, 80.0), lift: 3.0, dome: 2.0 },
        ]);
        assert!((relief.height_at(Vec2::new(20.0, 60.0)) - 4.0).abs() < 1e-3);
        assert!(
            (relief.height_at(Vec2::new(60.0, 60.0)) - 7.0).abs() < 1e-3,
            "the strap stands on the torso"
        );
        assert!(relief.height_at(Vec2::new(5.0, 60.0)).abs() < 1e-3, "nothing outside changes");
    }

    #[test]
    fn layers_apply_in_painters_order() {
        let over = || ReliefLayer::Over { path: square(40.0, 80.0), lift: 3.0, dome: 0.0 };
        let solid = || ReliefLayer::Solid { path: square(40.0, 80.0), level: 5.0, lift: 0.0, dome: 0.0 };
        let mid = Vec2::splat(60.0);
        assert!((bake(&[over(), solid()]).height_at(mid) - 5.0).abs() < 1e-3);
        assert!((bake(&[solid(), over()]).height_at(mid) - 8.0).abs() < 1e-3);
    }

    #[test]
    fn a_soft_swell_has_no_rim_where_a_dome_does() {
        let soft = bake(&[ReliefLayer::Soft { path: square(30.0, 90.0), lift: 6.0, width: 20.0 }]);
        let hard = bake(&[ReliefLayer::Over { path: square(30.0, 90.0), lift: 6.0, dome: 20.0 }]);
        let near_edge = Vec2::new(31.5, 60.0);
        assert!(soft.height_at(near_edge) < 0.3, "the swell starts gently: {}", soft.height_at(near_edge));
        assert!(hard.height_at(near_edge) > 1.5, "the dome starts steeply: {}", hard.height_at(near_edge));
        assert!((soft.height_at(Vec2::splat(60.0)) - 6.0).abs() < 1e-3, "both reach full height");
        assert!((hard.height_at(Vec2::splat(60.0)) - 6.0).abs() < 1e-3);
    }

    #[test]
    fn a_raised_bars_two_sides_tilt_opposite_ways() {
        let relief = bake(&[line(Vec2::new(60.0, 0.0), Vec2::new(60.0, 120.0), 12.0, 8.0)]);
        assert!(relief.normal_at(Vec2::new(54.0, 60.0)).x < -0.2, "the left side faces left");
        assert!(relief.normal_at(Vec2::new(66.0, 60.0)).x > 0.2, "the right side faces right");
        let ridge = relief.normal_at(Vec2::new(60.0, 60.0));
        assert!(ridge.length() < 0.1, "its ridge faces the viewer: {ridge}");
    }

    #[test]
    fn a_groove_lowers() {
        let relief = bake(&[line(Vec2::new(0.0, 60.0), Vec2::new(120.0, 60.0), 5.0, -3.0)]);
        assert!(relief.height_at(Vec2::new(60.0, 60.0)) < -2.0);
    }

    #[test]
    fn a_domed_squares_sides_face_their_own_ways() {
        let relief = bake(&[ReliefLayer::Over { path: square(-50.0, 50.0), lift: 10.0, dome: 10.0 }]);
        for (p, out) in [
            (Vec2::new(-46.0, 0.0), Vec2::NEG_X),
            (Vec2::new(46.0, 0.0), Vec2::X),
            (Vec2::new(0.0, -46.0), Vec2::NEG_Y),
            (Vec2::new(0.0, 46.0), Vec2::Y),
        ] {
            let n = relief.normal_at(p);
            assert!(n.length() > 0.3 && n.normalize().dot(out) > 0.99, "at {p}: {n}");
        }
    }

    #[test]
    fn the_map_covers_the_layers_and_stays_small() {
        let relief = bake(&[ReliefLayer::Soft { path: square(-25.0, 25.0), lift: 2.0, width: 5.0 }]);
        assert!(relief.origin.x < -25.0 && relief.origin.y < -25.0);
        let far = relief.origin + Vec2::new(relief.size.0 as f32, relief.size.1 as f32) * relief.texel;
        assert!(far.x > 25.0 && far.y > 25.0);
        assert_eq!(relief.texel, 0.5, "two texels a unit for small art");
        let huge = bake(&[ReliefLayer::Soft { path: square(0.0, 4000.0), lift: 2.0, width: 5.0 }]);
        assert!(huge.size.0 as f32 <= MAX_SIDE + 16.0, "{:?}", huge.size);
    }

    #[test]
    fn blurring_an_even_field_changes_nothing_even_at_its_edges() {
        let (w, h) = (24, 18);
        for radius in [1, 2, 5] {
            let mut field = vec![3.0; w * h];
            blur(&mut field, (w, h), radius);
            assert!(field.iter().all(|&v| (v - 3.0).abs() < 1e-4), "radius {radius}: {field:?}");
        }
    }

    #[test]
    fn blurring_spreads_a_spike_evenly_and_keeps_it_local() {
        let (w, h) = (21, 21);
        let mut field = vec![0.0; w * h];
        field[10 * w + 10] = 9.0;
        blur(&mut field, (w, h), 1);
        assert!((field[10 * w + 10] - 1.0).abs() < 1e-5);
        assert!((field[9 * w + 11] - 1.0).abs() < 1e-5);
        assert_eq!(field[10 * w + 13], 0.0, "beyond its reach");
        assert_eq!(field[10 * w], 0.0, "and not streaked along its row");
    }

    #[test]
    fn half_floats_encode() {
        assert_eq!(half_bits(0.0), 0);
        assert_eq!(half_bits(1.0), 0x3c00);
        assert_eq!(half_bits(-2.0), 0xc000);
        assert_eq!(half_bits(0.5), 0x3800);
        assert_eq!(half_bits(1e9), 0x7c00);
        assert_eq!(half_bits(1e-9), 0);
    }
}
