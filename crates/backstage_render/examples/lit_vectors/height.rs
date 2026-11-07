//! The derived base of ADR 0010's height channel: a shape's height, from the
//! distance to its edge, baked on the CPU in the shape's own space.

use backstage_core::{PathCmd, Shape};
use backstage_render::tessellate::TOLERANCE;
use glam::Vec2;
use lyon::math::point;
use lyon::path::iterator::PathIterator;
use lyon::path::{Path, PathEvent};

/// Texels per local unit, unless that would pass [`MAX_SIDE`].
const TEXELS_PER_UNIT: f32 = 2.0;
const MAX_SIDE: f32 = 384.0;
/// Box blurs run over the height, which together approximate a Gaussian.
const BLUR_PASSES: usize = 3;
/// The blur's radius as a share of the bevel's width.
const BLUR_SHARE: f32 = 0.12;

/// One shape's relief.
#[derive(Debug, Clone, PartialEq)]
pub struct Relief {
    pub size: (u32, u32),
    /// Local coordinates of the map's top-left corner.
    pub origin: Vec2,
    /// Local units per texel.
    pub texel: f32,
    /// Per texel: normal x, normal y, height in local units, 1.
    pub texels: Vec<[f32; 4]>,
}

impl Relief {
    /// A flat shape's relief: one texel, facing the viewer.
    pub fn flat() -> Self {
        Self { size: (1, 1), origin: Vec2::ZERO, texel: 1.0, texels: vec![[0.0, 0.0, 0.0, 1.0]] }
    }

    #[cfg(test)]
    fn at(&self, p: Vec2) -> [f32; 4] {
        let q = ((p - self.origin) / self.texel).floor();
        let x = (q.x.max(0.0) as u32).min(self.size.0 - 1);
        let y = (q.y.max(0.0) as u32).min(self.size.1 - 1);
        self.texels[(y * self.size.0 + x) as usize]
    }

    /// The height at local point `p`.
    #[cfg(test)]
    pub fn height_at(&self, p: Vec2) -> f32 {
        self.at(p)[2]
    }

    /// The normal's xy at local point `p`.
    #[cfg(test)]
    pub fn normal_at(&self, p: Vec2) -> Vec2 {
        let t = self.at(p);
        Vec2::new(t[0], t[1])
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

/// A straight-line copy of a filled path's outline.
pub struct Outline(Vec<(Vec2, Vec2)>);

impl Outline {
    pub fn of(cmds: &[PathCmd]) -> Self {
        Self::within(cmds, TOLERANCE)
    }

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

/// `backstage_render`'s `lyon_path` is crate-private, and this experiment
/// stays out of the engine's API.
fn lyon_path(cmds: &[PathCmd]) -> Path {
    let mut builder = Path::builder();
    let mut open = false;
    let p = |v: Vec2| point(v.x, v.y);
    for cmd in cmds {
        match *cmd {
            PathCmd::MoveTo(to) => {
                if open {
                    builder.end(false);
                }
                builder.begin(p(to));
                open = true;
            }
            PathCmd::LineTo(to) if open => {
                builder.line_to(p(to));
            }
            PathCmd::QuadTo(c, to) if open => {
                builder.quadratic_bezier_to(p(c), p(to));
            }
            PathCmd::CubicTo(c1, c2, to) if open => {
                builder.cubic_bezier_to(p(c1), p(c2), p(to));
            }
            PathCmd::Close if open => {
                builder.end(true);
                open = false;
            }
            _ => {}
        }
    }
    if open {
        builder.end(false);
    }
    builder.build()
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

/// Bakes `shape`'s relief: each filled path is a dome over `bevel` local
/// units, and paths that overlap take the higher one, so that they don't
/// crease where they meet.
pub fn bake(shape: &Shape, bevel: f32) -> Relief {
    bake_up_to(shape, bevel, MAX_SIDE)
}

/// [`bake`], with the map's longest side limited to `max_side` texels.
pub fn bake_up_to(shape: &Shape, bevel: f32, max_side: f32) -> Relief {
    let outlines: Vec<Outline> =
        shape.paths.iter().filter(|p| p.fill.is_some()).map(|p| Outline::of(&p.path)).collect();
    let mut points = outlines.iter().flat_map(|o| o.0.iter().map(|s| s.0));
    let Some(first) = points.next() else { return Relief::flat() };
    let (min, max) = points.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)));

    let span = (max - min).max_element().max(1.0);
    let texel = (1.0 / TEXELS_PER_UNIT).max(span / max_side);
    let radius = ((bevel * BLUR_SHARE / texel).round() as usize).max(1);
    // The blur spreads height past the edge by up to this much.
    let margin = (radius * BLUR_PASSES + 2) as f32 * texel;
    let origin = min - Vec2::splat(margin);
    let extent = max - min + Vec2::splat(2.0 * margin);
    let w = (extent.x / texel).ceil() as usize + 1;
    let h = (extent.y / texel).ceil() as usize + 1;

    let mut height = vec![0.0; w * h];
    for outline in &outlines {
        let Some((lo, hi)) = outline.bounds() else { continue };
        let first = ((lo - origin) / texel).floor().max(Vec2::ZERO);
        let last = ((hi - origin) / texel).ceil();
        for y in first.y as usize..(last.y as usize + 1).min(h) {
            for x in first.x as usize..(last.x as usize + 1).min(w) {
                let p = origin + (Vec2::new(x as f32, y as f32) + 0.5) * texel;
                let raised = dome(outline.depth(p), bevel);
                height[y * w + x] = f32::max(height[y * w + x], raised);
            }
        }
    }
    for _ in 0..BLUR_PASSES {
        blur(&mut height, (w, h), radius);
    }

    let texels = relief_texels(&height, (w, h), texel);
    Relief { size: (w as u32, h as u32), origin, texel, texels }
}

/// Normals from a height field's slopes, with the height alongside.
pub fn relief_texels(height: &[f32], (w, h): (usize, usize), texel: f32) -> Vec<[f32; 4]> {
    let sample = |x: i64, y: i64| {
        let x = x.clamp(0, w as i64 - 1) as usize;
        let y = y.clamp(0, h as i64 - 1) as usize;
        height[y * w + x]
    };
    let mut texels = Vec::with_capacity(w * h);
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            // Height rises inward, so the surface faces down the slope. y is
            // down, and a normal's xy uses the same axes as the art.
            let slope = Vec2::new(sample(x + 1, y) - sample(x - 1, y), sample(x, y + 1) - sample(x, y - 1))
                / (2.0 * texel);
            let normal = (-slope).extend(1.0).normalize();
            texels.push([normal.x, normal.y, sample(x, y), 1.0]);
        }
    }
    texels
}

/// A 32-bit float as an `Rgba16Float` component. Values too small to matter
/// flush to zero, and the bake's values never overflow.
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
    use backstage_core::{Color, Paint};

    fn fill() -> Option<Paint> {
        Some(Paint::Solid(Color::WHITE))
    }

    fn disc() -> Relief {
        bake(&Shape::ellipse(Vec2::ZERO, Vec2::splat(40.0), fill(), None), 20.0)
    }

    #[test]
    fn a_disc_rises_from_the_rim_to_a_flat_top() {
        let relief = disc();
        let centre = relief.height_at(Vec2::ZERO);
        assert!((centre - 20.0).abs() < 0.5, "as high as the bevel is wide: {centre}");
        assert!(relief.height_at(Vec2::new(38.0, 0.0)) < centre / 2.0);
        assert!(relief.height_at(Vec2::new(55.0, 0.0)) < 1e-3, "nothing outside");
        assert!(relief.normal_at(Vec2::ZERO).length() < 0.02, "the top faces the viewer");
    }

    #[test]
    fn a_discs_normals_point_outward() {
        let relief = disc();
        for angle in (0..8).map(|i| i as f32 * std::f32::consts::FRAC_PI_4) {
            let out = Vec2::from_angle(angle);
            let n = relief.normal_at(out * 32.0);
            assert!(n.length() > 0.3, "the slope tilts: {n}");
            assert!(n.normalize().dot(out) > 0.97, "{angle}: {n}");
        }
    }

    #[test]
    fn a_rectangles_sides_face_their_own_ways() {
        let relief = bake(&Shape::rect(Vec2::new(-50.0, -30.0), Vec2::new(100.0, 60.0), fill(), None), 10.0);
        for (p, out) in [
            (Vec2::new(-46.0, 0.0), Vec2::NEG_X),
            (Vec2::new(46.0, 0.0), Vec2::X),
            (Vec2::new(0.0, -26.0), Vec2::NEG_Y),
            (Vec2::new(0.0, 26.0), Vec2::Y),
        ] {
            let n = relief.normal_at(p);
            assert!(n.length() > 0.3 && n.normalize().dot(out) > 0.99, "at {p}: {n}");
        }
    }

    #[test]
    fn a_wider_bevel_is_taller_until_the_shape_runs_out() {
        let shape = Shape::ellipse(Vec2::ZERO, Vec2::splat(40.0), fill(), None);
        let height = |bevel| bake(&shape, bevel).height_at(Vec2::ZERO);
        assert!(height(10.0) < height(20.0));
        assert!(height(20.0) < height(40.0));
        assert!(height(80.0) < 80.0 * 0.9, "a bevel past the middle never reaches its full height");
    }

    #[test]
    fn overlapping_paths_take_the_higher_dome() {
        let mut shape = Shape::ellipse(Vec2::new(-15.0, 0.0), Vec2::splat(30.0), fill(), None);
        shape.paths.extend(Shape::ellipse(Vec2::new(15.0, 0.0), Vec2::splat(30.0), fill(), None).paths);
        let relief = bake(&shape, 10.0);
        // Where the second path's edge runs inside the first, there's no crease.
        assert!(relief.height_at(Vec2::new(-15.0, 0.0)) > 9.0);
        assert!(relief.normal_at(Vec2::new(-15.0, 0.0)).length() < 0.05);
    }

    #[test]
    fn a_shape_with_no_fill_is_flat() {
        assert_eq!(bake(&Shape::default(), 10.0), Relief::flat());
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
