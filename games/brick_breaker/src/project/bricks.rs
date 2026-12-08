//! The bricks' looks: one composition per [`Kind`], each a material that
//! shows off a different part of the lighting, in one style (old Irish meets
//! future tech).
//!
//! - **Glass**: thick reeded glass that bends the backdrop behind it.
//! - **Stone**: matte, with a chiselled bevel and a carved S-scroll.
//! - **Bronze**: glossy and hammered, dents placed by a seed.
//! - **Tech**: a dark glossy panel inscribed in ogham (the old Irish
//!   script) with a self-lit inlay, carrying a small light of its own,
//!   which goes out with it.
//!
//! Each has hidden cracks (`crack 1`, `crack 2`) for the hits it survives,
//! which the game shows.

use super::*;
use backstage_core::shape::{ellipse_path, rect_path};

/// What the tech bricks are inscribed with: Irish for "light".
pub const INSCRIPTION: &str = "SOLAS";
/// Places the bronze's hammer dents.
pub const DENT_SEED: u64 = 0x6f72_6461;
/// How many dents a bronze brick has.
pub const DENTS: usize = 14;

const INLAY: u32 = 0x5ee6e0;

/// An ogham letter's family (aicme): where its strokes go on the stem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Aicme {
    /// B L F S N: strokes on one side (below a level stem).
    Below,
    /// H D T C Q: strokes on the other side (above).
    Above,
    /// M G Ng Z R: long strokes slanting across.
    Across,
    /// A O U E I: short notches across.
    Vowel,
}

/// The ogham letter for `c`: its family, and how many strokes.
pub fn ogham_letter(c: char) -> Option<(Aicme, u32)> {
    let families =
        [(Aicme::Below, "BLFSN"), (Aicme::Above, "HDTCQ"), (Aicme::Across, "MGXZR"), (Aicme::Vowel, "AOUEI")];
    let c = c.to_ascii_uppercase();
    for (aicme, letters) in families {
        if let Some(n) = letters.find(c) {
            return Some((aicme, n as u32 + 1));
        }
    }
    None
}

/// How far apart a letter's strokes are, and the space between letters.
const PITCH: f32 = 2.4;
const SPACE: f32 = 4.0;
/// How long a stroke is off the stem.
const STROKE: f32 = 5.0;

/// `word` in ogham on a level stem along y = 0, centred on x = 0: the
/// stem, then each stroke, as line segments. Letters ogham lacks are left
/// out.
pub fn ogham(word: &str) -> Vec<(Vec2, Vec2)> {
    let letters: Vec<(Aicme, u32)> = word.chars().filter_map(ogham_letter).collect();
    let strokes: u32 = letters.iter().map(|&(_, n)| n).sum();
    let width = (strokes - letters.len() as u32) as f32 * PITCH + (letters.len() as f32 - 1.0) * SPACE;
    let mut x = -width / 2.0;
    let mut segments = vec![(Vec2::new(x - 3.0, 0.0), Vec2::new(-x + 3.0, 0.0))];
    for (aicme, n) in letters {
        for _ in 0..n {
            let (a, b) = match aicme {
                Aicme::Below => (Vec2::new(x, 0.0), Vec2::new(x, STROKE)),
                Aicme::Above => (Vec2::new(x, -STROKE), Vec2::new(x, 0.0)),
                Aicme::Across => (Vec2::new(x - 1.5, STROKE * 0.8), Vec2::new(x + 1.5, -STROKE * 0.8)),
                Aicme::Vowel => (Vec2::new(x, -STROKE * 0.4), Vec2::new(x, STROKE * 0.4)),
            };
            segments.push((a, b));
            x += PITCH;
        }
        x += SPACE - PITCH;
    }
    segments
}

/// The bronze's hammer dents, `(centre, radius)`: placed by `seed` inside
/// the brick, none overlapping another.
pub fn dents(seed: u64) -> Vec<(Vec2, f32)> {
    let (w, h) = (BRICK_W / 2.0 - 4.0, BRICK_H / 2.0 - 3.5);
    let mut state = seed;
    let mut unit = || (splitmix(&mut state) >> 11) as f32 / (1u64 << 53) as f32;
    let mut placed: Vec<(Vec2, f32)> = Vec::new();
    for _ in 0..400 {
        if placed.len() == DENTS {
            break;
        }
        let r = 1.4 + unit() * 1.1;
        let at = Vec2::new((unit() * 2.0 - 1.0) * (w - r), (unit() * 2.0 - 1.0) * (h - r));
        if placed.iter().all(|&(c, s)| (c - at).length() > r + s + 0.5) {
            placed.push((at, r));
        }
    }
    placed
}

/// Two linked spirals, an S-scroll, as a carved line's points.
pub fn scroll() -> Vec<Vec2> {
    let turns = 1.6;
    let end = -std::f32::consts::FRAC_PI_2;
    let start = end - turns * std::f32::consts::TAU;
    let centre = Vec2::new(-11.0, 0.0);
    let radius = 5.0;
    let steps = 32;
    // The first spiral from its middle out to its top; the second is the
    // first turned half a turn about the brick's middle, walked back in.
    let first: Vec<Vec2> = (0..=steps)
        .map(|n| {
            let u = n as f32 / steps as f32;
            let angle = start + (end - start) * u;
            centre + Vec2::new(angle.cos(), angle.sin()) * radius * u
        })
        .collect();
    let mut points = first.clone();
    points.extend(first.iter().rev().map(|&p| -p));
    points
}

/// The brick's outline, matte and dark, over whatever its body is.
fn outline_path() -> StyledPath {
    let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
    StyledPath::new(rect_path(Vec2::new(-w, -h), Vec2::new(BRICK_W, BRICK_H)), None, outline(INK, 1.5))
}

/// A brick of `kind`: its body, its marks, and hidden cracks.
pub fn brick(kind: Kind) -> Composition {
    let comp = kind.comp();
    let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
    let rect = rect_path(Vec2::new(-w, -h), Vec2::new(BRICK_W, BRICK_H));
    let (name, fill, material) = match kind {
        Kind::Glass => ("Glass brick", 0xe4f2f8, GLASS_MATERIAL),
        Kind::Stone => ("Stone brick", 0x9a958c, STONE_MATERIAL),
        Kind::Bronze => ("Bronze brick", 0xb07c38, BRONZE_MATERIAL),
        Kind::Tech => ("Tech brick", 0x262a36, PANEL_MATERIAL),
    };
    let mut body = Shape::single(rect.clone(), solid(fill), None);
    body.paths[0].material = Some(material);
    let mut nodes = Vec::new();
    match kind {
        Kind::Glass => {
            // Thick bathroom glass: a pillow, with reeds down it.
            body.relief.push(ReliefLayer::Soft { path: rect.clone(), lift: 6.0, width: 6.0 });
            let mut x = -w + 4.0;
            while x < w - 2.0 {
                body.relief.push(ReliefLayer::Line {
                    points: vec![Vec2::new(x, -h), Vec2::new(x, h)],
                    width: 3.0,
                    amount: 1.2,
                });
                x += 6.0;
            }
        }
        Kind::Stone => {
            // A chiselled bevel, and a scroll carved into the face.
            body.relief.push(ReliefLayer::Soft { path: rect.clone(), lift: 4.0, width: 2.5 });
            let points = scroll();
            body.relief.push(ReliefLayer::Line { points: points.clone(), width: 1.2, amount: -2.0 });
            let mut path = vec![PathCmd::MoveTo(points[0])];
            path.extend(points[1..].iter().map(|&p| PathCmd::LineTo(p)));
            body.paths.push(StyledPath::new(path, None, outline(0x6f6a62, 1.1)));
        }
        Kind::Bronze => {
            // A soft pillow, hammered.
            body.relief.push(ReliefLayer::Soft { path: rect.clone(), lift: 4.0, width: 5.0 });
            for (at, r) in dents(DENT_SEED) {
                body.relief.push(ReliefLayer::Over {
                    path: ellipse_path(at, Vec2::splat(r)),
                    lift: -1.4,
                    dome: r,
                });
            }
        }
        Kind::Tech => {
            // A bevelled panel, inscribed: grooves, filled with a self-lit
            // inlay, and a small light of its own.
            body.relief.push(ReliefLayer::Soft { path: rect.clone(), lift: 3.0, width: 2.5 });
            let mut path = Vec::new();
            for (a, b) in ogham(INSCRIPTION) {
                body.relief.push(ReliefLayer::Line { points: vec![a, b], width: 1.2, amount: -1.5 });
                path.push(PathCmd::MoveTo(a));
                path.push(PathCmd::LineTo(b));
            }
            let mut stroke = Stroke::solid(rgb(INLAY), 1.1);
            stroke.cap = backstage_core::LineCap::Butt;
            let inlay = Shape {
                paths: vec![StyledPath::new(path, None, Some(stroke)).with_material(INLAY_MATERIAL)],
                relief: Vec::new(),
            };
            nodes.push((node(comp, 2), Node::new("inlay", NodeKind::Shape(inlay))));
            let light = Light::new(rgb(INLAY), 0.9, 34.0, 12.0);
            nodes.push((node(comp, 3), Node::new("light", NodeKind::Light(light))));
        }
    }
    body.paths.push(outline_path());
    nodes.insert(0, (node(comp, 1), Node::new("body", NodeKind::Shape(body))));
    // Zigzags in from the top edge, the second from the bottom.
    let cracks = [
        [(-6.0, -h), (-2.0, -3.0), (-7.0, 1.0), (-3.0, 5.0)],
        [(9.0, h), (12.0, 2.0), (7.0, -1.0), (11.0, -5.0)],
    ];
    for n in 1..kind.hits() {
        let points = cracks[n as usize - 1];
        let mut path = vec![PathCmd::MoveTo(Vec2::new(points[0].0, points[0].1))];
        path.extend(points[1..].iter().map(|&(x, y)| PathCmd::LineTo(Vec2::new(x, y))));
        let crack = Shape::single(path, None, outline(INK, 1.5));
        let rest = Props { visible: false, ..Props::default() };
        nodes.push((
            node(comp, 10 + u64::from(n)),
            Node::new(format!("crack {n}"), NodeKind::Shape(crack)).with_rest(rest),
        ));
    }
    let children = nodes.iter().map(|(id, _)| *id).collect();
    composition(comp, name, nodes, children)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ogham_letters_belong_to_their_families() {
        assert_eq!(ogham_letter('b'), Some((Aicme::Below, 1)));
        assert_eq!(ogham_letter('S'), Some((Aicme::Below, 4)));
        assert_eq!(ogham_letter('T'), Some((Aicme::Above, 3)));
        assert_eq!(ogham_letter('R'), Some((Aicme::Across, 5)));
        assert_eq!(ogham_letter('O'), Some((Aicme::Vowel, 2)));
        assert_eq!(ogham_letter('I'), Some((Aicme::Vowel, 5)));
        assert_eq!(ogham_letter('K'), None, "ogham has no K");
    }

    #[test]
    fn solas_is_a_stem_and_thirteen_strokes_inside_the_brick() {
        let segments = ogham("SOLAS");
        assert_eq!(segments.len(), 1 + 4 + 2 + 2 + 1 + 4);
        let (stem, strokes) = (segments[0], &segments[1..]);
        assert_eq!((stem.0.y, stem.1.y), (0.0, 0.0), "a level stem");
        // S: four strokes below; O: two notches across; L: two below.
        assert!(strokes[..4].iter().all(|(a, b)| a.y == 0.0 && b.y > 0.0));
        assert!(strokes[4..6].iter().all(|(a, b)| a.y < 0.0 && b.y > 0.0));
        assert!(strokes[6..8].iter().all(|(a, b)| a.y == 0.0 && b.y > 0.0));
        let xs: Vec<f32> = strokes.iter().map(|(a, _)| a.x).collect();
        assert!(xs.windows(2).all(|w| w[1] > w[0]), "left to right: {xs:?}");
        for (a, b) in segments {
            for p in [a, b] {
                assert!(p.x.abs() < BRICK_W / 2.0 - 2.0 && p.y.abs() < BRICK_H / 2.0 - 2.0, "{p}");
            }
        }
    }

    #[test]
    fn the_dents_are_seeded_inside_and_apart() {
        let placed = dents(DENT_SEED);
        assert_eq!(placed, dents(DENT_SEED));
        assert_ne!(placed, dents(DENT_SEED + 1));
        assert_eq!(placed.len(), DENTS);
        for (n, &(at, r)) in placed.iter().enumerate() {
            assert!(at.x.abs() + r < BRICK_W / 2.0 && at.y.abs() + r < BRICK_H / 2.0, "{at} {r}");
            for &(other, s) in &placed[..n] {
                assert!((other - at).length() > r + s, "{at} overlaps {other}");
            }
        }
    }

    #[test]
    fn the_scroll_is_an_s_inside_the_brick() {
        let points = scroll();
        assert_eq!(points[0], Vec2::new(-11.0, 0.0), "from the first spiral's middle");
        assert_eq!(*points.last().unwrap(), Vec2::new(11.0, 0.0), "to the second's");
        for p in points {
            assert!(p.x.abs() < BRICK_W / 2.0 - 2.0 && p.y.abs() < BRICK_H / 2.0 - 2.0, "{p}");
        }
    }

    #[test]
    fn each_kind_has_its_material_and_relief_and_tech_carries_a_light() {
        for kind in [Kind::Glass, Kind::Stone, Kind::Bronze, Kind::Tech] {
            let c = brick(kind);
            let body = &c.nodes[&c.node_named("body").unwrap()];
            let NodeKind::Shape(shape) = &body.kind else { panic!("{kind:?}") };
            assert!(shape.paths[0].material.is_some(), "{kind:?}");
            assert!(!shape.relief.is_empty(), "{kind:?}");
            let lights = c.nodes.values().filter(|n| matches!(n.kind, NodeKind::Light(_))).count();
            assert_eq!(lights, usize::from(kind == Kind::Tech), "{kind:?}");
        }
    }
}
