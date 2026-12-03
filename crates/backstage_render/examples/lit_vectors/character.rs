//! The second round's scene: an original hooded wanderer in front of a brick
//! wall, with a normal map made to match. Each part is declared once, with its
//! colour and its relief together, so that the two can't drift apart.

use crate::art::{ArtShape, Item};
use crate::height::{self, Relief};
use crate::normal_map::{self, Layer, outline};
use backstage_core::{Color, GradientStop, Paint, PathCmd, Shape, Stroke, StyledPath};
use glam::{Affine2, Vec2};

pub const STAGE: (f32, f32) = (640.0, 800.0);
/// Stage units per normal map texel.
pub const TEXEL: f32 = 0.5;
/// How wide the silhouette-only comparison's domes are, unless changed.
pub const SILHOUETTE_BEVEL: f32 = 14.0;

const INK: u32 = 0x0c0a0a;
const INK_WIDTH: f32 = 1.5;

type P = (f32, f32);

fn v((x, y): P) -> Vec2 {
    Vec2::new(x, y)
}

fn color(hex: u32) -> Color {
    Color::rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

fn solid(hex: u32) -> Paint {
    Paint::Solid(color(hex))
}

fn clear(hex: u32, alpha: u8) -> Paint {
    let c = color(hex).to_rgba8();
    Paint::Solid(Color::rgba8(c[0], c[1], c[2], alpha))
}

/// A two-colour linear gradient from `a` to `b`.
fn fade(a: P, b: P, from: u32, to: u32) -> Paint {
    Paint::LinearGradient {
        start: v(a),
        end: v(b),
        stops: vec![
            GradientStop { offset: 0.0, color: color(from) },
            GradientStop { offset: 1.0, color: color(to) },
        ],
    }
}

/// A closed curve through `points` (Catmull-Rom).
fn smooth(points: &[P]) -> Vec<PathCmd> {
    let n = points.len();
    let at = |i: usize| v(points[i % n]);
    let mut path = vec![PathCmd::MoveTo(at(0))];
    for i in 0..n {
        let (p0, p1, p2, p3) = (at(i + n - 1), at(i), at(i + 1), at(i + 2));
        path.push(PathCmd::CubicTo(p1 + (p2 - p0) / 6.0, p2 - (p3 - p1) / 6.0, p2));
    }
    path.push(PathCmd::Close);
    path
}

/// A closed polygon: hard corners, for metal and cut leather.
fn poly(points: &[P]) -> Vec<PathCmd> {
    let mut path = vec![PathCmd::MoveTo(v(points[0]))];
    path.extend(points[1..].iter().map(|&p| PathCmd::LineTo(v(p))));
    path.push(PathCmd::Close);
    path
}

fn oval(center: P, radii: P) -> Vec<PathCmd> {
    backstage_core::shape::ellipse_path(v(center), v(radii))
}

/// An open curve through `points`, as a line of points, for grooves and ink.
fn curve(points: &[P]) -> Vec<Vec2> {
    let n = points.len() as i64;
    let at = |i: i64| v(points[i.clamp(0, n - 1) as usize]);
    let mut line = vec![at(0)];
    for i in 0..n - 1 {
        let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
        let (c1, c2) = (p1 + (p2 - p0) / 6.0, p2 - (p3 - p1) / 6.0);
        for step in 1..=8 {
            let t = step as f32 / 8.0;
            let u = 1.0 - t;
            line.push(p1 * u * u * u + c1 * 3.0 * u * u * t + c2 * 3.0 * u * t * t + p2 * t * t * t);
        }
    }
    line
}

/// The other side of the figure.
fn mirror(points: &[P]) -> Vec<P> {
    points.iter().map(|&(x, y)| (640.0 - x, y)).collect()
}

/// How a part stands in the height field.
#[derive(Clone, Copy)]
enum H {
    /// Colour only.
    Flat,
    /// Covers what's beneath: level, lift, dome.
    Solid(f32, f32, f32),
    /// Lies on what's beneath: lift, dome.
    Over(f32, f32),
    /// A soft swell over what's beneath, with no rim: lift, width.
    Soft(f32, f32),
}

/// A little deterministic noise, so that every run bakes the same map.
struct Noise(u32);

impl Noise {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.0 >> 8) as f32 / (1u32 << 24) as f32
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next()
    }
}

/// The scene being built: art and height layers, side by side.
#[derive(Default)]
struct Art {
    paths: Vec<StyledPath>,
    layers: Vec<Layer>,
}

impl Art {
    /// A coloured part, with its relief.
    fn part(&mut self, path: Vec<PathCmd>, paint: Paint, ink: f32, height: H) {
        let stroke = (ink > 0.0).then(|| Stroke::solid(color(INK), ink));
        self.relief(&path, height);
        self.paths.push(StyledPath::new(path, Some(paint), stroke));
    }

    /// Relief with no colour of its own: form the art only implies.
    fn relief(&mut self, path: &[PathCmd], height: H) {
        match height {
            H::Flat => {}
            H::Solid(level, lift, dome) => {
                self.layers.push(Layer::Solid { outline: outline(path), level, lift, dome })
            }
            H::Over(lift, dome) => self.layers.push(Layer::Over { outline: outline(path), lift, dome }),
            H::Soft(lift, width) => self.layers.push(Layer::Soft { outline: outline(path), lift, width }),
        }
    }

    /// A height-only line through `points`: a fold if `amount` is positive, a
    /// crease if it's negative.
    fn fold(&mut self, points: &[P], width: f32, amount: f32) {
        self.layers.push(Layer::Line { points: curve(points), width, amount });
    }

    /// An inked line through `points`.
    fn ink(&mut self, points: &[P], width: f32) {
        let line = curve(points);
        let mut path = vec![PathCmd::MoveTo(line[0])];
        path.extend(line[1..].iter().map(|&p| PathCmd::LineTo(p)));
        self.paths.push(StyledPath::new(path, None, Some(Stroke::solid(color(INK), width))));
    }

    /// An inked crease: the line and the groove it draws.
    fn crease(&mut self, points: &[P], ink: f32, width: f32, depth: f32) {
        self.ink(points, ink);
        self.fold(points, width, -depth);
    }

    /// A band from `a` to `b`, `half` either side, lying on what's beneath.
    fn strap(&mut self, a: P, b: P, half: f32, hex: u32, lift: f32) {
        let side = (v(b) - v(a)).normalize().perp() * half;
        let corner = |p: P, s: Vec2| ((v(p) + s).x, (v(p) + s).y);
        let points = [corner(a, side), corner(b, side), corner(b, -side), corner(a, -side)];
        self.part(poly(&points), fade(a, b, hex, darker(hex)), 1.2, H::Over(lift, 1.5));
        // Stitching just inside each edge.
        let stitch = side * 0.62;
        for s in [stitch, -stitch] {
            self.fold(&[corner(a, s), corner(b, s)], 0.8, -0.5);
        }
    }

    fn rivet(&mut self, at: P, radius: f32) {
        self.part(oval(at, (radius, radius)), solid(0xa98a4c), 0.8, H::Over(radius * 0.9, radius));
    }

    /// A square buckle, centred at `at`, on a strap.
    fn buckle(&mut self, at: P, half: P) {
        let (x, y) = at;
        let (w, h) = half;
        self.part(
            poly(&[(x - w, y - h), (x + w, y - h), (x + w, y + h), (x - w, y + h)]),
            fade((x - w, y - h), (x + w, y + h), 0xc7a968, 0x77603a),
            1.0,
            H::Over(2.5, 1.2),
        );
        let (iw, ih) = (w * 0.52, h * 0.5);
        self.part(
            poly(&[(x - iw, y - ih), (x + iw, y - ih), (x + iw, y + ih), (x - iw, y + ih)]),
            solid(0x221a16),
            0.6,
            H::Over(-2.5, 0.8),
        );
    }
}

fn darker(hex: u32) -> u32 {
    let scale = |c: u32| c * 3 / 5;
    (scale((hex >> 16) & 255) << 16) | (scale((hex >> 8) & 255) << 8) | scale(hex & 255)
}

/// One worn block, within four corners.
fn block(art: &mut Art, noise: &mut Noise, corners: [P; 4], light: u32, dark: u32) {
    let [a, b, c, d] = corners.map(v);
    let round = 5.0;
    let along = |from: Vec2, to: Vec2, t: f32| from + (to - from).normalize() * t;
    let mut wobble = |p: Vec2| (p.x + noise.range(-1.4, 1.4), p.y + noise.range(-1.4, 1.4));
    let points = [
        wobble(along(a, b, round)),
        wobble((a + b) / 2.0),
        wobble(along(b, a, round)),
        wobble(along(b, c, round)),
        wobble((b + c) / 2.0),
        wobble(along(c, b, round)),
        wobble(along(c, d, round)),
        wobble((c + d) / 2.0),
        wobble(along(d, c, round)),
        wobble(along(d, a, round)),
        wobble((d + a) / 2.0),
        wobble(along(a, d, round)),
    ];
    let shade = noise.range(0.0, 1.0);
    let mix = |x: u32, y: u32| {
        let lerp = |s: u32| {
            let (p, q) = (((x >> s) & 255) as f32, ((y >> s) & 255) as f32);
            ((p + (q - p) * shade) as u32) << s
        };
        lerp(16) | lerp(8) | lerp(0)
    };
    let tone = mix(light, dark);
    let paint = fade((a.x, a.y), (d.x, d.y), tone, darker(tone));
    art.part(smooth(&points), paint, 1.0, H::Solid(0.0, 5.5, 5.5));

    // Hewn faces: broad swells and dents the colour art doesn't show.
    let (width, depth) = ((b - a).length(), (d - a).length());
    let inside = |noise: &mut Noise| {
        let (s, t) = (noise.range(0.15, 0.85), noise.range(0.2, 0.8));
        let p = a + (b - a) * s + (d - a) * t;
        (p.x, p.y)
    };
    for _ in 0..3 {
        let at = inside(noise);
        let radii = (noise.range(0.12, 0.24) * width, noise.range(0.2, 0.34) * depth);
        let lift = noise.range(-1.6, 1.6);
        art.relief(&oval(at, radii), H::Soft(lift, radii.1));
    }
    // Pits.
    for _ in 0..2 {
        let at = inside(noise);
        let r = noise.range(2.0, 4.5);
        art.relief(&oval(at, (r, r * 0.8)), H::Soft(-1.8, r * 0.8));
    }
    // A crack, sometimes.
    if noise.next() < 0.38 {
        let start = (a + (b - a) * noise.range(0.15, 0.85)).to_array();
        let drop = (d - a) * noise.range(0.3, 0.9);
        let bend = noise.range(-14.0, 14.0);
        let points = [
            (start[0], start[1] + 2.0),
            (start[0] + bend * 0.5 + drop.x * 0.4, start[1] + drop.y * 0.4),
            (start[0] + bend + drop.x, start[1] + drop.y),
        ];
        art.crease(&points, 0.8, 1.8, 2.0);
    }
}

fn wall(art: &mut Art, noise: &mut Noise) {
    let base = poly(&[(0.0, 0.0), (640.0, 0.0), (640.0, 800.0), (0.0, 800.0)]);
    art.part(base, solid(0x0f1213), 0.0, H::Flat);
    let (row_height, brick) = (52.0, 106.0);
    for row in 0..12 {
        let y = row as f32 * row_height - 8.0;
        let offset = if row % 2 == 0 { -22.0 } else { -74.0 };
        for col in 0..8 {
            let x = offset + col as f32 * brick;
            let wide = brick - 4.0 + noise.range(-3.0, 0.0);
            let corners =
                [(x, y), (x + wide, y), (x + wide, y + row_height - 4.0), (x, y + row_height - 4.0)];
            block(art, noise, corners, 0x505a58, 0x363e3e);
        }
    }
    // Moss, low on the wall and in the joints.
    for _ in 0..30 {
        let row = (noise.range(7.5, 11.99) as i32) as f32;
        let at = (noise.range(0.0, 640.0), row * 52.0 - 10.0 + noise.range(-3.0, 3.0));
        let (rx, ry) = (noise.range(6.0, 20.0), noise.range(2.0, 5.0));
        let blob = [
            (at.0 - rx, at.1),
            (at.0 - rx * 0.4, at.1 - ry),
            (at.0 + rx * 0.5, at.1 - ry * 0.7),
            (at.0 + rx, at.1 + ry * 0.2),
            (at.0, at.1 + ry),
        ];
        art.part(smooth(&blob), clear(0x48632f, 120), 0.0, H::Over(0.8, 2.0));
    }
}

fn floor(art: &mut Art, noise: &mut Noise) {
    // Flagstones, widening towards the viewer.
    let spread = |x: f32, y: f32| 320.0 + (x - 320.0) * (0.86 + (y - 620.0) / 180.0 * 0.5);
    let rows = [(620.0, 672.0), (676.0, 732.0), (736.0, 806.0)];
    for (i, &(top, bottom)) in rows.iter().enumerate() {
        let (offset, wide) = (-80.0 - i as f32 * 58.0, 158.0);
        for col in 0..7 {
            let (x0, x1) = (offset + col as f32 * wide, offset + (col + 1) as f32 * wide - 5.0);
            let corners = [
                (spread(x0, top), top),
                (spread(x1, top), top),
                (spread(x1, bottom), bottom),
                (spread(x0, bottom), bottom),
            ];
            block(art, noise, corners, 0x4a4f4c, 0x323634);
        }
    }
}

fn cloak(art: &mut Art) {
    const GREEN: u32 = 0x4a6339;
    const LINING: u32 = 0x1d2618;
    let back = [
        (262.0, 200.0),
        (224.0, 268.0),
        (196.0, 400.0),
        (168.0, 560.0),
        (132.0, 696.0),
        (172.0, 716.0),
        (218.0, 694.0),
        (268.0, 722.0),
        (320.0, 700.0),
        (372.0, 722.0),
        (422.0, 694.0),
        (468.0, 716.0),
        (508.0, 696.0),
        (472.0, 560.0),
        (444.0, 400.0),
        (416.0, 268.0),
        (378.0, 200.0),
    ];
    art.part(
        smooth(&back),
        fade((320.0, 200.0), (320.0, 720.0), LINING, 0x141a10),
        INK_WIDTH,
        H::Solid(4.0, 10.0, 30.0),
    );
    // The outer edges, sweeping round from behind: the lining shows between.
    for side in [false, true] {
        let flip = |points: &[P]| if side { mirror(points) } else { points.to_vec() };
        let edge = flip(&[
            (254.0, 212.0),
            (222.0, 272.0),
            (194.0, 400.0),
            (166.0, 560.0),
            (130.0, 697.0),
            (172.0, 717.0),
            (214.0, 696.0),
            (226.0, 600.0),
            (232.0, 480.0),
            (248.0, 340.0),
        ]);
        art.part(
            smooth(&edge),
            fade((180.0, 240.0), (190.0, 700.0), GREEN, darker(GREEN)),
            INK_WIDTH,
            H::Solid(8.0, 9.0, 16.0),
        );
        // Long folds falling from the shoulder.
        for line in [
            [(240.0, 268.0), (214.0, 420.0), (196.0, 560.0), (172.0, 700.0)],
            [(230.0, 330.0), (216.0, 470.0), (212.0, 590.0), (204.0, 690.0)],
            [(224.0, 300.0), (200.0, 450.0), (178.0, 590.0), (150.0, 690.0)],
        ] {
            let line = flip(&line);
            art.fold(&line, 7.0, 3.6);
            let beside: Vec<P> = line.iter().map(|&(x, y)| (x + 6.0, y)).collect();
            art.fold(&beside, 3.5, -1.8);
        }
        art.ink(&flip(&[(236.0, 280.0), (216.0, 400.0), (200.0, 540.0), (180.0, 660.0)]), 0.9);
    }
}

fn legs(art: &mut Art) {
    const CLOTH: u32 = 0x3a3537;
    const BOOT: u32 = 0x4a3324;
    for side in [false, true] {
        let flip = |points: &[P]| if side { mirror(points) } else { points.to_vec() };
        let at = |p: P| if side { (640.0 - p.0, p.1) } else { p };
        let leg = flip(&[
            (296.0, 368.0),
            (268.0, 402.0),
            (252.0, 472.0),
            (246.0, 540.0),
            (238.0, 600.0),
            (232.0, 644.0),
            (268.0, 648.0),
            (280.0, 600.0),
            (288.0, 546.0),
            (306.0, 472.0),
            (326.0, 404.0),
        ]);
        let paint = fade(at((250.0, 400.0)), at((300.0, 640.0)), CLOTH, darker(CLOTH));
        art.part(smooth(&leg), paint, INK_WIDTH, H::Solid(14.0, 15.0, 22.0));
        // Cloth pulling at the thigh and behind the knee.
        art.crease(&flip(&[(282.0, 420.0), (272.0, 448.0), (262.0, 462.0)]), 0.8, 3.0, 1.5);
        art.crease(&flip(&[(298.0, 452.0), (292.0, 478.0), (280.0, 500.0)]), 0.8, 3.0, 1.5);
        art.fold(&flip(&[(250.0, 590.0), (264.0, 598.0), (276.0, 590.0)]), 4.0, -1.8);
        art.fold(&flip(&[(244.0, 620.0), (258.0, 628.0), (272.0, 618.0)]), 4.0, -1.8);

        // A thigh strap, with a pouch on one side only.
        art.strap(at((256.0, 462.0)), at((307.0, 474.0)), 6.0, 0x5a4332, 2.2);
        art.buckle(at((280.0, 468.0)), (6.0, 7.0));

        // The knee guard: a cup with a rim and a ridge.
        let guard = flip(&[
            (266.0, 506.0),
            (246.0, 520.0),
            (240.0, 548.0),
            (250.0, 576.0),
            (268.0, 584.0),
            (286.0, 572.0),
            (292.0, 544.0),
            (286.0, 518.0),
        ]);
        art.part(
            smooth(&guard),
            fade(at((250.0, 510.0)), at((285.0, 580.0)), 0x5a4332, 0x2e2119),
            INK_WIDTH,
            H::Solid(30.0, 8.0, 16.0),
        );
        art.crease(&flip(&[(246.0, 532.0), (266.0, 526.0), (288.0, 532.0)]), 0.9, 2.0, 1.4);
        art.crease(&flip(&[(246.0, 566.0), (266.0, 572.0), (286.0, 564.0)]), 0.9, 2.0, 1.4);
        art.rivet(at((266.0, 548.0)), 3.2);

        // The boot.
        let boot = flip(&[
            (226.0, 630.0),
            (272.0, 636.0),
            (272.0, 690.0),
            (266.0, 722.0),
            (262.0, 754.0),
            (200.0, 762.0),
            (168.0, 756.0),
            (190.0, 728.0),
            (222.0, 708.0),
            (226.0, 668.0),
        ]);
        let paint = fade(at((230.0, 630.0)), at((215.0, 760.0)), BOOT, darker(BOOT));
        art.part(smooth(&boot), paint, INK_WIDTH, H::Solid(20.0, 12.0, 20.0));
        // The instep's swell, then the toe cap and ankle wrinkles.
        art.relief(&oval(at((226.0, 724.0)), (26.0, 13.0)), H::Soft(3.5, 13.0));
        art.crease(&flip(&[(204.0, 732.0), (222.0, 740.0), (246.0, 736.0)]), 0.9, 2.2, 1.5);
        art.crease(&flip(&[(224.0, 700.0), (246.0, 708.0), (268.0, 700.0)]), 0.8, 2.2, 1.4);
        art.fold(&flip(&[(228.0, 690.0), (248.0, 696.0), (266.0, 690.0)]), 2.2, -1.2);
        // The sole.
        let sole = flip(&[
            (162.0, 758.0),
            (200.0, 763.0),
            (264.0, 756.0),
            (266.0, 768.0),
            (198.0, 773.0),
            (160.0, 768.0),
        ]);
        art.part(poly(&sole), solid(0x1a1412), 1.2, H::Solid(26.0, 3.0, 2.5));
        // The folded cuff.
        let cuff = flip(&[(222.0, 620.0), (276.0, 626.0), (276.0, 648.0), (222.0, 642.0)]);
        art.part(
            poly(&cuff),
            fade(at((225.0, 620.0)), at((270.0, 648.0)), 0x614530, 0x35241a),
            INK_WIDTH,
            H::Over(4.0, 4.0),
        );
        // Boot straps.
        art.strap(at((224.0, 660.0)), at((274.0, 664.0)), 4.5, 0x2c201a, 2.0);
        art.buckle(at((250.0, 662.0)), (5.5, 6.0));
        art.strap(at((226.0, 684.0)), at((272.0, 686.0)), 4.0, 0x2c201a, 2.0);
    }
}

fn torso(art: &mut Art) {
    const LEATHER: u32 = 0x57402f;
    let body = [
        (264.0, 200.0),
        (252.0, 256.0),
        (264.0, 320.0),
        (274.0, 372.0),
        (366.0, 372.0),
        (376.0, 320.0),
        (388.0, 256.0),
        (376.0, 200.0),
        (346.0, 186.0),
        (294.0, 186.0),
    ];
    art.part(
        smooth(&body),
        fade((300.0, 190.0), (340.0, 372.0), LEATHER, darker(LEATHER)),
        INK_WIDTH,
        H::Solid(16.0, 18.0, 38.0),
    );

    // The chest plates, either side of a laced seam.
    for side in [false, true] {
        let flip = |points: &[P]| if side { mirror(points) } else { points.to_vec() };
        let plate = flip(&[
            (274.0, 216.0),
            (262.0, 250.0),
            (276.0, 288.0),
            (314.0, 282.0),
            (316.0, 226.0),
            (298.0, 208.0),
        ]);
        art.part(
            smooth(&plate),
            fade((275.0, 215.0), (310.0, 285.0), 0x65492f, 0x3c2b1f),
            1.1,
            H::Over(4.5, 13.0),
        );
    }
    art.crease(&[(320.0, 200.0), (320.0, 290.0), (320.0, 372.0)], 1.1, 3.2, 3.0);
    for i in 0..5 {
        let y = 214.0 + i as f32 * 16.0;
        art.ink(&[(315.0, y), (325.0, y + 6.0)], 1.0);
        art.fold(&[(315.0, y), (325.0, y + 6.0)], 1.6, 1.2);
    }
    // The waist: stitched bands.
    for (y, curve_by) in [(304.0, 5.0), (322.0, 4.0), (340.0, 3.0)] {
        art.crease(&[(264.0, y), (320.0, y + curve_by), (376.0, y)], 0.9, 2.4, 2.0);
    }

    // The skirt below the belt, cut in tabs over the thighs.
    let tabs = [
        (266.0, 372.0),
        (250.0, 438.0),
        (290.0, 446.0),
        (304.0, 412.0),
        (320.0, 408.0),
        (336.0, 412.0),
        (350.0, 446.0),
        (390.0, 438.0),
        (374.0, 372.0),
    ];
    art.part(
        poly(&tabs),
        fade((270.0, 372.0), (340.0, 446.0), 0x4d3829, 0x2a1f18),
        INK_WIDTH,
        H::Solid(30.0, 5.0, 8.0),
    );
    art.crease(&[(296.0, 378.0), (288.0, 420.0)], 0.8, 2.0, 1.5);
    art.crease(&[(344.0, 378.0), (352.0, 420.0)], 0.8, 2.0, 1.5);

    // Crossed straps, each lying on the chest, with rivets.
    art.strap((372.0, 206.0), (272.0, 346.0), 8.0, 0x38281e, 3.2);
    art.strap((268.0, 206.0), (368.0, 346.0), 8.0, 0x38281e, 3.2);
    for t in [0.12, 0.3, 0.72, 0.9] {
        let (a, b) = (v((268.0, 206.0)), v((368.0, 346.0)));
        let p = a + (b - a) * t;
        art.rivet((p.x, p.y), 2.2);
        art.rivet((640.0 - p.x, p.y), 2.2);
    }

    // The belts, and what hangs from them.
    art.strap((264.0, 364.0), (376.0, 364.0), 11.0, 0x2e211a, 4.0);
    art.buckle((320.0, 364.0), (15.0, 13.0));
    art.strap((262.0, 380.0), (378.0, 402.0), 6.5, 0x3a2a20, 3.0);
    art.rivet((284.0, 364.0), 2.4);
    art.rivet((356.0, 364.0), 2.4);
    let pouch =
        [(272.0, 372.0), (266.0, 412.0), (272.0, 424.0), (304.0, 424.0), (308.0, 410.0), (304.0, 372.0)];
    art.part(
        smooth(&pouch),
        fade((270.0, 372.0), (305.0, 424.0), 0x5a4332, 0x2e2119),
        INK_WIDTH,
        H::Over(8.0, 8.0),
    );
    let flap = [(270.0, 370.0), (306.0, 370.0), (308.0, 392.0), (288.0, 400.0), (268.0, 392.0)];
    art.part(smooth(&flap), fade((270.0, 370.0), (305.0, 398.0), 0x614834, 0x38291f), 1.1, H::Over(2.6, 3.0));
    art.rivet((288.0, 390.0), 2.4);
}

fn arms(art: &mut Art) {
    const SLEEVE: u32 = 0x4c382a;
    const GLOVE: u32 = 0x2a211d;
    for side in [false, true] {
        let flip = |points: &[P]| if side { mirror(points) } else { points.to_vec() };
        let at = |p: P| if side { (640.0 - p.0, p.1) } else { p };
        let upper = flip(&[
            (256.0, 202.0),
            (224.0, 250.0),
            (204.0, 312.0),
            (228.0, 330.0),
            (254.0, 282.0),
            (280.0, 232.0),
        ]);
        art.part(
            smooth(&upper),
            fade(at((225.0, 210.0)), at((240.0, 330.0)), SLEEVE, darker(SLEEVE)),
            INK_WIDTH,
            H::Solid(24.0, 14.0, 20.0),
        );
        art.crease(&flip(&[(222.0, 276.0), (236.0, 286.0), (250.0, 280.0)]), 0.8, 2.6, 1.6);
        art.crease(&flip(&[(212.0, 302.0), (224.0, 312.0), (236.0, 308.0)]), 0.8, 2.6, 1.6);
        let fore = flip(&[
            (206.0, 304.0),
            (190.0, 348.0),
            (176.0, 408.0),
            (208.0, 418.0),
            (228.0, 366.0),
            (236.0, 324.0),
        ]);
        art.part(
            smooth(&fore),
            fade(at((200.0, 305.0)), at((195.0, 415.0)), SLEEVE, darker(SLEEVE)),
            INK_WIDTH,
            H::Solid(30.0, 13.0, 18.0),
        );

        // The bracer: a hard cuff, buckled twice.
        let bracer = flip(&[(192.0, 340.0), (234.0, 350.0), (214.0, 408.0), (178.0, 400.0)]);
        art.part(
            poly(&bracer),
            fade(at((192.0, 340.0)), at((214.0, 408.0)), 0x69492f, 0x35251a),
            INK_WIDTH,
            H::Over(5.0, 5.0),
        );
        art.strap(at((188.0, 356.0)), at((230.0, 366.0)), 4.0, 0x241a15, 1.8);
        art.strap(at((182.0, 384.0)), at((220.0, 394.0)), 4.0, 0x241a15, 1.8);
        art.buckle(at((209.0, 361.0)), (5.0, 5.5));
        art.buckle(at((201.0, 389.0)), (5.0, 5.5));

        // The gloved fist, with its knuckles.
        let fist = flip(&[
            (176.0, 402.0),
            (162.0, 428.0),
            (172.0, 456.0),
            (200.0, 458.0),
            (216.0, 430.0),
            (210.0, 406.0),
        ]);
        art.part(
            smooth(&fist),
            fade(at((175.0, 405.0)), at((205.0, 458.0)), GLOVE, darker(GLOVE)),
            INK_WIDTH,
            H::Solid(36.0, 9.0, 12.0),
        );
        for i in 0..3 {
            let x = 172.0 + i as f32 * 11.0;
            art.crease(&flip(&[(x, 436.0), (x + 2.0, 452.0)]), 0.8, 1.8, 1.8);
        }
        art.crease(&flip(&[(168.0, 434.0), (190.0, 438.0), (212.0, 430.0)]), 0.8, 2.0, 1.4);
        art.relief(&oval(at((172.0, 430.0)), (7.0, 6.0)), H::Over(2.0, 6.0));
    }

    // The pauldrons: layered plates over each shoulder.
    for side in [false, true] {
        let flip = |points: &[P]| if side { mirror(points) } else { points.to_vec() };
        let at = |p: P| if side { (640.0 - p.0, p.1) } else { p };
        let lower = flip(&[(226.0, 232.0), (212.0, 262.0), (238.0, 274.0), (266.0, 252.0), (256.0, 228.0)]);
        art.part(
            smooth(&lower),
            fade(at((215.0, 232.0)), at((260.0, 272.0)), 0x4a3528, 0x281c15),
            INK_WIDTH,
            H::Solid(38.0, 5.0, 10.0),
        );
        let top = flip(&[
            (250.0, 186.0),
            (222.0, 208.0),
            (216.0, 246.0),
            (246.0, 258.0),
            (280.0, 232.0),
            (284.0, 196.0),
        ]);
        art.part(
            smooth(&top),
            fade(at((225.0, 190.0)), at((275.0, 255.0)), 0x69492f, 0x35251a),
            INK_WIDTH,
            H::Solid(42.0, 9.0, 20.0),
        );
        art.crease(&flip(&[(226.0, 232.0), (246.0, 240.0), (274.0, 224.0)]), 0.9, 2.2, 1.6);
        art.rivet(at((238.0, 214.0)), 2.8);
        art.rivet(at((262.0, 204.0)), 2.8);
    }
}

/// The short blade in the left fist, pointing down and out.
fn blade(art: &mut Art) {
    art.part(
        poly(&[(174.0, 454.0), (88.0, 650.0), (198.0, 470.0)]),
        fade((170.0, 460.0), (100.0, 640.0), 0xd6dce0, 0x8b949c),
        INK_WIDTH,
        H::Solid(40.0, 6.0, 9.0),
    );
    art.crease(&[(186.0, 462.0), (112.0, 610.0)], 0.7, 1.6, 1.0);
    art.part(
        poly(&[(154.0, 442.0), (216.0, 472.0), (211.0, 484.0), (149.0, 454.0)]),
        fade((150.0, 445.0), (215.0, 480.0), 0xc2a262, 0x6e5733),
        INK_WIDTH,
        H::Solid(46.0, 5.0, 4.0),
    );
    // The fist's fingers, wrapped over the grip above the guard.
    art.part(
        smooth(&[
            (170.0, 408.0),
            (160.0, 430.0),
            (176.0, 448.0),
            (198.0, 448.0),
            (212.0, 428.0),
            (204.0, 408.0),
        ]),
        fade((170.0, 410.0), (205.0, 448.0), 0x2a211d, 0x17120f),
        INK_WIDTH,
        H::Solid(50.0, 8.0, 11.0),
    );
    for i in 0..3 {
        let x = 174.0 + i as f32 * 11.0;
        art.crease(&[(x, 420.0), (x + 3.0, 444.0)], 0.8, 1.8, 2.0);
    }
    // The pommel, above the fist.
    art.part(
        oval((200.0, 400.0), (8.0, 8.0)),
        fade((194.0, 394.0), (206.0, 406.0), 0xc2a262, 0x6e5733),
        1.1,
        H::Solid(52.0, 6.0, 8.0),
    );
}

fn head(art: &mut Art) {
    const GREEN: u32 = 0x4f6a3d;
    let hood = [
        (320.0, 56.0),
        (278.0, 70.0),
        (254.0, 112.0),
        (254.0, 160.0),
        (270.0, 202.0),
        (320.0, 216.0),
        (370.0, 202.0),
        (386.0, 160.0),
        (386.0, 112.0),
        (362.0, 70.0),
    ];
    art.part(
        smooth(&hood),
        fade((280.0, 60.0), (350.0, 210.0), GREEN, darker(GREEN)),
        INK_WIDTH,
        H::Solid(24.0, 16.0, 30.0),
    );
    // Folds running back over the crown.
    art.crease(&[(320.0, 60.0), (318.0, 76.0), (320.0, 90.0)], 1.0, 3.0, 2.5);
    art.fold(&[(292.0, 76.0), (272.0, 112.0), (268.0, 160.0)], 5.0, 2.6);
    art.fold(&[(348.0, 76.0), (368.0, 112.0), (372.0, 160.0)], 5.0, 2.6);
    art.fold(&[(304.0, 70.0), (286.0, 92.0)], 3.0, -1.6);
    art.fold(&[(336.0, 70.0), (354.0, 92.0)], 3.0, -1.6);

    // The shadowed inside of the hood.
    let inner = [
        (320.0, 82.0),
        (288.0, 92.0),
        (276.0, 126.0),
        (280.0, 172.0),
        (320.0, 200.0),
        (360.0, 172.0),
        (364.0, 126.0),
        (352.0, 92.0),
    ];
    art.part(smooth(&inner), solid(0x12140f), 1.2, H::Solid(18.0, 2.0, 8.0));

    // Neck, then the face.
    let neck = [(302.0, 170.0), (300.0, 204.0), (340.0, 204.0), (338.0, 170.0)];
    art.part(
        poly(&neck),
        fade((320.0, 170.0), (320.0, 204.0), 0x8e6a53, 0x4e382b),
        1.0,
        H::Solid(22.0, 6.0, 12.0),
    );
    let face = [
        (320.0, 96.0),
        (298.0, 104.0),
        (289.0, 130.0),
        (293.0, 158.0),
        (306.0, 178.0),
        (320.0, 186.0),
        (334.0, 178.0),
        (347.0, 158.0),
        (351.0, 130.0),
        (342.0, 104.0),
    ];
    art.part(
        smooth(&face),
        fade((305.0, 100.0), (335.0, 186.0), 0xd8a988, 0xa97b60),
        INK_WIDTH,
        H::Solid(26.0, 10.0, 28.0),
    );

    // Form of the face: brow, sockets, nose, cheeks, lips, chin.
    for (x, cheek) in [(306.0, 301.0), (334.0, 339.0)] {
        art.relief(&oval((x, 125.0), (14.0, 6.0)), H::Soft(2.0, 6.0));
        art.relief(&oval((x, 137.0), (12.0, 8.0)), H::Soft(-2.4, 8.0));
        art.relief(&oval((cheek, 154.0), (13.0, 12.0)), H::Soft(2.2, 12.0));
    }
    art.relief(
        &smooth(&[(316.0, 124.0), (313.0, 156.0), (320.0, 162.0), (327.0, 156.0), (324.0, 124.0)]),
        H::Soft(3.0, 5.0),
    );
    art.relief(&oval((320.0, 171.0), (11.0, 5.0)), H::Soft(1.2, 5.0));
    art.relief(&oval((320.0, 182.0), (11.0, 6.0)), H::Soft(1.4, 6.0));
    art.fold(&[(310.0, 169.0), (320.0, 171.0), (330.0, 169.0)], 1.5, -1.3);

    // Features.
    for (x, inner_side) in [(306.0, 1.0), (334.0, -1.0)] {
        art.part(oval((x, 137.0), (7.5, 3.6)), solid(0xdcd3c6), 0.0, H::Flat);
        art.part(oval((x + inner_side, 137.0), (3.3, 3.3)), solid(0x6b5a24), 0.0, H::Flat);
        art.part(oval((x + inner_side, 137.0), (1.6, 1.6)), solid(0x0f0c0a), 0.0, H::Flat);
        art.ink(&[(x - inner_side * 8.0, 137.0), (x, 133.0), (x + inner_side * 8.0, 136.0)], 1.5);
        art.ink(&[(x - inner_side * 9.0, 127.0), (x, 125.0), (x + inner_side * 9.0, 129.0)], 2.2);
    }
    art.ink(&[(316.0, 158.0), (320.0, 161.0), (324.0, 158.0)], 1.0);
    let lips =
        [(310.0, 169.0), (316.0, 167.0), (320.0, 168.0), (324.0, 167.0), (330.0, 169.0), (320.0, 174.0)];
    art.part(smooth(&lips), solid(0x8f5548), 0.0, H::Flat);
    art.ink(&[(310.0, 169.0), (320.0, 170.0), (330.0, 169.0)], 1.0);

    // Hair, framing the face under the hood.
    let hair = [
        (320.0, 88.0),
        (292.0, 98.0),
        (284.0, 130.0),
        (286.0, 158.0),
        (296.0, 124.0),
        (308.0, 112.0),
        (322.0, 118.0),
        (336.0, 108.0),
        (346.0, 124.0),
        (354.0, 158.0),
        (356.0, 130.0),
        (348.0, 98.0),
    ];
    art.part(
        smooth(&hair),
        fade((320.0, 88.0), (320.0, 150.0), 0x4a3324, 0x241811),
        1.1,
        H::Solid(36.0, 4.0, 5.0),
    );
    art.fold(&[(312.0, 94.0), (302.0, 104.0), (294.0, 118.0)], 1.4, -0.9);
    art.fold(&[(328.0, 94.0), (338.0, 102.0), (346.0, 116.0)], 1.4, -0.9);

    // The hood's front edge, turned back.
    for side in [false, true] {
        let flip = |points: &[P]| if side { mirror(points) } else { points.to_vec() };
        let rim = flip(&[
            (320.0, 74.0),
            (284.0, 86.0),
            (266.0, 126.0),
            (272.0, 178.0),
            (288.0, 184.0),
            (280.0, 128.0),
            (294.0, 98.0),
            (320.0, 90.0),
        ]);
        art.part(
            smooth(&rim),
            fade((280.0, 80.0), (285.0, 180.0), 0x627f4c, 0x35472a),
            1.2,
            H::Solid(44.0, 5.0, 8.0),
        );
    }

    // The collar, wrapped round, and its brooch.
    let collar = [
        (280.0, 176.0),
        (262.0, 208.0),
        (292.0, 238.0),
        (320.0, 232.0),
        (348.0, 238.0),
        (378.0, 208.0),
        (360.0, 176.0),
        (320.0, 200.0),
    ];
    art.part(
        smooth(&collar),
        fade((275.0, 180.0), (360.0, 235.0), 0x5a774a, 0x2f3f25),
        INK_WIDTH,
        H::Solid(46.0, 8.0, 15.0),
    );
    art.crease(&[(276.0, 196.0), (300.0, 214.0), (320.0, 212.0)], 0.9, 2.6, 2.0);
    art.crease(&[(364.0, 196.0), (340.0, 214.0), (320.0, 212.0)], 0.9, 2.6, 2.0);
    art.fold(&[(286.0, 186.0), (304.0, 202.0)], 3.0, 1.6);
    art.fold(&[(354.0, 186.0), (336.0, 202.0)], 3.0, 1.6);
    art.part(
        oval((320.0, 222.0), (13.0, 13.0)),
        fade((310.0, 212.0), (330.0, 232.0), 0xc7a968, 0x6e5733),
        1.1,
        H::Over(5.0, 5.0),
    );
    art.part(
        oval((320.0, 222.0), (6.0, 6.0)),
        fade((316.0, 218.0), (324.0, 226.0), 0x4a7f8c, 0x1d3a44),
        0.8,
        H::Over(2.0, 4.0),
    );
}

/// The art and its height layers.
fn build() -> (Shape, Vec<Layer>) {
    let mut art = Art::default();
    let mut noise = Noise(0x2f6e_2b1d);
    wall(&mut art, &mut noise);
    floor(&mut art, &mut noise);
    cloak(&mut art);
    legs(&mut art);
    torso(&mut art);
    arms(&mut art);
    blade(&mut art);
    head(&mut art);
    (Shape { paths: art.paths, relief: Vec::new() }, art.layers)
}

/// A flame marking a light: it glows, and leaves the surface's normals alone.
fn flame(stops: [u32; 3]) -> ArtShape {
    let body = [
        (0.0, -46.0),
        (9.0, -22.0),
        (18.0, 2.0),
        (12.0, 16.0),
        (0.0, 20.0),
        (-12.0, 16.0),
        (-18.0, 2.0),
        (-9.0, -22.0),
    ];
    let paint = Paint::RadialGradient {
        center: Vec2::new(0.0, 2.0),
        radius: 44.0,
        stops: vec![
            GradientStop { offset: 0.0, color: color(stops[0]) },
            GradientStop { offset: 0.45, color: color(stops[1]) },
            GradientStop { offset: 1.0, color: color(stops[2]) },
        ],
    };
    let shape = Shape { paths: vec![StyledPath::new(smooth(&body), Some(paint), None)], relief: Vec::new() };
    ArtShape { relief: false, marker: true, emission: 1.0, ..ArtShape::plain(shape) }
}

/// The map's size in texels, `texel` units each, covering the stage.
pub fn map_size(texel: f32) -> (u32, u32) {
    ((STAGE.0 / texel) as u32, (STAGE.1 / texel) as u32)
}

pub struct CharacterScene {
    /// The art, then the warm and cool flames.
    pub shapes: Vec<ArtShape>,
    /// The custom normal map, baked or loaded from a file.
    pub authored: Relief,
    /// The first round's bake on the same art, once it's been asked for.
    silhouette: Option<(f32, Relief)>,
    pub showing_authored: bool,
    /// Bake and comparison times, for the findings.
    pub report: String,
}

impl CharacterScene {
    /// Bakes the normal map at `texel`, or loads it from `normals`.
    pub fn new(normals: Option<&str>, texel: f32) -> Result<Self, String> {
        let started = std::time::Instant::now();
        let (shape, layers) = build();
        let size = map_size(texel);
        let authored = match normals {
            Some(path) => normal_map::load(path, size, texel)?,
            None => normal_map::bake(&layers, size, texel),
        };
        let report = format!(
            "character: {} paths, {} height layers, {}x{} map ({:.0} MB), {} in {:.2?}",
            shape.paths.len(),
            layers.len(),
            size.0,
            size.1,
            (size.0 * size.1 * 8) as f64 / (1024.0 * 1024.0),
            if normals.is_some() { "loaded" } else { "built and baked" },
            started.elapsed(),
        );
        let art = ArtShape { prepared: Some(authored.clone()), ..ArtShape::plain(shape) };
        let shapes = vec![art, flame([0xfff4c0, 0xffa332, 0xc2410c]), flame([0xdffbff, 0x4fc3f7, 0x1450c8])];
        Ok(Self { shapes, authored, silhouette: None, showing_authored: true, report })
    }

    /// Shows the custom map, or the silhouette-only bake. Returns the time
    /// that bake took, when it had to run.
    pub fn show_authored(&mut self, authored: bool, bevel: f32) -> Option<std::time::Duration> {
        self.showing_authored = authored;
        if authored {
            self.shapes[0].prepared = Some(self.authored.clone());
            return None;
        }
        let mut took = None;
        if self.silhouette.as_ref().is_none_or(|(b, _)| *b != bevel) {
            let started = std::time::Instant::now();
            let mut relief = height::bake_up_to(&self.shapes[0].shape, bevel, STAGE.1 / self.authored.texel);
            // Normals only, as the custom map has.
            relief.texels.iter_mut().for_each(|t| t[2] = 0.0);
            took = Some(started.elapsed());
            self.silhouette = Some((bevel, relief));
        }
        self.shapes[0].prepared = self.silhouette.as_ref().map(|(_, relief)| relief.clone());
        took
    }

    pub fn items(&self, warm: Vec2, cool: Vec2) -> Vec<Item> {
        vec![
            Item { shape: 0, transform: Affine2::IDENTITY },
            Item { shape: 1, transform: Affine2::from_translation(warm) },
            Item { shape: 2, transform: Affine2::from_translation(cool) },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::passes::{Light, LitFrame, LitRenderer, ViewMode, render_offscreen};
    use backstage_render::{FALLBACK_ENV, HeadlessGpu, OFFSCREEN_FORMAT};
    use std::sync::OnceLock;

    /// A coarser map than the real one, so that tests stay quick.
    const TEST_TEXEL: f32 = 1.0;

    fn tilt_near(map: &Relief, x: f32, y: f32) -> f32 {
        let mut most: f32 = 0.0;
        for dy in -6..=6 {
            for dx in -6..=6 {
                let tx = ((x + dx as f32) / map.texel) as u32;
                let ty = ((y + dy as f32) / map.texel) as u32;
                let t = map.texels[(ty * map.size.0 + tx) as usize];
                most = most.max(Vec2::new(t[0], t[1]).length());
            }
        }
        most
    }

    /// The scene and its silhouette bake. Baking is slow in a debug build, so
    /// the tests share them.
    fn scene() -> &'static (CharacterScene, Relief) {
        static BAKED: OnceLock<(CharacterScene, Relief)> = OnceLock::new();
        BAKED.get_or_init(|| {
            let mut scene = CharacterScene::new(None, TEST_TEXEL).unwrap();
            scene.show_authored(false, SILHOUETTE_BEVEL);
            let silhouette = scene.shapes[0].prepared.clone().unwrap();
            scene.show_authored(true, SILHOUETTE_BEVEL);
            (scene, silhouette)
        })
    }

    #[test]
    fn every_part_of_the_figure_stays_on_the_stage() {
        let (shape, _) = build();
        for (i, styled) in shape.paths.iter().enumerate().skip(1) {
            let Some((lo, hi)) = height::Outline::of(&styled.path).bounds() else { continue };
            // The wall and floor run off the edges by design; the figure doesn't.
            if hi.y < 790.0 && lo.x > 0.0 && hi.x < 640.0 && lo.y > 0.0 {
                assert!(lo.x >= 0.0 && hi.x <= STAGE.0 && hi.y <= STAGE.1, "path {i}: {lo} {hi}");
            }
        }
        let figure =
            |x: f32, y: f32| shape.paths.iter().any(|p| height::Outline::of(&p.path).depth(v((x, y))) > 0.0);
        assert!(figure(320.0, 130.0) && figure(250.0, 750.0), "the figure is where it's meant to be");
    }

    #[test]
    fn each_body_part_has_form_of_its_own() {
        let map = &scene().0.authored;
        for (name, x, y) in [
            ("face", 320.0, 150.0),
            ("hood", 270.0, 110.0),
            ("collar", 300.0, 210.0),
            ("chest", 290.0, 250.0),
            ("belt", 300.0, 364.0),
            ("pouch", 288.0, 410.0),
            ("thigh", 275.0, 440.0),
            ("knee guard", 266.0, 545.0),
            ("boot", 240.0, 720.0),
            ("cloak", 200.0, 500.0),
            ("arm", 225.0, 290.0),
            ("bracer", 205.0, 375.0),
            ("fist", 185.0, 430.0),
            ("blade", 140.0, 550.0),
            ("brick", 60.0, 100.0),
            ("flagstone", 60.0, 700.0),
        ] {
            assert!(tilt_near(map, x, y) > 0.2, "{name} is flat at {x},{y}");
        }
    }

    #[test]
    fn the_custom_map_has_form_the_silhouette_bake_does_not() {
        // A fold on the cloak, and a crease on the chest, with no path of their
        // own: only the custom map can know about them.
        let (custom, silhouette) = (&scene().0.authored, &scene().1);
        let row = |map: &Relief, x: f32, y: f32| {
            let t = map.texels[((y / map.texel) as u32 * map.size.0 + (x / map.texel) as u32) as usize];
            Vec2::new(t[0], t[1]).length()
        };
        let fold = (0..10).map(|i| row(custom, 205.0 + i as f32, 500.0)).fold(0.0, f32::max);
        let plain = (0..10).map(|i| row(silhouette, 205.0 + i as f32, 500.0)).fold(0.0, f32::max);
        assert!(fold > plain + 0.1, "custom {fold}, silhouette {plain}");
    }

    #[test]
    fn baking_twice_gives_the_same_map() {
        let again = CharacterScene::new(None, TEST_TEXEL).unwrap();
        assert!(again.authored == scene().0.authored);
    }

    /// Renders the art under two lights and averages a patch's red and blue.
    fn warmth(left_warm: bool) -> (f32, f32) {
        // SAFETY: set before any threads of ours read the environment, and
        // always to the same value.
        unsafe { std::env::set_var(FALLBACK_ENV, "1") };
        let gpu = pollster::block_on(HeadlessGpu::new("character test")).expect("software adapter");
        let mut renderer = LitRenderer::new(&gpu.device, OFFSCREEN_FORMAT);
        let scene = &scene().0;
        renderer.set_shapes(&gpu.device, &gpu.queue, &scene.shapes, 0.0);
        let warm = Light { position: [0.0; 3], radius: 400.0, color: [2.6, 1.1, 0.2] };
        let cool = Light { position: [0.0; 3], radius: 400.0, color: [0.2, 0.8, 2.6] };
        let at = |x: f32| [x, 300.0, 140.0];
        let (a, b) = (at(60.0), at(580.0));
        let lights = if left_warm {
            [Light { position: a, ..warm }, Light { position: b, ..cool }]
        } else {
            [Light { position: b, ..warm }, Light { position: a, ..cool }]
        };
        let items = scene.items(Vec2::new(-200.0, -200.0), Vec2::new(-200.0, -200.0));
        let size = (320, 400);
        let frame = LitFrame {
            items: &items,
            view: Affine2::from_scale(Vec2::splat(0.5)),
            stage: v(STAGE),
            ambient: [0.02; 3],
            lights,
            bee: 0.0,
            unlit: false,
            mode: ViewMode::Lit,
        };
        let pixels = render_offscreen(&gpu.device, &gpu.queue, &mut renderer, size, &frame).unwrap();
        let ratio = |cx: u32| {
            let (mut red, mut blue) = (0.0, 0.0);
            for y in 120..170 {
                for x in cx - 15..cx + 15 {
                    let i = ((y * size.0 + x) * 4) as usize;
                    red += pixels[i] as f32;
                    blue += pixels[i + 2] as f32;
                }
            }
            red / blue.max(1.0)
        };
        // Each side of the torso, in the half-size image.
        (ratio(135), ratio(185))
    }

    #[test]
    fn two_coloured_lights_tint_the_sides_they_reach() {
        let (left, right) = warmth(true);
        assert!(left > right * 1.4, "warm from the left: left {left}, right {right}");
        let (left, right) = warmth(false);
        assert!(right > left * 1.4, "warm from the right: left {left}, right {right}");
    }
}
