//! A custom normal map: authored height layers baked to a normal map, and the
//! map as a file. Height is the source because layers stack, where normals
//! don't combine cleanly. What the renderer takes is only the normals, so a map
//! painted or generated elsewhere goes through the same door.

use crate::height::{self, Outline, Relief};
use glam::Vec2;

/// How finely layer outlines are flattened, in stage units: a quarter of a
/// typical texel is plenty, and far quicker to measure against.
const LAYER_TOLERANCE: f32 = 0.2;
/// Light blurs run over the finished height, to soften each hard step into a
/// slope that can catch light.
const BLUR_PASSES: usize = 2;
const BLUR_RADIUS: usize = 1;
/// How wide a part's edge blends, in texels.
const EDGE_TEXELS: f32 = 1.5;

/// One authored step of the height field. They apply in painter's order.
pub enum Layer {
    /// Covers what's beneath: a new surface at `level`, domed by `lift` over
    /// `dome` units from its edge. An arm in front of a torso.
    Solid { outline: Outline, level: f32, lift: f32, dome: f32 },
    /// Adds to what's beneath, keeping its form. A strap lying on a torso, or
    /// with a negative `lift`, a dent.
    Over { outline: Outline, lift: f32, dome: f32 },
    /// Adds a soft swell that fades to nothing at its edge, with no rim: a
    /// cheek, a brow, a hewn face on a stone. `width` is how far in it takes to
    /// reach its full `lift`.
    Soft { outline: Outline, lift: f32, width: f32 },
    /// A soft line `width` either side of `points`, raised by `amount`, or
    /// grooved if that's negative. A fold, a crease, a crack.
    Line { points: Vec<Vec2>, width: f32, amount: f32 },
}

impl Layer {
    /// The stage-space corners of what this layer can change.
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
            if dome > 0.0 { height::dome(depth, dome) / dome } else { (depth / edge).min(1.0) }
        };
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
                let t = (outline.depth(p) / width).min(1.0);
                below + lift * t * t * (3.0 - 2.0 * t)
            }
            Layer::Line { points, width, amount } => {
                let nearest =
                    points.windows(2).map(|s| segment_distance(p, s[0], s[1])).fold(f32::INFINITY, f32::min);
                let t = (1.0 - nearest / width).max(0.0);
                below + amount * t * t * (3.0 - 2.0 * t)
            }
        }
    }
}

fn segment_distance(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.length_squared().max(1e-9)).clamp(0.0, 1.0);
    (a + ab * t).distance(p)
}

/// A layer's outline, ready for [`Layer`], at this module's tolerance.
pub fn outline(cmds: &[backstage_core::PathCmd]) -> Outline {
    Outline::within(cmds, LAYER_TOLERANCE)
}

/// The height field, in stage units, `size` texels of `texel` units each.
fn height_field(layers: &[Layer], size: (u32, u32), texel: f32) -> Vec<f32> {
    let (w, h) = (size.0 as usize, size.1 as usize);
    let mut field = vec![0.0; w * h];
    for layer in layers {
        let Some((lo, hi)) = layer.bounds() else { continue };
        let first = (lo / texel).floor().max(Vec2::ZERO);
        let last = (hi / texel).ceil();
        for y in first.y as usize..(last.y.max(0.0) as usize + 1).min(h) {
            for x in first.x as usize..(last.x.max(0.0) as usize + 1).min(w) {
                let p = (Vec2::new(x as f32, y as f32) + 0.5) * texel;
                field[y * w + x] = layer.apply(p, field[y * w + x], EDGE_TEXELS * texel);
            }
        }
    }
    field
}

/// Bakes `layers` into a normal map. Its height channel stays zero: a file has
/// none, and a baked map should light exactly as its exported file does.
pub fn bake(layers: &[Layer], size: (u32, u32), texel: f32) -> Relief {
    let mut field = height_field(layers, size, texel);
    let dimensions = (size.0 as usize, size.1 as usize);
    for _ in 0..BLUR_PASSES {
        height::blur(&mut field, dimensions, BLUR_RADIUS);
    }
    let mut texels = height::relief_texels(&field, dimensions, texel);
    for t in &mut texels {
        t[2] = 0.0;
    }
    Relief { size, origin: Vec2::ZERO, texel, texels }
}

/// The map as 8-bit RGB. Green points up, the convention most tools use.
pub fn to_rgb(map: &Relief) -> Vec<u8> {
    let channel = |v: f32| ((v * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut rgb = Vec::with_capacity(map.texels.len() * 3);
    for t in &map.texels {
        let z = (1.0 - t[0] * t[0] - t[1] * t[1]).max(0.0).sqrt();
        rgb.extend([channel(t[0]), channel(-t[1]), channel(z)]);
    }
    rgb
}

/// The reverse of [`to_rgb`], for a map covering the stage from its origin.
pub fn from_rgb(rgb: &[u8], size: (u32, u32), texel: f32) -> Relief {
    let channel = |v: u8| v as f32 / 255.0 * 2.0 - 1.0;
    let texels = rgb.as_chunks::<3>().0.iter().map(|c| [channel(c[0]), -channel(c[1]), 0.0, 1.0]).collect();
    Relief { size, origin: Vec2::ZERO, texel, texels }
}

pub fn save(map: &Relief, path: &str) -> Result<(), String> {
    image::save_buffer(path, &to_rgb(map), map.size.0, map.size.1, image::ColorType::Rgb8)
        .map_err(|e| format!("writing {path}: {e}"))
}

/// Loads a map that must be `size` texels, to line up with the art.
pub fn load(path: &str, size: (u32, u32), texel: f32) -> Result<Relief, String> {
    let image = image::open(path).map_err(|e| format!("reading {path}: {e}"))?.into_rgb8();
    if image.dimensions() != size {
        let (w, h) = image.dimensions();
        return Err(format!("{path} is {w}x{h}, but this art needs a map of {}x{}", size.0, size.1));
    }
    Ok(from_rgb(image.as_raw(), size, texel))
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::Shape;

    const SIZE: (u32, u32) = (120, 120);

    fn square(from: f32, to: f32) -> Outline {
        let shape = Shape::rect(Vec2::splat(from), Vec2::splat(to - from), None, None);
        outline(&shape.paths[0].path)
    }

    fn at(field: &[f32], x: u32, y: u32) -> f32 {
        field[(y * SIZE.0 + x) as usize]
    }

    fn normal(map: &Relief, x: u32, y: u32) -> Vec2 {
        let t = map.texels[(y * map.size.0 + x) as usize];
        Vec2::new(t[0], t[1])
    }

    #[test]
    fn a_part_on_top_adds_to_what_it_lies_on() {
        let layers = [
            Layer::Solid { outline: square(10.0, 110.0), level: 4.0, lift: 0.0, dome: 0.0 },
            Layer::Over { outline: square(40.0, 80.0), lift: 3.0, dome: 2.0 },
        ];
        let field = height_field(&layers, SIZE, 1.0);
        assert_eq!(at(&field, 20, 60), 4.0);
        assert_eq!(at(&field, 60, 60), 7.0, "the strap stands on the torso");
        assert_eq!(at(&field, 5, 60), 0.0, "and nothing outside changes");
    }

    #[test]
    fn a_solid_part_covers_what_is_beneath() {
        let layers = [
            Layer::Line {
                points: vec![Vec2::new(0.0, 60.0), Vec2::new(120.0, 60.0)],
                width: 4.0,
                amount: 9.0,
            },
            Layer::Solid { outline: square(40.0, 80.0), level: 2.0, lift: 0.0, dome: 0.0 },
        ];
        let field = height_field(&layers, SIZE, 1.0);
        assert!(at(&field, 20, 60) > 8.0, "the ridge, where nothing covers it");
        assert_eq!(at(&field, 60, 60), 2.0, "hidden under the part");
    }

    #[test]
    fn layers_apply_in_painters_order() {
        let over = || Layer::Over { outline: square(40.0, 80.0), lift: 3.0, dome: 0.0 };
        let solid = || Layer::Solid { outline: square(40.0, 80.0), level: 5.0, lift: 0.0, dome: 0.0 };
        assert_eq!(at(&height_field(&[over(), solid()], SIZE, 1.0), 60, 60), 5.0);
        assert_eq!(at(&height_field(&[solid(), over()], SIZE, 1.0), 60, 60), 8.0);
    }

    #[test]
    fn a_soft_swell_has_no_rim_where_a_dome_does() {
        let swell = Layer::Soft { outline: square(30.0, 90.0), lift: 6.0, width: 20.0 };
        let dome = Layer::Over { outline: square(30.0, 90.0), lift: 6.0, dome: 20.0 };
        let soft = height_field(&[swell], SIZE, 1.0);
        let hard = height_field(&[dome], SIZE, 1.0);
        // One texel in from the edge.
        assert!(at(&soft, 31, 60) < 0.1, "the swell starts gently: {}", at(&soft, 31, 60));
        assert!(at(&hard, 31, 60) > 1.5, "the dome starts steeply: {}", at(&hard, 31, 60));
        assert_eq!(at(&soft, 60, 60), 6.0, "both reach full height");
        assert_eq!(at(&hard, 60, 60), 6.0);
    }

    #[test]
    fn a_hard_edge_blends_over_a_few_texels() {
        let part = Layer::Solid { outline: square(40.0, 80.0), level: 8.0, lift: 0.0, dome: 0.0 };
        let field = height_field(&[part], SIZE, 1.0);
        assert_eq!(at(&field, 39, 60), 0.0, "outside");
        let first = at(&field, 40, 60);
        assert!(first > 0.0 && first < 8.0, "a step between: {first}");
        assert_eq!(at(&field, 44, 60), 8.0, "inside");
    }

    #[test]
    fn a_groove_lowers_and_a_ridge_raises() {
        let line = |amount| Layer::Line {
            points: vec![Vec2::new(0.0, 60.0), Vec2::new(120.0, 60.0)],
            width: 5.0,
            amount,
        };
        assert!(at(&height_field(&[line(-3.0)], SIZE, 1.0), 60, 60) < -2.5);
        assert!(at(&height_field(&[line(3.0)], SIZE, 1.0), 60, 60) > 2.5);
        assert_eq!(at(&height_field(&[line(3.0)], SIZE, 1.0), 60, 70), 0.0, "past its width");
    }

    #[test]
    fn a_raised_bars_two_sides_tilt_opposite_ways() {
        let bar = Layer::Line {
            points: vec![Vec2::new(60.0, 0.0), Vec2::new(60.0, 120.0)],
            width: 12.0,
            amount: 8.0,
        };
        let map = bake(&[bar], SIZE, 1.0);
        assert!(normal(&map, 54, 60).x < -0.2, "the left side faces left: {}", normal(&map, 54, 60));
        assert!(normal(&map, 66, 60).x > 0.2, "the right side faces right: {}", normal(&map, 66, 60));
        assert!(normal(&map, 100, 60).length() < 1e-5, "flat beyond it");
    }

    #[test]
    fn green_points_up_in_the_file() {
        let bar = Layer::Line {
            points: vec![Vec2::new(0.0, 60.0), Vec2::new(120.0, 60.0)],
            width: 12.0,
            amount: 8.0,
        };
        let rgb = to_rgb(&bake(&[bar], SIZE, 1.0));
        let green = |x: u32, y: u32| rgb[((y * SIZE.0 + x) * 3 + 1) as usize];
        assert!(green(60, 54) > 150, "the upper slope faces up: {}", green(60, 54));
        assert!(green(60, 66) < 105, "the lower slope faces down: {}", green(60, 66));
        assert_eq!(green(60, 20), 128, "flat is the middle");
    }

    #[test]
    fn a_file_round_trip_keeps_the_normals_to_8_bit_rounding() {
        let layers = [
            Layer::Over { outline: square(20.0, 70.0), lift: 6.0, dome: 12.0 },
            Layer::Line {
                points: vec![Vec2::new(30.0, 100.0), Vec2::new(100.0, 30.0)],
                width: 7.0,
                amount: -4.0,
            },
        ];
        let map = bake(&layers, SIZE, 0.5);
        let path = std::env::temp_dir().join(format!("lit_vectors_round_trip_{}.png", std::process::id()));
        let path = path.to_str().unwrap();
        save(&map, path).unwrap();
        let loaded = load(path, SIZE, 0.5);
        std::fs::remove_file(path).unwrap();
        let loaded = loaded.unwrap();
        assert_eq!((loaded.size, loaded.origin, loaded.texel), (map.size, map.origin, map.texel));
        let one_step = 2.0 / 255.0 + 1e-4;
        for (a, b) in map.texels.iter().zip(&loaded.texels) {
            assert!((a[0] - b[0]).abs() <= one_step && (a[1] - b[1]).abs() <= one_step, "{a:?} {b:?}");
            assert_eq!(b[2], a[2], "no height in either");
        }
    }

    #[test]
    fn a_bad_file_is_refused_with_a_reason() {
        let map = bake(&[], (8, 8), 1.0);
        let path = std::env::temp_dir().join(format!("lit_vectors_wrong_size_{}.png", std::process::id()));
        let path = path.to_str().unwrap();
        save(&map, path).unwrap();
        let wrong = load(path, (16, 16), 1.0);
        std::fs::remove_file(path).unwrap();
        let wrong = wrong.unwrap_err();
        assert!(wrong.contains("8x8") && wrong.contains("16x16"), "{wrong}");

        let missing = load("/nonexistent/map.png", (8, 8), 1.0).unwrap_err();
        assert!(missing.contains("/nonexistent/map.png"), "{missing}");
    }
}
