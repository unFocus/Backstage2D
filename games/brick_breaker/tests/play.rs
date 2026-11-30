//! The game played through `step` with scripted input, as the player runs
//! it: no window, exact ticks.

use backstage_core::input::Key;
use backstage_core::{
    Handle, InputEvent, InputFrame, InputState, Project, Property, Value, Vec2, World, game, step,
};
use brick_breaker::project::layout::*;
use brick_breaker::*;

/// A game in progress, and the input that drives it.
struct Session {
    project: Project,
    world: World,
    game: BrickBreaker,
    keys: InputState,
}

impl Session {
    fn new() -> Self {
        let project = project();
        let mut game = BrickBreaker::default();
        let world = game::start(&project, &mut game);
        Session { project, world, game, keys: InputState::default() }
    }

    fn tick_with(&mut self, events: &[InputEvent]) -> InputFrame {
        for &e in events {
            self.keys.apply(e);
        }
        let frame = self.keys.take_frame();
        step(&self.project, &mut self.world, &mut self.game, &frame);
        frame
    }

    fn ticks(&mut self, n: u32) {
        for _ in 0..n {
            self.tick_with(&[]);
        }
    }

    /// Presses and releases a key over two ticks.
    fn tap(&mut self, key: Key) {
        self.tick_with(&[InputEvent::KeyDown(key)]);
        self.tick_with(&[InputEvent::KeyUp(key)]);
    }

    fn scene(&self) -> &str {
        let id = self.world.scene().unwrap();
        &self.project.director.states[&id].name
    }

    fn placed_x(&self, handle: Option<Handle>) -> f32 {
        match self.world.placement_override(handle.unwrap(), Property::X) {
            Some(Value::Number(x)) => x,
            other => panic!("no x override: {other:?}"),
        }
    }

    /// Ticks until the ball is lost (it's served again), at most `limit`.
    fn until_served(&mut self, limit: u32) -> u32 {
        for n in 1..=limit {
            self.ticks(1);
            if self.game.serving {
                return n;
            }
        }
        panic!("the ball wasn't lost within {limit} ticks");
    }
}

fn started() -> Session {
    let mut s = Session::new();
    assert_eq!(s.scene(), "Title");
    s.tap(Key::Enter);
    assert_eq!(s.scene(), "Play");
    s
}

#[test]
fn entering_play_serves_without_launching() {
    let s = started();
    assert!(s.game.serving, "the Enter that started the game doesn't also launch");
    assert_eq!(s.game.lives, 3);
    assert_eq!(s.game.handles.bricks.len(), ROWS * COLUMNS);
    assert_eq!(s.game.handles.lives.len(), 3);
    assert_eq!(s.game.ball, serve_point(STAGE_W / 2.0));
}

#[test]
fn the_paddle_moves_on_keys_and_stops_at_the_wall_carrying_the_ball() {
    let mut s = started();
    s.tick_with(&[InputEvent::KeyDown(Key::ArrowRight)]);
    s.ticks(9);
    let moved = PADDLE_SPEED * 10.0 / 60.0;
    assert!((s.game.paddle_x - (STAGE_W / 2.0 + moved)).abs() < 1e-3, "{}", s.game.paddle_x);
    assert_eq!(s.placed_x(s.game.handles.paddle), s.game.paddle_x, "the paddle instance follows");
    s.ticks(60);
    assert_eq!(s.game.paddle_x, RIGHT - PADDLE_HALF_W, "clamped to the wall");
    assert_eq!(s.placed_x(s.game.handles.ball), RIGHT - PADDLE_HALF_W, "the served ball rides along");
    s.tick_with(&[InputEvent::KeyUp(Key::ArrowRight), InputEvent::KeyDown(Key::KeyA)]);
    assert!(s.game.paddle_x < RIGHT - PADDLE_HALF_W, "A moves left");
}

#[test]
fn the_paddle_follows_the_pointer_when_it_moves() {
    let mut s = started();
    s.tick_with(&[InputEvent::PointerMoved(Vec2::new(100.0, 200.0))]);
    assert_eq!(s.game.paddle_x, 100.0);
    s.tick_with(&[InputEvent::KeyDown(Key::ArrowRight)]);
    assert!(s.game.paddle_x > 100.0, "keys still work while the pointer rests");
    s.tick_with(&[InputEvent::PointerMoved(Vec2::new(-50.0, 0.0))]);
    assert_eq!(s.game.paddle_x, LEFT + PADDLE_HALF_W, "clamped");
}

#[test]
fn a_launched_ball_bounces_off_the_walls_and_is_lost_at_the_bottom() {
    let mut s = started();
    s.tap(Key::ArrowUp);
    assert!(!s.game.serving);
    let (mut hit_right, mut hit_top) = (false, false);
    while !s.game.serving {
        s.ticks(1);
        let b = s.game.ball;
        assert!(b.x - BALL_R >= LEFT - 1e-3 && b.x + BALL_R <= RIGHT + 1e-3, "inside the walls: {b}");
        assert!(b.y - BALL_R >= TOP - 1e-3, "below the top wall: {b}");
        hit_right |= s.game.velocity.x < 0.0;
        hit_top |= s.game.velocity.y > 0.0;
        assert!(s.world.ticks() < 1200, "the ball never fell");
    }
    assert!(hit_right && hit_top, "it bounced off the right wall and the top");
    assert_eq!(s.game.lives, 2);
    let hidden = s.world.placement_override(s.game.handles.lives[2], Property::Visible);
    assert_eq!(hidden, Some(Value::Bool(false)), "the third life marker goes");
    assert_eq!(s.game.ball, serve_point(s.game.paddle_x), "served again");
    let shown =
        s.world.looking_ahead(&s.project, backstage_core::Time::from_flicks(s.project.tick().flicks() / 2));
    let ball = s.game.handles.ball.unwrap();
    assert_eq!(
        shown.placement_override(ball, Property::Y),
        Some(Value::Number(s.game.ball.y)),
        "snapped back"
    );
}

#[test]
fn losing_the_last_ball_goes_back_to_the_title() {
    let mut s = started();
    for lives in [2, 1, 0] {
        s.tap(Key::ArrowUp);
        s.until_served(1200);
        assert_eq!(s.game.lives, lives);
    }
    assert_eq!(s.scene(), "Play", "the director takes `lost` next tick");
    s.ticks(1);
    assert_eq!(s.scene(), "Title");
    assert_eq!(s.game.handles, Handles::default());
    s.tap(Key::Enter);
    assert_eq!((s.scene(), s.game.lives), ("Play", 3), "and a new game starts");
}

#[test]
fn the_same_inputs_give_the_same_game() {
    let play = || {
        let mut s = started();
        s.tick_with(&[InputEvent::KeyDown(Key::ArrowLeft)]);
        s.ticks(20);
        s.tick_with(&[InputEvent::KeyUp(Key::ArrowLeft), InputEvent::KeyDown(Key::ArrowUp)]);
        s.tick_with(&[InputEvent::PointerMoved(Vec2::new(300.0, 10.0)), InputEvent::KeyUp(Key::ArrowUp)]);
        s.ticks(200);
        (s.world, s.game)
    };
    let (world, game) = play();
    assert_eq!(play(), (world.clone(), game.clone()));
    let text = ron::to_string(&(&world, &game)).unwrap();
    assert_eq!(ron::from_str::<(World, BrickBreaker)>(&text).unwrap(), (world, game), "and it serializes");
}
