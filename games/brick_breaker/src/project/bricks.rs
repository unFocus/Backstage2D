//! The bricks' looks: one composition per [`Kind`], each a material that
//! shows off a different part of the lighting, in one style (old Irish meets
//! future tech).
//!
//! - **Glass**: thick reeded glass that bends the backdrop behind it.
//! - **Stone**: matte, with a chiselled bevel and a carved S-scroll.
//! - **Bronze**: glossy and hammered, dents placed by a seed.
//! - **Tech**: a dark glossy panel inscribed in ogham (the old Irish
//!   script) with a self-lit inlay, carrying a small light of its own,
//!   which goes out with it. Each level has its own, inscribed with its
//!   word ([`Level::word`]); the inlay and light are white, coloured by the
//!   level's tint on the brick.
//! - **Bomb**: a riveted casket of dark iron with an ember triskele (the
//!   old triple spiral) burning in it and a warm light. Breaking, it bursts
//!   into iron splinters and ember sparks, and a `blast` light flares wide
//!   and fades: light isn't bound by painter's order, so the blast reaches
//!   the bricks around it where shards can't.
//!
//! Each has hidden cracks (`crack 1`, `crack 2`) for the hits it survives,
//! which the game shows, and a `break` clip that breaks it its own way
//! (a flash, then [`Shard`]s cut when the project is built and hidden at
//! rest): glass splinters, stone crumbles, bronze crumples and drops, and
//! tech throws sparks as its panel goes dark. The shards stay inside the
//! brick's own footprint, since in painter's order they'd pass under the
//! bricks drawn after it.

use super::*;
use backstage_core::shape::{ellipse_path, rect_path};

/// Places the bronze's hammer dents.
pub const DENT_SEED: u64 = 0x6f72_6461;
/// How many dents a bronze brick has.
pub const DENTS: usize = 14;

/// The inlay and sparks: white, for each level's tint to colour.
const INLAY: u32 = 0xffffff;
/// The bomb's ember, the same in every level.
const EMBER_COLOR: u32 = 0xff8a3c;
/// How far the blast light reaches at its widest, as a multiple of its
/// own radius, and how long it takes to fade.
pub const BLAST_SCALE: f32 = 4.0;
pub const BLAST_FADE: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND * 2 / 5);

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

/// How long a brick's `break` clip lasts. The game hides the brick after
/// it.
pub const BREAK_LENGTH: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND / 2);
/// How long a break flashes, before the shards take over.
pub const FLASH: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND / 15);
/// How bright the flash is: a colour multiply past 1, so it glows.
pub const FLASH_BRIGHTNESS: f32 = 2.6;
/// Cuts the shards.
pub const SHARD_SEED: u64 = 0x7368_6172;
/// How far inside the brick's edges a shard ends up.
const MARGIN: f32 = 0.5;

/// A piece of a broken brick, cut when the project is built: its outline
/// around its own middle, where that middle sits in the brick, and how it
/// moves over the break (from `FLASH` to the clip's end).
#[derive(Debug, Clone, PartialEq)]
pub struct Shard {
    /// A polygon, or (for a spark) a line, around `(0, 0)`.
    pub points: Vec<Vec2>,
    pub at: Vec2,
    pub drift: Vec2,
    /// Degrees.
    pub turn: f32,
    pub scale: Vec2,
}

impl Shard {
    /// A shard of `points` (in the brick's space), centred on their average.
    fn cut(points: Vec<Vec2>) -> Shard {
        let at = points.iter().copied().sum::<Vec2>() / points.len() as f32;
        let points = points.iter().map(|&p| p - at).collect();
        Shard { points, at, drift: Vec2::ZERO, turn: 0.0, scale: Vec2::ONE }
    }

    fn moving(mut self, drift: Vec2, turn: f32, scale: Vec2) -> Shard {
        self.drift = drift;
        self.turn = turn;
        self.scale = scale;
        self.fit()
    }

    /// Its points in the brick's space, `u` of the way through its motion.
    pub fn pose(&self, u: f32) -> Vec<Vec2> {
        let spin = Vec2::from_angle((self.turn * u).to_radians());
        let scale = Vec2::ONE + (self.scale - Vec2::ONE) * u;
        self.points.iter().map(|&p| self.at + self.drift * u + spin.rotate(p * scale)).collect()
    }

    /// Whether it stays inside the brick all the way, ending `MARGIN` in.
    fn inside(&self) -> bool {
        let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
        (1..=8).all(|n| {
            let u = n as f32 / 8.0;
            let m = if n == 8 { MARGIN } else { -1e-3 };
            self.pose(u).iter().all(|p| p.x.abs() <= w - m && p.y.abs() <= h - m)
        })
    }

    /// Cuts its drift and turn back until it stays inside the brick.
    fn fit(self) -> Shard {
        let at = |k: f32| Shard { drift: self.drift * k, turn: self.turn * k, ..self.clone() };
        if at(1.0).inside() {
            return self;
        }
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..24 {
            let mid = (lo + hi) / 2.0;
            if at(mid).inside() {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        at(lo)
    }
}

/// Numbers in `[0, 1)` from `seed`.
fn units(seed: u64) -> impl FnMut() -> f32 {
    let mut state = seed;
    move || (splitmix(&mut state) >> 11) as f32 / (1u64 << 53) as f32
}

/// A point `s` along the brick's rim, clockwise from its top left corner.
fn rim(s: f32) -> Vec2 {
    let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
    let s = s.rem_euclid(2.0 * (BRICK_W + BRICK_H));
    if s < BRICK_W {
        Vec2::new(-w + s, -h)
    } else if s < BRICK_W + BRICK_H {
        Vec2::new(w, -h + s - BRICK_W)
    } else if s < 2.0 * BRICK_W + BRICK_H {
        Vec2::new(w - (s - BRICK_W - BRICK_H), h)
    } else {
        Vec2::new(-w, h - (s - 2.0 * BRICK_W - BRICK_H))
    }
}

/// Glass splinters: slivers fanned from near the middle out to the rim,
/// which burst outward a little, turning and thinning.
pub fn splinters(seed: u64) -> Vec<Shard> {
    let mut unit = units(seed);
    let rim_length = 2.0 * (BRICK_W + BRICK_H);
    let corners = [0.0, BRICK_W, BRICK_W + BRICK_H, 2.0 * BRICK_W + BRICK_H];
    let centre = Vec2::new((unit() - 0.5) * 8.0, (unit() - 0.5) * 3.0);
    let count = 9;
    let cuts: Vec<f32> =
        (0..count).map(|k| (k as f32 + 0.2 + 0.6 * unit()) * rim_length / count as f32).collect();
    let mut shards = Vec::new();
    for k in 0..count {
        let (from, to) = (cuts[k], if k + 1 < count { cuts[k + 1] } else { cuts[0] + rim_length });
        let mut points = vec![centre, rim(from)];
        for lap in [0.0, rim_length] {
            points.extend(corners.iter().map(|c| c + lap).filter(|&c| c > from && c < to).map(rim));
        }
        points.push(rim(to));
        let shard = Shard::cut(points);
        let out = (shard.at - centre).normalize_or_zero();
        let turn = (unit() - 0.5) * 20.0;
        shards.push(shard.moving(out * 3.0, turn, Vec2::splat(0.6)));
    }
    shards
}

/// Stone crumbs: a 4 × 2 grid of rough-cut chunks that tumble down a few
/// px and wear away.
pub fn crumbs(seed: u64) -> Vec<Shard> {
    let mut unit = units(seed);
    let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
    let (across, down) = (4, 2);
    let mut corner = vec![vec![Vec2::ZERO; down + 1]; across + 1];
    for (i, column) in corner.iter_mut().enumerate() {
        for (j, p) in column.iter_mut().enumerate() {
            let mut x = -w + i as f32 * BRICK_W / across as f32;
            let mut y = -h + j as f32 * BRICK_H / down as f32;
            if i > 0 && i < across {
                x += (unit() - 0.5) * 6.0;
            }
            if j > 0 && j < down {
                y += (unit() - 0.5) * 5.0;
            }
            *p = Vec2::new(x, y);
        }
    }
    let mut shards = Vec::new();
    for j in 0..down {
        for i in 0..across {
            let points = vec![corner[i][j], corner[i + 1][j], corner[i + 1][j + 1], corner[i][j + 1]];
            let fall = Vec2::new((unit() - 0.5) * 3.0, 4.0 + unit() * 2.0);
            let turn = (unit() - 0.5) * 40.0;
            shards.push(Shard::cut(points).moving(fall, turn, Vec2::splat(0.5)));
        }
    }
    shards
}

/// Bronze doesn't shatter: the plate crumples, squashed and tipped, and
/// drops.
pub fn crumple() -> Shard {
    let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
    let plate = vec![Vec2::new(-w, -h), Vec2::new(w, -h), Vec2::new(w, h), Vec2::new(-w, h)];
    Shard::cut(plate).moving(Vec2::new(0.0, 4.0), 3.0, Vec2::new(0.85, 0.45))
}

/// The triskele: three arms spiralling out from the middle, a third of a
/// turn apart, each a polyline, inside a circle of radius 7.
pub fn triskele() -> Vec<Vec<Vec2>> {
    let steps = 14;
    (0..3)
        .map(|arm| {
            let base = arm as f32 * std::f32::consts::TAU / 3.0;
            (0..=steps)
                .map(|i| {
                    let t = i as f32 / steps as f32;
                    Vec2::from_angle(base + t * 1.4 * std::f32::consts::PI) * (1.0 + 6.0 * t)
                })
                .collect()
        })
        .collect()
}

/// Tech sparks: short lines that shoot out from near the middle to the
/// rim, shrinking.
pub fn sparks(seed: u64) -> Vec<Shard> {
    let mut unit = units(seed);
    let centre = Vec2::new((unit() - 0.5) * 6.0, 0.0);
    let count = 10;
    (0..count)
        .map(|k| {
            let angle = (k as f32 + unit() * 0.6) / count as f32 * std::f32::consts::TAU;
            let out = Vec2::from_angle(angle);
            let line = vec![centre + out * 1.0, centre + out * 4.0];
            Shard::cut(line).moving(out * 30.0, 0.0, Vec2::splat(0.5))
        })
        .collect()
}

/// The tech panel's two halves, which part slightly and go dark under the
/// sparks.
pub fn panel_halves() -> Vec<Shard> {
    let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
    [-1.0f32, 1.0]
        .into_iter()
        .map(|side| {
            let (a, b) = (if side < 0.0 { -w } else { 0.0 }, if side < 0.0 { 0.0 } else { w });
            let half = vec![Vec2::new(a, -h), Vec2::new(b, -h), Vec2::new(b, h), Vec2::new(a, h)];
            Shard::cut(half).moving(Vec2::new(side * 2.0, 1.0), side * 2.0, Vec2::new(0.9, 0.85))
        })
        .collect()
}

/// A closed path through `points`.
fn polygon(points: &[Vec2]) -> Vec<PathCmd> {
    let mut path = vec![PathCmd::MoveTo(points[0])];
    path.extend(points[1..].iter().map(|&p| PathCmd::LineTo(p)));
    path.push(PathCmd::Close);
    path
}

/// The brick's outline, matte and dark, over whatever its body is.
fn outline_path() -> StyledPath {
    let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
    StyledPath::new(rect_path(Vec2::new(-w, -h), Vec2::new(BRICK_W, BRICK_H)), None, outline(INK, 1.5))
}

/// A brick's `break` clip, by its kind.
/// The `break` clip of brick composition `comp`: `0x2000` in its prefix.
pub fn break_clip(comp: CompId) -> AnimId {
    AnimId::from_raw((comp.raw() & !0xffff) | 0x2000)
}

/// A brick of `kind` in level `level` (which only tech's inscription
/// depends on): its body, its marks, and hidden cracks, all in the `whole`
/// group; for tech, its light; and the hidden `shards` its `break` clip
/// plays.
pub fn brick(kind: Kind, level: usize) -> Composition {
    let comp = kind.comp(level);
    let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
    let rect = rect_path(Vec2::new(-w, -h), Vec2::new(BRICK_W, BRICK_H));
    let (name, fill, material) = match kind {
        Kind::Glass => ("Glass brick", 0xe4f2f8, GLASS_MATERIAL),
        Kind::Stone => ("Stone brick", 0x9a958c, STONE_MATERIAL),
        Kind::Bronze => ("Bronze brick", 0xb07c38, BRONZE_MATERIAL),
        Kind::Tech => (["Tech brick", "Tech brick Muir", "Tech brick Tine"][level], 0x262a36, PANEL_MATERIAL),
        Kind::Bomb => ("Bomb brick", 0x3a3430, IRON),
    };
    let mut body = Shape::single(rect.clone(), solid(fill), None);
    body.paths[0].material = Some(material);
    let mut nodes = Vec::new();
    let mut whole = Vec::new();
    let mut top = Vec::new();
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
            for (a, b) in ogham(&level_info(level).word) {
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
            whole.push(node(comp, 2));
            let light = Light::new(rgb(INLAY), 0.9, 34.0, 12.0);
            nodes.push((node(comp, 3), Node::new("light", NodeKind::Light(light))));
            top.push(node(comp, 3));
        }
        Kind::Bomb => {
            // A bevelled casket, a rivet at each corner, and the triskele
            // cut in and burning, with its own warm light, all of which
            // goes with the whole brick.
            body.relief.push(ReliefLayer::Soft { path: rect.clone(), lift: 3.5, width: 3.0 });
            for (x, y) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                let at = Vec2::new(x * (w - 4.0), y * (h - 4.0));
                body.relief.push(ReliefLayer::Over {
                    path: ellipse_path(at, Vec2::splat(1.8)),
                    lift: 1.2,
                    dome: 1.8,
                });
            }
            let mut path = Vec::new();
            for arm in triskele() {
                body.relief.push(ReliefLayer::Line { points: arm.clone(), width: 1.4, amount: -1.5 });
                path.push(PathCmd::MoveTo(arm[0]));
                path.extend(arm[1..].iter().map(|&p| PathCmd::LineTo(p)));
            }
            let mut stroke = Stroke::solid(rgb(EMBER_COLOR), 1.2);
            stroke.cap = backstage_core::LineCap::Round;
            let rune = Shape {
                paths: vec![StyledPath::new(path, None, Some(stroke)).with_material(EMBER)],
                relief: Vec::new(),
            };
            nodes.push((node(comp, 2), Node::new("rune", NodeKind::Shape(rune))));
            whole.push(node(comp, 2));
            let light = Light::new(rgb(EMBER_COLOR), 0.8, 30.0, 12.0);
            nodes.push((node(comp, 3), Node::new("light", NodeKind::Light(light))));
            whole.push(node(comp, 3));
            // The blast: hidden until the break, then flaring out.
            let blast = Light::new(rgb(0xffb060), 2.0, 40.0, 24.0);
            let hidden = Props { visible: false, ..Props::default() };
            nodes.push((node(comp, 6), Node::new("blast", NodeKind::Light(blast)).with_rest(hidden)));
            top.push(node(comp, 6));
        }
    }
    let plate = body.clone();
    body.paths.push(outline_path());
    nodes.insert(0, (node(comp, 1), Node::new("body", NodeKind::Shape(body))));
    whole.insert(0, node(comp, 1));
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
        let id = node(comp, 10 + u64::from(n));
        nodes.push((id, Node::new(format!("crack {n}"), NodeKind::Shape(crack)).with_rest(rest)));
        whole.push(id);
    }
    let whole_id = node(comp, 4);
    nodes.push((whole_id, Node::new("whole", NodeKind::Group).with_children(whole)));
    top.insert(0, whole_id);

    // The shards, each a shape around its own middle, and how each moves.
    let pieces: Vec<(Shard, Shape, Ease)> = match kind {
        Kind::Glass => {
            let edge = Stroke::solid(rgb(0xf4fbff), 0.7);
            splinters(SHARD_SEED)
                .into_iter()
                .map(|s| {
                    let mut shape = Shape::single(polygon(&s.points), solid(fill), Some(edge.clone()));
                    shape.paths[0].material = Some(material);
                    shape.relief.push(ReliefLayer::Soft { path: polygon(&s.points), lift: 3.0, width: 3.0 });
                    (s, shape, Ease::Preset(EasePreset::EaseOut))
                })
                .collect()
        }
        Kind::Stone => crumbs(SHARD_SEED)
            .into_iter()
            .map(|s| {
                let mut shape = Shape::single(polygon(&s.points), solid(fill), outline(0x6f6a62, 0.8));
                shape.paths[0].material = Some(material);
                shape.relief.push(ReliefLayer::Soft { path: polygon(&s.points), lift: 2.5, width: 2.0 });
                (s, shape, Ease::Linear)
            })
            .collect(),
        Kind::Bronze => {
            let mut shape = plate;
            shape.paths.push(outline_path());
            vec![(crumple(), shape, Ease::Preset(EasePreset::EaseOut))]
        }
        Kind::Tech => {
            let mut pieces: Vec<(Shard, Shape, Ease)> = panel_halves()
                .into_iter()
                .map(|s| {
                    let mut shape = Shape::single(polygon(&s.points), solid(fill), outline(INK, 1.0));
                    shape.paths[0].material = Some(material);
                    (s, shape, Ease::Preset(EasePreset::EaseOut))
                })
                .collect();
            for s in sparks(SHARD_SEED) {
                let mut stroke = Stroke::solid(rgb(INLAY), 1.2);
                stroke.cap = backstage_core::LineCap::Round;
                let line = vec![PathCmd::MoveTo(s.points[0]), PathCmd::LineTo(s.points[1])];
                let shape = Shape {
                    paths: vec![StyledPath::new(line, None, Some(stroke)).with_material(INLAY_MATERIAL)],
                    relief: Vec::new(),
                };
                pieces.push((s, shape, Ease::Preset(EasePreset::EaseOut)));
            }
            pieces
        }
        Kind::Bomb => {
            // Iron splinters, cut on another seed than glass's, and embers.
            let mut pieces: Vec<(Shard, Shape, Ease)> = splinters(SHARD_SEED ^ 0xb0b)
                .into_iter()
                .map(|s| {
                    let mut shape = Shape::single(polygon(&s.points), solid(fill), outline(INK, 0.8));
                    shape.paths[0].material = Some(material);
                    (s, shape, Ease::Preset(EasePreset::EaseOut))
                })
                .collect();
            for s in sparks(SHARD_SEED ^ 0xb0b) {
                let mut stroke = Stroke::solid(rgb(EMBER_COLOR), 1.4);
                stroke.cap = backstage_core::LineCap::Round;
                let line = vec![PathCmd::MoveTo(s.points[0]), PathCmd::LineTo(s.points[1])];
                let shape = Shape {
                    paths: vec![StyledPath::new(line, None, Some(stroke)).with_material(EMBER)],
                    relief: Vec::new(),
                };
                pieces.push((s, shape, Ease::Preset(EasePreset::EaseOut)));
            }
            pieces
        }
    };
    let shards_id = node(comp, 5);
    let mut clip = Animation::new("break", BREAK_LENGTH, LoopMode::Once);
    let key = |at: Time, v: Value, ease| Keyframe::new(at, v, ease);
    let number = |prop, from: f32, to: f32, ease| {
        (prop, vec![key(FLASH, Value::Number(from), ease), key(BREAK_LENGTH, Value::Number(to), ease)])
    };
    let mut shard_ids = Vec::new();
    for (n, (shard, shape, ease)) in pieces.into_iter().enumerate() {
        let id = node(comp, 0x20 + n as u64);
        let splinters = if kind == Kind::Bomb { 9 } else { 2 };
        let label = if matches!(kind, Kind::Tech | Kind::Bomb) && n >= splinters {
            format!("spark {}", n - splinters)
        } else {
            format!("shard {n}")
        };
        nodes.push((
            id,
            Node::new(label, NodeKind::Shape(shape)).with_rest(Props::at(shard.at.x, shard.at.y)),
        ));
        shard_ids.push(id);
        let end = shard.at + shard.drift;
        let mut moves = vec![
            number(Property::X, shard.at.x, end.x, ease),
            number(Property::Y, shard.at.y, end.y, ease),
            number(Property::ScaleX, 1.0, shard.scale.x, ease),
            number(Property::ScaleY, 1.0, shard.scale.y, ease),
        ];
        if shard.turn != 0.0 {
            moves.push(number(Property::Rotation, 0.0, shard.turn, ease));
        }
        if kind == Kind::Tech && n < 2 {
            // The panel goes dark.
            let grey = |v: f32| Value::Rgba([v, v, v, 1.0]);
            let dim = vec![key(FLASH, grey(1.0), ease), key(BREAK_LENGTH, grey(0.25), ease)];
            moves.push((Property::ColorMultiply, dim));
        }
        for (property, keys) in moves {
            clip.tracks.push(Track { node: id, property, keys });
        }
    }
    let hidden = Props { visible: false, ..Props::default() };
    nodes.push((shards_id, Node::new("shards", NodeKind::Group).with_children(shard_ids).with_rest(hidden)));
    top.push(shards_id);

    // The flash, then the shards, flaring and fading.
    let grey = |v: f32| Value::Rgba([v, v, v, 1.0]);
    let hold = Ease::Hold;
    let out = Ease::Preset(EasePreset::EaseOut);
    let track = |node, property, keys| Track { node, property, keys };
    clip.tracks.push(track(
        whole_id,
        Property::Visible,
        vec![key(Time::ZERO, Value::Bool(true), hold), key(FLASH, Value::Bool(false), hold)],
    ));
    clip.tracks.push(track(
        whole_id,
        Property::ColorMultiply,
        vec![key(Time::ZERO, grey(FLASH_BRIGHTNESS), hold)],
    ));
    clip.tracks.push(track(
        shards_id,
        Property::Visible,
        vec![key(Time::ZERO, Value::Bool(false), hold), key(FLASH, Value::Bool(true), hold)],
    ));
    let settle = FLASH + Time::from_flicks(backstage_core::FLICKS_PER_SECOND / 6);
    clip.tracks.push(track(
        shards_id,
        Property::ColorMultiply,
        vec![key(FLASH, grey(2.0), out), key(settle, grey(1.0), out)],
    ));
    clip.tracks.push(track(
        shards_id,
        Property::Opacity,
        vec![
            key(FLASH, Value::Number(1.0), Ease::Preset(EasePreset::EaseIn)),
            key(BREAK_LENGTH, Value::Number(0.0), Ease::Linear),
        ],
    ));

    if let Some(blast) = nodes.iter().find(|(_, n)| n.name == "blast").map(|(id, _)| *id) {
        let number = |v: f32| Value::Number(v);
        clip.tracks.push(track(
            blast,
            Property::Visible,
            vec![key(Time::ZERO, Value::Bool(true), hold), key(BLAST_FADE, Value::Bool(false), hold)],
        ));
        for scale in [Property::ScaleX, Property::ScaleY] {
            clip.tracks.push(track(
                blast,
                scale,
                vec![key(Time::ZERO, number(1.0), out), key(BLAST_FADE, number(BLAST_SCALE), out)],
            ));
        }
        clip.tracks.push(track(
            blast,
            Property::Opacity,
            vec![
                key(Time::ZERO, number(1.0), Ease::Preset(EasePreset::EaseIn)),
                key(BLAST_FADE, number(0.0), Ease::Linear),
            ],
        ));
    }

    let mut c = composition(comp, name, nodes, top);
    c.animations.insert(break_clip(comp), clip);
    c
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

    const KINDS: [Kind; 5] = Kind::ALL;

    #[test]
    fn the_shards_are_cut_by_the_seed_the_same_every_time() {
        assert_eq!(splinters(SHARD_SEED), splinters(SHARD_SEED));
        assert_ne!(splinters(SHARD_SEED), splinters(SHARD_SEED + 1));
        assert_eq!(crumbs(SHARD_SEED), crumbs(SHARD_SEED));
        assert_ne!(crumbs(SHARD_SEED), crumbs(SHARD_SEED + 1));
        assert_eq!(sparks(SHARD_SEED), sparks(SHARD_SEED));
        assert_ne!(sparks(SHARD_SEED), sparks(SHARD_SEED + 1));
        assert_eq!(crumbs(SHARD_SEED).len(), 8);
        // Every shard moves (none is cut back to standing still).
        for shard in splinters(SHARD_SEED).into_iter().chain(crumbs(SHARD_SEED)).chain(sparks(SHARD_SEED)) {
            assert!(shard.drift.length() > 0.5, "{shard:?}");
        }
    }

    /// The glass splinters and stone crumbs tile the brick: their areas add
    /// up to the whole, so nothing's missing when the body gives way.
    #[test]
    fn the_splinters_and_crumbs_cover_the_brick() {
        let area = |points: &[Vec2]| {
            let n = points.len();
            (0..n).map(|i| points[i].perp_dot(points[(i + 1) % n])).sum::<f32>().abs() / 2.0
        };
        for (name, shards) in [("splinters", splinters(SHARD_SEED)), ("crumbs", crumbs(SHARD_SEED))] {
            let total: f32 = shards.iter().map(|s| area(&s.points)).sum();
            assert!((total - BRICK_W * BRICK_H).abs() < 0.5, "{name}: {total}");
        }
    }

    #[test]
    fn every_kind_breaks_with_a_clip_and_its_shards_wait_hidden() {
        for kind in KINDS {
            let c = brick(kind, 0);
            assert_eq!(c.animation_named("break"), Some(break_clip(c.id)), "{kind:?}");
            assert_eq!(c.animations[&break_clip(c.id)].duration, BREAK_LENGTH);
            assert_eq!(c.animations[&break_clip(c.id)].looping, LoopMode::Once);
            assert_eq!(c.default_animation, None, "at rest, a brick stands still");
            let shards = &c.nodes[&c.node_named("shards").unwrap()];
            assert!(!shards.rest.visible && !shards.children.is_empty(), "{kind:?}");
            let whole = &c.nodes[&c.node_named("whole").unwrap()];
            assert!(whole.rest.visible, "{kind:?}");
            assert!(whole.children.contains(&c.node_named("body").unwrap()));
            for n in 1..kind.hits() {
                assert!(
                    whole.children.contains(&c.node_named(&format!("crack {n}")).unwrap()),
                    "{kind:?} {n}"
                );
            }
        }
    }

    /// Played through, tick by tick, every shard stays inside the brick's
    /// own footprint: shards passing over the bricks drawn after it wait
    /// for a layering answer (review item 10 of the materials spec).
    #[test]
    fn the_shards_stay_inside_the_brick() {
        let project = super::super::project();
        let (w, h) = (BRICK_W / 2.0, BRICK_H / 2.0);
        let tick = project.tick();
        for kind in KINDS {
            let comp = kind.comp(0);
            let c = &project.compositions[&comp];
            let shards = &c.nodes[&c.node_named("shards").unwrap()].children;
            let mut seen = 0;
            let mut t = Time::ZERO;
            while t <= BREAK_LENGTH {
                let at = backstage_core::edit::At { anim: Some(break_clip(comp)), clock: t };
                let scene = backstage_core::evaluate_from(&project, &at.state(comp), comp, t);
                for item in scene.items.iter().filter(|i| shards.contains(&i.node)) {
                    seen += 1;
                    let backstage_core::DrawContent::Shape(shape) = item.content else { panic!() };
                    for cmd in shape.paths.iter().flat_map(|p| &p.path) {
                        if let PathCmd::MoveTo(p) | PathCmd::LineTo(p) = *cmd {
                            let q = item.transform.transform_point2(p);
                            assert!(q.x.abs() <= w + 1e-3 && q.y.abs() <= h + 1e-3, "{kind:?} at {t:?}: {q}");
                        }
                    }
                }
                t += tick;
            }
            assert!(seen > 0, "{kind:?}: its shards are drawn");
        }
    }

    #[test]
    fn each_kind_has_its_material_and_relief_and_tech_and_bombs_carry_lights() {
        for kind in KINDS {
            let c = brick(kind, 0);
            let body = &c.nodes[&c.node_named("body").unwrap()];
            let NodeKind::Shape(shape) = &body.kind else { panic!("{kind:?}") };
            assert!(shape.paths[0].material.is_some(), "{kind:?}");
            assert!(!shape.relief.is_empty(), "{kind:?}");
            let lights = c.nodes.values().filter(|n| matches!(n.kind, NodeKind::Light(_))).count();
            let expected = match kind {
                Kind::Tech => 1,
                Kind::Bomb => 2,
                _ => 0,
            };
            assert_eq!(lights, expected, "{kind:?}");
        }
    }

    /// A bomb's own light goes with the brick; its blast waits hidden, then
    /// flares wide and fades within the clip.
    #[test]
    fn a_bombs_blast_flares_wide_then_goes() {
        let project = super::super::project();
        let comp = Kind::Bomb.comp(0);
        let c = &project.compositions[&comp];
        let whole = &c.nodes[&c.node_named("whole").unwrap()];
        assert!(whole.children.contains(&c.node_named("light").unwrap()), "it goes with the brick");
        let blast = c.node_named("blast").unwrap();
        assert!(!c.nodes[&blast].rest.visible);
        let blast_at = |t: Time| {
            let at = backstage_core::edit::At { anim: Some(break_clip(comp)), clock: t };
            let scene = backstage_core::evaluate_from(&project, &at.state(comp), comp, t);
            scene.lights.iter().find(|l| l.node == blast).map(|l| (l.radius, l.intensity))
        };
        let rest =
            backstage_core::evaluate_from(&project, &backstage_core::World::default(), comp, Time::ZERO);
        assert!(!rest.lights.iter().any(|l| l.node == blast), "hidden at rest");
        let (r0, i0) = blast_at(Time::ZERO).expect("lit at once");
        let (r1, i1) = blast_at(Time::from_flicks(BLAST_FADE.flicks() / 2)).expect("still lit");
        assert!(r1 > r0 * 2.0 && i1 < i0, "{r0} {i0} → {r1} {i1}");
        assert_eq!(blast_at(BLAST_FADE), None, "gone");
    }

    /// Each level's tech brick is its own composition, inscribed with its
    /// own word, and breaks with its own clip.
    #[test]
    fn each_level_inscribes_its_tech_bricks_with_its_word() {
        let mut comps = Vec::new();
        for (level, l) in levels().iter().enumerate() {
            let c = brick(Kind::Tech, level);
            assert!(!comps.contains(&c.id), "{}", l.name);
            comps.push(c.id);
            assert_eq!(c.animation_named("break"), Some(break_clip(c.id)));
            let inlay = &c.nodes[&c.node_named("inlay").unwrap()];
            let NodeKind::Shape(shape) = &inlay.kind else { panic!() };
            let strokes = shape.paths[0].path.iter().filter(|p| matches!(p, PathCmd::MoveTo(_))).count();
            assert_eq!(strokes, ogham(&l.word).len(), "{}", l.name);
            assert!(
                !ogham(&l.word).is_empty() && l.word.chars().all(|c| ogham_letter(c).is_some()),
                "{}",
                l.word
            );
        }
        // The other kinds are the same in every level.
        for kind in [Kind::Glass, Kind::Stone, Kind::Bronze] {
            assert!((0..LEVEL_COUNT).all(|level| kind.comp(level) == kind.comp(0)));
        }
    }
}
