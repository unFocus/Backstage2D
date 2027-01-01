//! The guide that Add Game Code leaves for coding agents (`guide.md`, which
//! becomes the project's `AGENTS.md`). Each of its Rust examples is here
//! too, word for word, so it compiles and does what the guide says.

use backstage_core::collide::{Circle, Collider, first_hit, reflect};
use backstage_core::input::Key;
use backstage_core::{
    Binding, ClockDef, ClockId, Cx, Game, Handle, InputFrame, NoGame, Node, NodeId, NodeKind, PointerButton,
    Project, Property, Props, Rate, Time, Value, Vec2, World, evaluate, sample, step,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

const GUIDE: &str = include_str!("../guide.md");

/// Where the guide's test has its project, this has a sample.
const PROJECT: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../samples/scenes.bs2d");

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MyGame {
    ball: Option<Handle>,
    velocity: Vec2,
}

impl Game for MyGame {
    fn scene_started(&mut self, cx: &mut Cx) {
        self.ball = cx.find("ball");
        self.velocity = Vec2::new(200.0, 0.0);
        if self.ball.is_none() {
            eprintln!("no instance named \"ball\" in {:?}", cx.scene());
        }
    }

    fn tick(&mut self, cx: &mut Cx) {
        let Some(ball) = self.ball else { return };
        let dt = cx.dt().as_secs_f64() as f32;
        let x = cx.number(ball, Property::X).unwrap_or(0.0);
        let y = cx.number(ball, Property::Y).unwrap_or(0.0);
        cx.set_position(ball, x + self.velocity.x * dt, y + self.velocity.y * dt);
    }
}

fn hide(cx: &mut Cx, handle: Handle) {
    cx.set(handle, Property::Visible, Value::Bool(false));
}

fn show_at(cx: &mut Cx, handle: Handle, x: f32, y: f32) {
    cx.set(handle, Property::Visible, Value::Bool(true));
    cx.set_position(handle, x, y);
    // It jumped there: don't draw it sliding over.
    cx.snap(handle);
}

#[derive(Default)]
struct BrickScan {
    bricks: Vec<(Handle, String, bool, f32, f32)>,
}

impl BrickScan {
    fn scene_started(&mut self, cx: &mut Cx) {
        let Some(root) = cx.root() else { return };
        for brick in cx.children_in(root, "bricks") {
            let kind = cx.composition_name(brick).unwrap_or("");
            let wide = cx.has_tag(brick, "wide");
            let x = cx.number(brick, Property::X).unwrap_or(0.0);
            let y = cx.number(brick, Property::Y).unwrap_or(0.0);
            self.bricks.push((brick, kind.to_owned(), wide, x, y));
        }
    }
}

/// Left is -1, right 1, and both or neither 0.
fn steering(cx: &Cx) -> f32 {
    let held = |key| f32::from(cx.input().key_held(key));
    held(Key::ArrowRight) - held(Key::ArrowLeft)
}

/// Whether the space bar or the pointer's button went down on this tick.
fn fired(cx: &Cx) -> bool {
    let pressed = &cx.input().pressed;
    pressed.contains(&Binding::Key(Key::Space)) || pressed.contains(&Binding::Pointer(PointerButton::Primary))
}

fn follow_pointer(cx: &mut Cx, paddle: Handle) {
    if let Some(pointer) = cx.input().pointer() {
        cx.set_number(paddle, Property::X, pointer.x);
    }
}

fn fall(cx: &mut Cx, drop: Handle, speed: f32) {
    let dt = cx.clock_dt("play").unwrap_or(Time::ZERO).as_secs_f64() as f32;
    let y = cx.number(drop, Property::Y).unwrap_or(0.0);
    cx.set_number(drop, Property::Y, y + speed * dt);
}

fn big_hit(cx: &mut Cx) {
    cx.hit_stop("play", Time::from_ratio(1, 10));
    cx.shake(6.0, Time::from_ratio(3, 10));
}

fn slow_motion(cx: &mut Cx) {
    let half = Rate::new(1, 2).unwrap();
    cx.ramp_clock_rate("play", half, Time::from_ratio(1, 4));
}

/// Moves `ball` for `dt` seconds, bouncing off `walls`.
fn bounce(ball: &mut Circle, velocity: &mut Vec2, walls: &[Collider], dt: f32) {
    let mut left = dt;
    for _ in 0..4 {
        let motion = *velocity * left;
        let Some((_, hit)) = first_hit(*ball, motion, walls.iter().copied().enumerate()) else {
            ball.center += motion;
            return;
        };
        ball.center += motion * hit.t;
        *velocity = reflect(*velocity, hit.normal);
        left *= 1.0 - hit.t;
    }
}

#[test]
fn the_ball_moves() {
    let project = backstage_core::load(PROJECT.as_ref()).unwrap();
    let mut game = MyGame::default();
    let mut world = backstage_core::game::start(&project, &mut game);
    let ball = game.ball.unwrap();
    let x = |world: &mut World| {
        Cx::new(&project, world, &InputFrame::default()).number(ball, Property::X).unwrap()
    };
    let before = x(&mut world);
    for _ in 0..60 {
        step(&project, &mut world, &mut game, &InputFrame::default());
    }
    assert!(x(&mut world) > before);
}

/// Runs `test` on the sample's title scene, with a `play` clock.
fn with_ball(test: impl Fn(&mut Cx, Handle)) -> World {
    let mut project = sample::scenes();
    project.clocks.insert(ClockId::new(), ClockDef::new("play"));
    let mut world = backstage_core::game::start(&project, &mut NoGame);
    step(&project, &mut world, &mut NoGame, &InputFrame::default());
    let input = InputFrame {
        held: [Binding::Key(Key::ArrowRight)].into(),
        pressed: [Binding::Key(Key::Space)].into(),
        pointer: Some(Vec2::new(12.0, 34.0)),
        ..InputFrame::default()
    };
    let mut cx = Cx::new(&project, &mut world, &input);
    let ball = cx.find("ball").unwrap();
    test(&mut cx, ball);
    world
}

#[test]
fn the_small_examples_work() {
    with_ball(|cx, ball| {
        hide(cx, ball);
        assert_eq!(cx.get(ball, Property::Visible), Some(Value::Bool(false)));
        show_at(cx, ball, 1.0, 2.0);
        assert_eq!(cx.get(ball, Property::Visible), Some(Value::Bool(true)));
        assert_eq!(cx.number(ball, Property::Y), Some(2.0));
        fall(cx, ball, 60.0);
        assert!(cx.number(ball, Property::Y) > Some(2.5));
        follow_pointer(cx, ball);
        assert_eq!(cx.number(ball, Property::X), Some(12.0));
        big_hit(cx);
        slow_motion(cx);
        assert_eq!((steering(cx), fired(cx)), (1.0, true));
        let mut scan = BrickScan::default();
        scan.scene_started(cx);
        assert!(scan.bricks.is_empty());
    });
    // Off a wall 5 pixels to the right, and as far again back.
    let (mut ball, mut velocity) = (Circle::new(Vec2::ZERO, 1.0), Vec2::new(10.0, 0.0));
    let wall = Collider::aabb(Vec2::new(6.0, -10.0), Vec2::new(8.0, 10.0));
    bounce(&mut ball, &mut velocity, &[wall], 1.0);
    assert!(ball.center.x.abs() < 1e-3 && velocity.x == -10.0, "{ball:?} {velocity:?}");
}

/// What the guide says of handles: despawned, one goes stale, and the same
/// name brings another.
#[test]
fn handles_go_stale_as_the_guide_says() {
    with_ball(|cx, ball| {
        assert!(cx.despawn(ball) && !cx.exists(ball));
        assert!(!cx.set_number(ball, Property::X, 1.0) && cx.number(ball, Property::X).is_none());
        let again = cx.spawn(cx.root().unwrap(), "ball").unwrap();
        assert!(cx.exists(again) && cx.find("ball") == Some(again));
        assert!(!cx.play_sound("no such sound"));
    });
}

/// What's drawn of `project` after `change` and some ticks, by position.
fn drawn(project: &Project, change: impl Fn(&mut Cx)) -> Vec<String> {
    let mut world = backstage_core::game::start(project, &mut NoGame);
    change(&mut Cx::new(project, &mut world, &InputFrame::default()));
    for _ in 0..10 {
        step(project, &mut world, &mut NoGame, &InputFrame::default());
    }
    let scene = evaluate(project, &world, Time::ZERO);
    scene.items.iter().map(|item| format!("{:?}", item.transform)).collect()
}

/// The guide's warnings are true of the engine. If one of these fails, the
/// engine got better: change the guide.
#[test]
fn the_warnings_in_the_guide_hold() {
    let scenes = sample::scenes();
    let before = drawn(&scenes, |_| {});
    let despawned = drawn(&scenes, |cx| assert!(cx.despawn(cx.find("ball").unwrap())));
    assert_eq!(despawned.len(), before.len(), "a despawned instance is still drawn");
    let hidden = drawn(&scenes, |cx| hide(cx, cx.find("ball").unwrap()));
    assert!(hidden.len() < before.len());
    with_ball(|cx, ball| {
        cx.set_number(ball, Property::X, 7.0);
        cx.despawn(ball);
        let again = cx.spawn(cx.root().unwrap(), "ball").unwrap();
        assert_eq!(cx.number(again, Property::X), Some(7.0), "the placement keeps what code set");
    });

    let bounce = sample::bounce();
    let play =
        |name: &'static str| drawn(&bounce, move |cx| assert!(cx.play(cx.find(name).unwrap(), "squash")));
    assert_ne!(play("free ball"), drawn(&bounce, |_| {}));
    assert_eq!(play("synced ball"), drawn(&bounce, |_| {}), "one in step doesn't change");

    // In a group moved by 100, 50 is drawn where 150 is without it.
    let at = |x: f32| move |cx: &mut Cx| assert!(cx.set_number(cx.find("ball").unwrap(), Property::X, x));
    let mut grouped = scenes.clone();
    let home = grouped.home();
    let title = grouped.compositions.get_mut(&home).unwrap();
    let (ball, group) = (title.node_named("ball").unwrap(), NodeId::new());
    let root = title.nodes.get_mut(&title.root).unwrap();
    for child in root.children.iter_mut().filter(|child| **child == ball) {
        *child = group;
    }
    let node = Node::new("group", NodeKind::Group).with_children(vec![ball]);
    title.nodes.insert(group, node.with_rest(Props::at(100.0, 0.0)));
    assert_eq!(drawn(&grouped, at(50.0)), drawn(&scenes, at(150.0)));
}

#[test]
fn every_example_in_the_guide_is_compiled_here() {
    let squeezed = |text: &str| text.split_whitespace().collect::<String>();
    let here = squeezed(include_str!("guide.rs"));
    let examples: Vec<_> = GUIDE.split("```rust\n").skip(1).map(|e| e.split("```").next().unwrap()).collect();
    assert!(examples.len() >= 6, "{}", examples.len());
    for example in examples {
        let example = example.replace("env!(\"CARGO_MANIFEST_DIR\")", "PROJECT");
        for part in example.split("\n\n") {
            assert!(here.contains(&squeezed(part)), "not in guide.rs:\n{part}");
        }
    }
}

/// The guide names every method of `Cx`, and none that isn't one.
#[test]
fn the_guide_covers_the_engine_api() {
    let engine = include_str!("../../../crates/backstage_core/src/game.rs");
    let api = engine.split("impl<'a> Cx<'a> {").nth(1).unwrap().split("\n}\n").next().unwrap();
    let word = |text: &str| -> String {
        text.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').collect()
    };
    let methods: BTreeSet<_> = api.split("    pub fn ").skip(1).map(word).collect();
    let named: BTreeSet<_> = GUIDE.split("cx.").skip(1).map(word).collect();
    assert_eq!(named.difference(&methods).collect::<Vec<_>>(), Vec::<&String>::new(), "no such method");
    // For tools and tests, not for games.
    let left_out = ["new", "project", "world"].map(str::to_owned).into();
    let missing: Vec<_> = methods.difference(&named).filter(|m| !BTreeSet::contains(&left_out, *m)).collect();
    assert_eq!(missing, Vec::<&String>::new(), "not in the guide");
}
