//! The scene: an original dusk garden. Plants read the `plants` clock; the
//! lantern, the moth, the bubble, and the turning stone read `world`.

use crate::height::Relief;
use backstage_core::{Color, Paint, PathCmd, Shape, Time};
use glam::{Affine2, Vec2};

pub const STAGE: (f32, f32) = (960.0, 540.0);

/// A drawing and how it behaves in the channels.
pub struct ArtShape {
    pub shape: Shape,
    /// Whether it gets height from its edges. The sky doesn't.
    pub relief: bool,
    /// Its colour times this goes into the `emission` channel.
    pub emission: f32,
    /// What it writes into the `uv` channel.
    pub uv: f32,
    /// A channel layer: it writes `uv` and nothing else.
    pub uv_only: bool,
    /// A mark for a light: it leaves the surface's normals alone.
    pub marker: bool,
    /// A relief made elsewhere, used instead of baking one from the edges.
    pub prepared: Option<Relief>,
}

impl ArtShape {
    pub fn plain(shape: Shape) -> Self {
        Self { shape, relief: true, emission: 0.0, uv: 0.0, uv_only: false, marker: false, prepared: None }
    }
}

/// A shape placed in the frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Item {
    pub shape: usize,
    pub transform: Affine2,
}

fn solid(r: u8, g: u8, b: u8) -> Option<Paint> {
    Some(Paint::Solid(Color::rgb8(r, g, b)))
}

fn ellipse(center: (f32, f32), radii: (f32, f32), fill: Option<Paint>) -> Shape {
    Shape::ellipse(Vec2::new(center.0, center.1), Vec2::new(radii.0, radii.1), fill, None)
}

/// A pointed leaf from (0, 0) along +x, `length` long.
fn leaf_shape(length: f32, width: f32, fill: Option<Paint>) -> Shape {
    let (l, w) = (length, width);
    Shape::single(
        vec![
            PathCmd::MoveTo(Vec2::ZERO),
            PathCmd::CubicTo(Vec2::new(l * 0.25, -w), Vec2::new(l * 0.7, -w), Vec2::new(l, 0.0)),
            PathCmd::CubicTo(Vec2::new(l * 0.7, w), Vec2::new(l * 0.25, w), Vec2::ZERO),
            PathCmd::Close,
        ],
        fill,
        None,
    )
}

/// A stem from (0, 0) up to (0, -height), narrowing as it goes.
fn stem_shape(height: f32, base: f32, tip: f32, fill: Option<Paint>) -> Shape {
    Shape::single(
        vec![
            PathCmd::MoveTo(Vec2::new(-base, 0.0)),
            PathCmd::QuadTo(Vec2::new(-base * 0.8, -height * 0.5), Vec2::new(-tip, -height)),
            PathCmd::LineTo(Vec2::new(tip, -height)),
            PathCmd::QuadTo(Vec2::new(base * 0.8, -height * 0.5), Vec2::new(base, 0.0)),
            PathCmd::Close,
        ],
        fill,
        None,
    )
}

fn smoothstep(from: f32, to: f32, x: f32) -> f32 {
    let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A plant's life, in `plants` seconds: it grows for 40 s, stands, and then
/// withers over its last 5 s of a 60 s cycle. Returns its scale.
pub fn growth(seconds: f32) -> f32 {
    let t = seconds.rem_euclid(60.0);
    (smoothstep(0.0, 40.0, t) * (1.0 - smoothstep(55.0, 60.0, t))).max(0.02)
}

/// The garden's shapes, by name.
pub struct Garden {
    pub shapes: Vec<ArtShape>,
    sky: usize,
    hill: usize,
    stone: usize,
    pebble: usize,
    stem: usize,
    leaf: usize,
    petals: [usize; 3],
    heart: usize,
    guide: usize,
    string: usize,
    lantern: usize,
    moth_wing: usize,
    bubble: usize,
}

struct Plant {
    x: f32,
    ground: f32,
    /// Seconds ahead in its cycle, so that the plants aren't in step.
    age: f32,
    size: f32,
    /// Which petal colour.
    kind: usize,
}

const PLANTS: [Plant; 5] = [
    Plant { x: 200.0, ground: 450.0, age: 0.0, size: 1.0, kind: 0 },
    Plant { x: 330.0, ground: 472.0, age: -7.0, size: 0.8, kind: 1 },
    Plant { x: 610.0, ground: 470.0, age: 4.0, size: 1.1, kind: 2 },
    Plant { x: 720.0, ground: 480.0, age: -4.0, size: 0.75, kind: 0 },
    Plant { x: 835.0, ground: 462.0, age: 8.0, size: 0.95, kind: 1 },
];

/// How high a stem stands, in its own units.
const STEM: f32 = 230.0;
/// Where the lantern hangs.
const LANTERN: Vec2 = Vec2::new(470.0, 190.0);

impl Garden {
    pub fn new() -> Self {
        let mut shapes = Vec::new();
        let mut add = |shape: ArtShape| {
            shapes.push(shape);
            shapes.len() - 1
        };
        let sky = add(ArtShape {
            relief: false,
            uv: 0.25,
            ..ArtShape::plain(Shape::rect(
                Vec2::ZERO,
                Vec2::new(STAGE.0, STAGE.1),
                Some(Paint::Solid(Color::rgb8(0x8b, 0xa8, 0xcf))),
                None,
            ))
        });
        let hill = add(ArtShape::plain(ellipse((480.0, 640.0), (760.0, 240.0), solid(0x4e, 0x7d, 0x46))));
        let stone = add(ArtShape::plain(ellipse((0.0, 0.0), (72.0, 44.0), solid(0x8d, 0x8a, 0x86))));
        let pebble = add(ArtShape::plain(Shape::single(
            vec![
                PathCmd::MoveTo(Vec2::new(-34.0, -8.0)),
                PathCmd::LineTo(Vec2::new(-6.0, -26.0)),
                PathCmd::LineTo(Vec2::new(30.0, -14.0)),
                PathCmd::LineTo(Vec2::new(26.0, 20.0)),
                PathCmd::LineTo(Vec2::new(-22.0, 24.0)),
                PathCmd::Close,
            ],
            solid(0xa6, 0x9c, 0x8e),
            None,
        )));
        let stem = add(ArtShape::plain(stem_shape(STEM, 7.0, 3.5, solid(0x4d, 0x8a, 0x3f))));
        let leaf = add(ArtShape::plain(leaf_shape(92.0, 26.0, solid(0x5b, 0xa3, 0x49))));
        let petal = |r, g, b, uv| ArtShape {
            uv,
            ..ArtShape::plain(ellipse((0.0, -34.0), (19.0, 32.0), solid(r, g, b)))
        };
        // Red and yellow reflect no ultraviolet of their own; violet some.
        let petals = [
            add(petal(0xd8, 0x2f, 0x2b, 0.0)),
            add(petal(0xe9, 0xc2, 0x3a, 0.0)),
            add(petal(0x7a, 0x56, 0xd0, 0.5)),
        ];
        let heart = add(ArtShape::plain(ellipse((0.0, 0.0), (15.0, 15.0), solid(0xf2, 0xa9, 0x2e))));
        // Nectar guides: invisible to human eyes, a channel layer on the petal.
        let guide = add(ArtShape {
            uv: 1.0,
            uv_only: true,
            ..ArtShape::plain(ellipse((0.0, -40.0), (5.0, 24.0), solid(0xff, 0xff, 0xff)))
        });
        let string = add(ArtShape {
            relief: false,
            ..ArtShape::plain(Shape::rect(
                Vec2::new(-1.0, -200.0),
                Vec2::new(2.0, 200.0),
                solid(0x30, 0x2c, 0x28),
                None,
            ))
        });
        let lantern = add(ArtShape {
            emission: 1.0,
            ..ArtShape::plain(ellipse((0.0, 26.0), (22.0, 28.0), solid(0xff, 0xb3, 0x4d)))
        });
        let moth_wing = add(ArtShape::plain(leaf_shape(22.0, 11.0, solid(0xc9, 0xbc, 0xa4))));
        let bubble = add(ArtShape {
            uv: 0.3,
            ..ArtShape::plain(Shape::ellipse(
                Vec2::ZERO,
                Vec2::splat(46.0),
                Some(Paint::Solid(Color::rgba8(0xbf, 0xe3, 0xf4, 0x70))),
                None,
            ))
        });
        Self {
            shapes,
            sky,
            hill,
            stone,
            pebble,
            stem,
            leaf,
            petals,
            heart,
            guide,
            string,
            lantern,
            moth_wing,
            bubble,
        }
    }

    /// The lantern's position at `world` time: the second light sits there.
    pub fn lantern_at(&self, world: Time) -> Vec2 {
        let t = world.as_secs_f64() as f32;
        LANTERN + Vec2::new((t * 0.7).sin() * 14.0, (t * 1.3).sin() * 6.0)
    }

    pub fn items(&self, world: Time, plants: Time) -> Vec<Item> {
        let at = |x: f32, y: f32| Affine2::from_translation(Vec2::new(x, y));
        let w = world.as_secs_f64() as f32;
        let mut items = vec![
            Item { shape: self.sky, transform: Affine2::IDENTITY },
            Item { shape: self.hill, transform: Affine2::IDENTITY },
            // A turning stone and a slanted boulder check that normals rotate.
            Item { shape: self.stone, transform: at(90.0, 475.0) * Affine2::from_angle(-0.25) },
            Item { shape: self.pebble, transform: at(470.0, 465.0) * Affine2::from_angle(w * 0.4) },
        ];
        for plant in &PLANTS {
            self.plant(&mut items, plant, plants.as_secs_f64() as f32);
        }
        let lantern = self.lantern_at(world);
        items.push(Item { shape: self.string, transform: at(lantern.x, lantern.y) });
        items.push(Item { shape: self.lantern, transform: at(lantern.x, lantern.y) });

        // The moth: two wings, the second a mirror image of the first.
        let moth = Vec2::new(480.0 + (w * 0.8).sin() * 330.0, 230.0 + (w * 1.7).sin() * 90.0);
        let beat = 0.45 + (w * 22.0).sin() * 0.4;
        let body = Affine2::from_translation(moth);
        items.push(Item { shape: self.moth_wing, transform: body * Affine2::from_angle(-beat) });
        items.push(Item {
            shape: self.moth_wing,
            transform: body * Affine2::from_scale(Vec2::new(-1.0, 1.0)) * Affine2::from_angle(-beat),
        });

        // The translucent shape: what do normals do through it?
        let bubble = Vec2::new(280.0 + (w * 0.31).sin() * 60.0, 170.0 + (w * 0.47).cos() * 30.0);
        items.push(Item { shape: self.bubble, transform: Affine2::from_translation(bubble) });
        items
    }

    fn plant(&self, items: &mut Vec<Item>, plant: &Plant, plants: f32) {
        let t = plants + plant.age;
        let sway = (t * 0.45 + plant.x).sin() * 0.05 + (t * 0.17 + plant.x).sin() * 0.03;
        let grown = growth(t) * plant.size;
        let base = Affine2::from_translation(Vec2::new(plant.x, plant.ground))
            * Affine2::from_angle(sway)
            * Affine2::from_scale(Vec2::splat(grown));
        items.push(Item { shape: self.stem, transform: base });

        // Leaves in mirrored pairs, stirring on their own.
        for (y, tilt) in [(-70.0, 0.5), (-125.0, 0.7)] {
            let flutter = (t * 0.6 + y).sin() * 0.05;
            let joint = base * Affine2::from_translation(Vec2::new(0.0, y));
            let angle = Affine2::from_angle(-tilt + flutter);
            items.push(Item { shape: self.leaf, transform: joint * angle });
            items.push(Item {
                shape: self.leaf,
                transform: joint * Affine2::from_scale(Vec2::new(-1.0, 1.0)) * angle,
            });
        }

        let head = base * Affine2::from_translation(Vec2::new(0.0, -STEM));
        for i in 0..5 {
            let turn = head * Affine2::from_angle(i as f32 * std::f32::consts::TAU / 5.0 + 0.3);
            items.push(Item { shape: self.petals[plant.kind], transform: turn });
            items.push(Item { shape: self.guide, transform: turn });
        }
        items.push(Item { shape: self.heart, transform: head });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plants_grow_stand_wither_and_start_again() {
        assert!(growth(0.0) < 0.05);
        assert!(growth(20.0) > 0.3 && growth(20.0) < 0.7);
        assert_eq!(growth(45.0), 1.0);
        assert!(growth(59.9) < 0.05);
        assert_eq!(growth(45.0), growth(105.0));
    }

    #[test]
    fn the_plants_clock_moves_plants_and_nothing_else() {
        let garden = Garden::new();
        let (a, b) = (Time::from_secs(45), Time::from_secs(50));
        let at_a = garden.items(Time::ZERO, a);
        let at_b = garden.items(Time::ZERO, b);
        assert_eq!(at_a.len(), at_b.len());
        let is_plant = |i: &Item| {
            [garden.stem, garden.leaf, garden.heart, garden.guide].contains(&i.shape)
                || garden.petals.contains(&i.shape)
        };
        for (x, y) in at_a.iter().zip(&at_b) {
            assert_eq!(x.shape, y.shape);
            assert_eq!(x == y, !is_plant(x), "shape {}", x.shape);
        }
    }

    #[test]
    fn the_world_clock_moves_the_lantern_and_not_the_plants() {
        let garden = Garden::new();
        let plants = Time::from_secs(45);
        let before = garden.items(Time::from_secs(1), plants);
        let after = garden.items(Time::from_secs(2), plants);
        let of = |items: &[Item], shape| items.iter().find(|i| i.shape == shape).unwrap().transform;
        assert_ne!(of(&before, garden.lantern), of(&after, garden.lantern));
        assert_eq!(of(&before, garden.stem), of(&after, garden.stem));
    }
}
