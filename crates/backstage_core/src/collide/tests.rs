use super::*;
use proptest::prelude::*;

fn v(x: f32, y: f32) -> Vec2 {
    Vec2::new(x, y)
}

/// A 20×10 box at the origin.
fn unit() -> Aabb {
    Aabb::new(v(0.0, 0.0), v(20.0, 10.0))
}

fn close(a: Vec2, b: Vec2) -> bool {
    a.distance(b) < 1e-5
}

#[test]
fn boxes_overlap_only_past_touching() {
    let a = unit();
    assert!(a.overlaps(&Aabb::new(v(19.0, 9.0), v(30.0, 30.0))));
    assert!(!a.overlaps(&Aabb::new(v(20.0, 0.0), v(30.0, 10.0))), "touching sides");
    assert!(!a.overlaps(&Aabb::new(v(25.0, 0.0), v(30.0, 10.0))));
    assert!(a.overlaps(&Aabb::new(v(5.0, 2.0), v(6.0, 3.0))), "inside");
    assert!(a.contains(v(20.0, 10.0)) && !a.contains(v(20.1, 5.0)));
    assert_eq!(Aabb::new(v(20.0, 10.0), v(0.0, 0.0)), a, "corners in either order");
    assert_eq!(Aabb::from_center(a.center(), a.half()), a);
}

#[test]
fn circles_overlap_circles_and_boxes() {
    let c = Circle::new(v(0.0, 0.0), 5.0);
    assert!(c.overlaps_circle(&Circle::new(v(7.0, 0.0), 3.0)));
    assert!(!c.overlaps_circle(&Circle::new(v(8.0, 0.0), 3.0)), "touching");
    assert!(Circle::new(v(-4.0, 5.0), 5.0).overlaps_aabb(&unit()), "past a side");
    assert!(!Circle::new(v(-5.0, 5.0), 5.0).overlaps_aabb(&unit()), "touching a side");
    // 4 px from a corner on each axis is 5.66 px away: no overlap.
    assert!(!Circle::new(v(-4.0, -4.0), 5.0).overlaps_aabb(&unit()), "beyond a corner");
    assert!(Circle::new(v(-3.0, -3.0), 5.0).overlaps_aabb(&unit()));
    assert!(Circle::new(v(10.0, 5.0), 1.0).overlaps(&Collider::Aabb(unit())), "inside");
    assert!(c.contains(v(3.0, 4.0)) && !c.contains(v(4.0, 4.0)));
}

#[test]
fn contacts_push_out_the_shortest_way() {
    let side = Circle::new(v(-3.0, 5.0), 5.0).contact_aabb(&unit()).unwrap();
    assert_eq!(side, Contact { normal: Vec2::NEG_X, depth: 2.0 });
    let corner = Circle::new(v(-3.0, -4.0), 10.0).contact_aabb(&unit()).unwrap();
    assert!(close(corner.normal, v(-0.6, -0.8)) && (corner.depth - 5.0).abs() < 1e-5, "{corner:?}");
    // A centre inside: out through the nearest side, the top here.
    let inside = Circle::new(v(10.0, 2.0), 1.0).contact_aabb(&unit()).unwrap();
    assert_eq!(inside, Contact { normal: Vec2::NEG_Y, depth: 3.0 });
    let middle = Circle::new(v(5.0, 10.0), 1.0).contact_aabb(&Aabb::new(v(0.0, 0.0), v(10.0, 20.0))).unwrap();
    assert_eq!(middle.normal, Vec2::NEG_X, "ties go left first");
    let circles = Circle::new(v(4.0, 0.0), 3.0).contact_circle(&Circle::new(v(0.0, 0.0), 2.0)).unwrap();
    assert_eq!(circles, Contact { normal: Vec2::X, depth: 1.0 });
    let same = Circle::new(v(1.0, 1.0), 1.0).contact_circle(&Circle::new(v(1.0, 1.0), 1.0)).unwrap();
    assert_eq!(same.normal, Vec2::NEG_Y);
    let boxes = Aabb::new(v(18.0, 2.0), v(28.0, 8.0)).contact(&unit()).unwrap();
    assert_eq!(boxes, Contact { normal: Vec2::X, depth: 2.0 });
    assert_eq!(Circle::new(v(-5.0, 5.0), 5.0).contact_aabb(&unit()), None, "touching");
}

#[test]
fn a_circle_sweeps_into_a_side() {
    let ball = Circle::new(v(-10.0, 5.0), 2.0);
    let hit = ball.sweep_aabb(v(16.0, 0.0), &unit()).unwrap();
    assert_eq!(hit, Hit { t: 0.5, normal: Vec2::NEG_X });
    let top = Circle::new(v(10.0, -10.0), 2.0).sweep_aabb(v(0.0, 16.0), &unit()).unwrap();
    assert_eq!(top, Hit { t: 0.5, normal: Vec2::NEG_Y });
    assert_eq!(ball.sweep_aabb(v(7.0, 0.0), &unit()), None, "stops short");
    assert_eq!(ball.sweep_aabb(v(-16.0, 0.0), &unit()), None, "moving away");
    assert_eq!(ball.sweep_aabb(Vec2::ZERO, &unit()), None, "not moving");
    assert_eq!(ball.sweep_aabb(v(8.0, 0.0), &unit()).unwrap().t, 1.0, "touching at the end");
}

#[test]
fn a_circle_sweeps_round_a_corner() {
    // Diagonal at the top-left corner: the rounded corner, not the grown
    // box's square one, so the hit is later and its normal diagonal.
    let ball = Circle::new(v(-10.0, -10.0), 2.0);
    let hit = ball.sweep_aabb(v(10.0, 10.0), &unit()).unwrap();
    let square = 8.0 / 10.0;
    assert!(hit.t > square, "{hit:?}");
    let s = std::f32::consts::FRAC_1_SQRT_2;
    assert!(close(hit.normal, v(-s, -s)), "{hit:?}");
    let at = ball.center + v(10.0, 10.0) * hit.t;
    assert!((at.distance(v(0.0, 0.0)) - 2.0).abs() < 1e-4, "touching the corner: {at}");
    // Straight down 1.9 px left of the box: into the grown box's square
    // corner, and within reach of the rounded one.
    let near = Circle::new(v(-1.9, -10.0), 2.0).sweep_aabb(v(0.0, 20.0), &unit()).unwrap();
    assert!(near.normal.x < 0.0 && near.normal.y < 0.0, "{near:?}");
    // Diagonally across the square corner, 2.55 px from the box's corner:
    // inside the grown box's square, outside the rounded shape.
    let skim = Circle::new(v(-10.0, 6.4), 2.0).sweep_aabb(v(20.0, -20.0), &unit());
    assert_eq!(skim, None, "the square corner is crossed without touching");
}

#[test]
fn overlapping_sweeps_hit_at_once_only_going_in() {
    let ball = Circle::new(v(-1.0, 5.0), 2.0);
    assert_eq!(ball.sweep_aabb(v(5.0, 0.0), &unit()), Some(Hit { t: 0.0, normal: Vec2::NEG_X }));
    assert_eq!(ball.sweep_aabb(v(-5.0, 0.0), &unit()), None, "can leave");
    assert_eq!(ball.sweep_aabb(v(0.0, 5.0), &unit()), None, "sliding along isn't going in");
    // Touching (as after a hit) and moving away again.
    let touching = Circle::new(v(-2.0, 5.0), 2.0);
    assert_eq!(touching.sweep_aabb(v(-1.0, 1.0), &unit()), None);
    assert_eq!(touching.sweep_aabb(v(1.0, 0.0), &unit()), Some(Hit { t: 0.0, normal: Vec2::NEG_X }));
}

#[test]
fn circles_sweep_into_circles() {
    let ball = Circle::new(v(0.0, 0.0), 1.0);
    let post = Circle::new(v(10.0, 0.0), 1.0);
    assert_eq!(ball.sweep_circle(v(16.0, 0.0), &post), Some(Hit { t: 0.5, normal: Vec2::NEG_X }));
    assert_eq!(ball.sweep_circle(v(16.0, 2.0), &post).map(|h| h.t < 0.6), Some(true));
    assert_eq!(ball.sweep_circle(v(16.0, 4.0), &post), None, "passes by");
    assert_eq!(ball.sweep_circle(v(-16.0, 0.0), &post), None);
    let inside = Circle::new(v(9.0, 0.0), 1.0);
    assert_eq!(inside.sweep_circle(v(1.0, 0.0), &post), Some(Hit { t: 0.0, normal: Vec2::NEG_X }));
    assert_eq!(inside.sweep_circle(v(-1.0, 0.0), &post), None);
}

#[test]
fn boxes_sweep_into_boxes() {
    let crate_ = Aabb::from_center(v(10.0, -20.0), v(5.0, 5.0));
    let floor = Aabb::new(v(0.0, 0.0), v(100.0, 10.0));
    assert_eq!(crate_.sweep(v(0.0, 30.0), &floor), Some(Hit { t: 0.5, normal: Vec2::NEG_Y }));
    assert_eq!(crate_.sweep(v(0.0, -30.0), &floor), None);
    // Exactly onto the corner: landing on top wins.
    let corner = Aabb::from_center(v(-10.0, -10.0), v(5.0, 5.0)).sweep(v(10.0, 10.0), &floor);
    assert_eq!(corner, Some(Hit { t: 0.5, normal: Vec2::NEG_Y }));
    // A box resting on the floor slides along it freely.
    let resting = Aabb::from_center(v(10.0, -5.0), v(5.0, 5.0));
    assert_eq!(resting.sweep(v(20.0, 0.0), &floor), None);
    assert_eq!(resting.sweep(v(0.0, 1.0), &floor), Some(Hit { t: 0.0, normal: Vec2::NEG_Y }));
}

#[test]
fn the_first_hit_is_the_earliest_and_the_first_listed_on_a_tie() {
    let ball = Circle::new(v(0.0, 0.0), 1.0);
    let walls = [
        ("far", Collider::aabb(v(20.0, -5.0), v(30.0, 5.0))),
        ("near", Collider::aabb(v(10.0, -5.0), v(12.0, 5.0))),
        ("also near", Collider::aabb(v(10.0, 5.0), v(12.0, -5.0))),
        ("post", Collider::circle(v(0.0, 30.0), 1.0)),
    ];
    let (key, hit) = first_hit(ball, v(40.0, 0.0), walls).unwrap();
    assert_eq!((key, hit.t), ("near", 9.0 / 40.0));
    assert_eq!(first_hit(ball, v(0.0, -40.0), walls), None);
    assert_eq!(first_hit(ball, v(0.0, 40.0), walls).map(|(k, _)| k), Some("post"));
}

#[test]
fn reflecting_mirrors_across_the_surface() {
    assert_eq!(reflect(v(3.0, 4.0), Vec2::NEG_Y), v(3.0, -4.0));
    assert_eq!(reflect(v(3.0, 4.0), Vec2::X), v(-3.0, 4.0));
}

fn point() -> impl Strategy<Value = Vec2> {
    (-60.0f32..60.0, -60.0f32..60.0).prop_map(|(x, y)| v(x, y))
}

fn shape() -> impl Strategy<Value = Collider> {
    prop_oneof![
        (point(), 0.5f32..20.0).prop_map(|(c, r)| Collider::circle(c, r)),
        (point(), point()).prop_map(|(a, b)| Collider::aabb(a, a + (b - a).abs().max(Vec2::splat(0.5)))),
    ]
}

/// How deep a circle is in a collider (0 when apart).
fn depth(circle: Circle, collider: &Collider) -> f32 {
    circle.contact(collider).map_or(0.0, |c| c.depth)
}

proptest! {
    /// Moved to a hit, a circle only touches (give or take rounding).
    #[test]
    fn sweeps_stop_at_the_surface(c in point(), r in 0.5f32..10.0, motion in point(), shape in shape()) {
        let ball = Circle::new(c, r);
        prop_assume!(!ball.overlaps(&shape));
        if let Some(hit) = ball.sweep(motion, &shape) {
            prop_assert!((0.0..=1.0).contains(&hit.t));
            prop_assert!((hit.normal.length() - 1.0).abs() < 1e-4);
            prop_assert!(motion.dot(hit.normal) < 1e-3, "the motion meets the surface: {hit:?}");
            let moved = Circle::new(c + motion * hit.t, r);
            prop_assert!(depth(moved, &shape) < 1e-3, "{hit:?}");
            let reach = Circle::new(moved.center, r + 1e-3);
            prop_assert!(reach.overlaps(&shape), "touching, not short of it: {hit:?}");
        }
    }

    /// No hit means no overlap anywhere along the way: nothing tunnels.
    #[test]
    fn missing_sweeps_never_pass_through(c in point(), r in 0.5f32..10.0, motion in point(), shape in shape()) {
        let ball = Circle::new(c, r);
        prop_assume!(!ball.overlaps(&shape));
        if ball.sweep(motion, &shape).is_none() {
            for step in 0..=64 {
                let moved = Circle::new(c + motion * (step as f32 / 64.0), r);
                prop_assert!(depth(moved, &shape) < 1e-3, "overlaps at step {step}");
            }
        }
    }

    /// A hit is the first overlap: just before it there's none.
    #[test]
    fn hits_are_not_late(c in point(), r in 0.5f32..10.0, motion in point(), shape in shape()) {
        let ball = Circle::new(c, r);
        prop_assume!(!ball.overlaps(&shape));
        let hit = ball.sweep(motion, &shape);
        let first_overlap = (0..=256).map(|s| s as f32 / 256.0)
            .find(|&t| depth(Circle::new(c + motion * t, r), &shape) > 1e-2);
        if let Some(t) = first_overlap {
            prop_assert!(hit.is_some_and(|h| h.t <= t), "overlaps at {t} but {hit:?}");
        }
    }

    /// Same question, same bits.
    #[test]
    fn sweeps_are_repeatable(c in point(), r in 0.5f32..10.0, motion in point(), shape in shape()) {
        let ball = Circle::new(c, r);
        let bits = |h: Option<Hit>| h.map(|h| (h.t.to_bits(), h.normal.x.to_bits(), h.normal.y.to_bits()));
        prop_assert_eq!(bits(ball.sweep(motion, &shape)), bits(ball.sweep(motion, &shape)));
    }
}
