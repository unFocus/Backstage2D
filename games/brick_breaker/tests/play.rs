//! The game played through `step` with scripted input, as the player runs
//! it: no window, exact ticks.

use backstage_core::input::Key;
use backstage_core::{
    Handle, InputEvent, InputFrame, InputState, Project, Property, Value, Vec2, World, game, step,
};
use brick_breaker::project::layout::*;
use brick_breaker::project::{Power, brick_comp};
use brick_breaker::*;

/// A game in progress, and the input that drives it.
struct Session {
    project: Project,
    world: World,
    game: BrickBreaker,
    keys: InputState,
    /// Each sound played, by name, with its tick.
    heard: Vec<(u64, String)>,
}

impl Session {
    fn new() -> Self {
        let project = project();
        let mut game = BrickBreaker::default();
        let world = game::start(&project, &mut game);
        Session { project, world, game, keys: InputState::default(), heard: Vec::new() }
    }

    fn tick_with(&mut self, events: &[InputEvent]) -> InputFrame {
        for &e in events {
            self.keys.apply(e);
        }
        let frame = self.keys.take_frame();
        step(&self.project, &mut self.world, &mut self.game, &frame);
        let tick = self.world.ticks() - 1;
        for id in self.world.sounds_played() {
            self.heard.push((tick, self.project.sounds[id].name.clone()));
        }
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

/// A game in play with the ball set going from `at` at `velocity`.
fn in_flight(at: Vec2, velocity: Vec2) -> Session {
    let mut s = started();
    s.game.serving = false;
    s.game.ball = at;
    s.game.velocity = velocity;
    s
}

/// Ticks until `done`, at most `limit` times.
fn until(s: &mut Session, limit: u32, done: impl Fn(&BrickBreaker) -> bool) {
    for _ in 0..limit {
        s.ticks(1);
        if done(&s.game) {
            return;
        }
    }
    panic!("not within {limit} ticks: {:?}", (s.game.ball, s.game.velocity));
}

fn hidden(s: &Session, handle: Handle) -> bool {
    s.world.placement_override(handle, Property::Visible) == Some(Value::Bool(false))
}

/// Whether brick `handle` is playing its `break` clip, waiting to be hidden.
fn breaking(s: &Session, handle: Handle) -> bool {
    s.game.breaking.iter().any(|b| b.handle == handle)
}

/// Plays the clips out: ticks past every break, so broken bricks are hidden.
fn after_breaks(s: &mut Session) {
    let ticks = project::BREAK_LENGTH.flicks() / s.project.tick().flicks();
    s.ticks(ticks as u32);
    assert!(s.game.breaking.is_empty());
}

fn started() -> Session {
    let mut s = Session::new();
    assert_eq!(s.scene(), "Title");
    s.tap(Key::Enter);
    assert_eq!(s.scene(), "Solas");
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
fn losing_the_last_ball_ends_the_game_and_enter_goes_back_to_the_title() {
    let mut s = started();
    s.game.score = 12;
    for lives in [2, 1, 0] {
        s.tap(Key::ArrowUp);
        s.until_served(1200);
        assert_eq!(s.game.lives, lives);
    }
    assert_eq!(s.scene(), "Solas", "the director takes `lost` next tick");
    s.ticks(1);
    assert_eq!(s.scene(), "Over");
    assert_eq!(s.game.handles, Handles::default());
    assert_eq!(text_shown(&s, project::ids::OVER, "headline"), "Game over");
    assert!(s.game.score >= 12, "kept, with what broke on the way");
    assert_eq!(text_shown(&s, project::ids::OVER, "score"), project::score_text(s.game.score));
    s.tap(Key::Enter);
    assert_eq!(s.scene(), "Title");
    s.tap(Key::Enter);
    assert_eq!((s.scene(), s.game.lives), ("Solas", 3), "and a new game starts");
}

/// Breaks every brick of the level in play: all but its lowest glass one
/// are taken off the board, and the ball is sent up into that.
fn break_the_last_brick(s: &mut Session) {
    let last = *s.game.standing.iter().rev().find(|b| b.kind == project::Kind::Glass).expect("a glass brick");
    s.game.standing.retain(|b| *b == last);
    let under = brick_box(last.row, last.column);
    s.game.serving = false;
    s.game.ball = Vec2::new(under.center().x, under.max.y + 40.0);
    s.game.velocity = Vec2::new(0.0, -300.0);
    until(s, 60, |g| g.cleared);
}

/// How many ticks a cleared level stays.
fn hold_ticks(s: &Session) -> u32 {
    (project::CLEAR_HOLD.flicks() / s.project.tick().flicks()) as u32
}

#[test]
fn breaking_the_last_brick_clears_the_level() {
    let mut s = started();
    s.game.score = 20;
    break_the_last_brick(&mut s);
    assert!(s.game.standing.is_empty());
    assert_eq!(s.game.score, 21);
    assert_eq!(s.game.velocity, Vec2::ZERO, "the ball stops");
    assert_eq!(names(&s.heard).last(), Some(&"cleared"));
    assert_eq!(s.game.clear_left, Some(project::CLEAR_HOLD));
}

/// A cleared level stays a moment, then the next starts with fresh bricks
/// laid out its way, keeping the score and the lives (the spent markers
/// hidden).
#[test]
fn clearing_a_level_holds_a_moment_then_starts_the_next() {
    let mut s = started();
    s.game.lives = 2;
    break_the_last_brick(&mut s);
    let (score, ball) = (s.game.score, s.game.ball);
    s.ticks(hold_ticks(&s));
    assert_eq!(s.scene(), "Solas", "still, for the hold");
    assert_eq!(s.game.ball, ball, "the ball stayed put");
    s.ticks(1);
    assert_eq!(s.scene(), "Muir");
    assert_eq!(s.game.level, 1);
    assert!(!s.game.cleared && s.game.serving);
    assert_eq!((s.game.score, s.game.lives), (score, 2), "carried on");
    assert_eq!(score_shown(&s), project::score_text(score));
    let laid: Vec<_> = s.game.standing.iter().map(|b| (b.row, b.column, b.kind)).collect();
    assert_eq!(laid, project::level_kinds(1), "the gate, all standing");
    assert!(laid.len() < ROWS * COLUMNS, "with gaps");
    let markers = &s.game.handles.lives;
    assert_eq!(markers.len(), LIVES as usize);
    assert!(!hidden(&s, markers[0]) && !hidden(&s, markers[1]));
    assert!(hidden(&s, markers[2]), "the spent life's marker is gone");
    // Its tech bricks are Muir's own.
    let tech = s.game.standing.iter().find(|b| b.kind == project::Kind::Tech).unwrap();
    assert_eq!(s.world.get(tech.handle).unwrap().comp, project::ids::TECH_MUIR);
}

#[test]
fn clearing_the_last_level_ends_on_over_cleared() {
    let mut s = started();
    for (n, next) in [(0, "Muir"), (1, "Tine"), (2, "Over")] {
        assert_eq!(s.game.level, n);
        break_the_last_brick(&mut s);
        s.ticks(hold_ticks(&s) + 1);
        assert_eq!(s.scene(), next);
    }
    assert!(s.game.cleared);
    assert_eq!(s.game.score, 3, "a glass brick a level");
    assert_eq!(text_shown(&s, project::ids::OVER, "headline"), "Cleared!");
    assert_eq!(text_shown(&s, project::ids::OVER, "score"), project::score_text(3));
}

/// Losing the last ball on a later level ends the run; the next game starts
/// over at the first level.
#[test]
fn losing_on_a_later_level_ends_the_run() {
    let mut s = started();
    break_the_last_brick(&mut s);
    s.ticks(hold_ticks(&s) + 1);
    assert_eq!(s.scene(), "Muir");
    s.game.lives = 1;
    s.game.serving = false;
    s.game.ball = Vec2::new(STAGE_W / 2.0, STAGE_H + 50.0);
    s.game.velocity = Vec2::new(0.0, 100.0);
    s.ticks(2);
    assert_eq!(s.scene(), "Over");
    assert_eq!(text_shown(&s, project::ids::OVER, "headline"), "Game over");
    assert_eq!(text_shown(&s, project::ids::OVER, "score"), project::score_text(1));
    s.tap(Key::Enter);
    s.tap(Key::Enter);
    assert_eq!(s.scene(), "Solas");
    assert_eq!((s.game.level, s.game.score, s.game.lives), (0, 0, LIVES));
    assert!(s.game.handles.lives.iter().all(|&m| !hidden(&s, m)), "every marker back");
}

#[test]
fn the_over_scene_goes_back_to_the_title_after_six_seconds() {
    let mut s = started();
    s.game.lives = 1;
    s.game.serving = false;
    s.game.ball = Vec2::new(STAGE_W / 2.0, STAGE_H + 50.0);
    s.game.velocity = Vec2::new(0.0, 100.0);
    s.ticks(2);
    assert_eq!(s.scene(), "Over");
    s.ticks(359);
    assert_eq!(s.scene(), "Over", "still, a tick short of 6 s");
    s.ticks(1);
    assert_eq!(s.scene(), "Title");
}

#[test]
fn a_brick_hit_doesnt_pause_the_ball() {
    let (row, column) = (ROWS - 1, 3);
    let under = brick_box(row, column);
    let mut s = in_flight(Vec2::new(under.center().x, under.max.y + 40.0), Vec2::new(0.0, -300.0));
    until(&mut s, 60, |g| g.standing.len() < ROWS * COLUMNS);
    let ball = s.game.ball;
    s.ticks(1);
    assert!(s.game.ball.y > ball.y, "it moves on at once: {}", s.game.ball);
    assert_eq!(s.world.camera().shake, None, "and nothing shakes");
}

/// What a heavy hit uses: a hit-stop on the `play` clock freezes the
/// ball, the paddle, and input, while the music plays on.
#[test]
fn a_hit_stop_on_the_play_clock_freezes_the_field() {
    let mut s = in_flight(Vec2::new(STAGE_W / 2.0, 200.0), Vec2::new(0.0, -300.0));
    s.ticks(2);
    let three_ticks = backstage_core::Time::from_flicks(s.project.tick().flicks() * 3);
    assert!(s.world.hit_stop(project::PLAY_CLOCK_ID, three_ticks));
    // Game code sees it a tick later (it reads the clock's last advance).
    s.ticks(1);
    let (ball, paddle) = (s.game.ball, s.game.paddle_x);
    s.tick_with(&[InputEvent::KeyDown(Key::ArrowRight)]);
    s.tick_with(&[InputEvent::PointerMoved(Vec2::new(100.0, 300.0))]);
    s.ticks(1);
    assert_eq!((s.game.ball, s.game.paddle_x), (ball, paddle), "three still ticks");
    assert!(s.world.music().contains_key(&s.game.music.unwrap()), "the music plays on");
    s.ticks(1);
    assert!(s.game.ball.y < ball.y, "then the ball moves on: {}", s.game.ball);
    assert_eq!(s.game.paddle_x, 100.0 + PADDLE_SPEED / 60.0, "and the paddle catches up");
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
    assert!(game.standing.len() < ROWS * COLUMNS, "bricks broke along the way");
    assert_eq!(play(), (world.clone(), game.clone()));
    let text = ron::to_string(&(&world, &game)).unwrap();
    assert_eq!(ron::from_str::<(World, BrickBreaker)>(&text).unwrap(), (world, game), "and it serializes");
}

#[test]
fn the_paddle_sends_the_ball_back_up_aimed_by_where_it_hits() {
    let mid = STAGE_W / 2.0;
    let mut s = in_flight(Vec2::new(mid, PADDLE_Y - 60.0), Vec2::new(0.0, 300.0));
    until(&mut s, 60, |g| g.velocity.y < 0.0);
    assert!((s.game.velocity - Vec2::new(0.0, -300.0)).length() < 1e-3, "the middle: straight up");
    assert!(s.game.ball.y + BALL_R <= PADDLE_Y - PADDLE_HALF_H + 1e-3, "on top, not inside: {}", s.game.ball);

    let mut s = in_flight(Vec2::new(mid - 20.0, PADDLE_Y - 60.0), Vec2::new(100.0, 300.0));
    until(&mut s, 60, |g| g.velocity.y < 0.0);
    let v = s.game.velocity;
    assert!(v.x < 0.0, "the left part sends it left, whichever way it came: {v}");
    assert!((v.length() - Vec2::new(100.0, 300.0).length()).abs() < 1e-2, "at the same speed");

    let mut s = in_flight(Vec2::new(mid + PADDLE_HALF_W, PADDLE_Y - 60.0), Vec2::new(0.0, 300.0));
    until(&mut s, 60, |g| g.velocity.y < 0.0);
    let v = s.game.velocity;
    assert!((v.x / -v.y - PADDLE_SLOPE).abs() < 1e-3, "the end: the steepest: {v}");
}

#[test]
fn a_ball_past_the_paddle_still_falls() {
    let x = STAGE_W / 2.0 + PADDLE_HALF_W + BALL_R + 1.0;
    let mut s = in_flight(Vec2::new(x, PADDLE_Y - 60.0), Vec2::new(0.0, 300.0));
    s.until_served(120);
    assert_eq!(s.game.lives, 2);
}

#[test]
fn a_brick_hit_breaks_that_brick_and_turns_the_ball() {
    let (row, column) = (ROWS - 1, 3);
    let under = brick_box(row, column);
    let mut s = in_flight(Vec2::new(under.center().x, under.max.y + 40.0), Vec2::new(0.0, -300.0));
    until(&mut s, 60, |g| g.standing.len() < ROWS * COLUMNS);
    assert_eq!(s.game.standing.len(), ROWS * COLUMNS - 1, "one brick");
    let gone = s.game.handles.bricks[row * COLUMNS + column];
    assert!(breaking(&s, gone), "it's breaking");
    assert!(!s.game.standing.iter().any(|b| b.handle == gone));
    assert_eq!(s.game.velocity, Vec2::new(0.0, 300.0), "it bounces back down");
    assert!(s.game.ball.y - BALL_R >= under.max.y - 1e-3, "from under the brick: {}", s.game.ball);
    s.game.velocity = Vec2::ZERO;
    after_breaks(&mut s);
    assert!(hidden(&s, gone), "then hidden");
    assert_eq!(s.game.handles.bricks.iter().filter(|&&h| hidden(&s, h)).count(), 1, "and only it");
}

#[test]
fn a_ball_too_fast_to_see_still_hits_what_it_meets() {
    // 200 px a tick, past all five rows of bricks in one without sweeps.
    let under = brick_box(ROWS - 1, 6);
    let mut s = in_flight(Vec2::new(under.center().x, PADDLE_Y - 30.0), Vec2::new(0.0, -12_000.0));
    s.ticks(1);
    let broken: Vec<_> = s.game.handles.bricks.iter().filter(|&&h| breaking(&s, h)).collect();
    assert_eq!(
        broken,
        [&s.game.handles.bricks[(ROWS - 1) * COLUMNS + 6]],
        "the bottom brick, none behind it"
    );
    assert!(s.game.velocity.y > 0.0, "and turns there");
    assert!(s.game.ball.y - BALL_R > under.max.y, "{}", s.game.ball);

    // And down onto the paddle.
    let mut s = in_flight(Vec2::new(STAGE_W / 2.0, PADDLE_Y - 30.0), Vec2::new(0.0, 12_000.0));
    s.ticks(1);
    assert!(!s.game.serving && s.game.velocity.y < 0.0, "the paddle sends it back");
    assert!(s.game.ball.y < PADDLE_Y, "{}", s.game.ball);
}

/// The string text node `name` of the scene's composition `comp` shows.
fn text_shown(s: &Session, comp: backstage_core::CompId, name: &str) -> String {
    let scene = backstage_core::evaluate(&s.project, &s.world, backstage_core::Time::ZERO);
    let node = s.project.compositions[&comp].node_named(name).unwrap();
    let item = scene.items.iter().find(|i| i.node == node).unwrap_or_else(|| panic!("{name} isn't drawn"));
    match &item.content {
        backstage_core::DrawContent::Text { string, .. } => string.to_string(),
        other => panic!("{other:?}"),
    }
}

/// The string the level's `score` shows.
fn score_shown(s: &Session) -> String {
    text_shown(s, project::look(s.game.level).comp, "score")
}

/// A game in play with the column under brick `(row, column)` cleared, so
/// the ball can reach it from below.
fn column_open_to(row: usize, column: usize) -> Session {
    let mut s = started();
    s.game.standing.retain(|b| b.column != column || b.row <= row);
    s
}

/// Sends the ball straight up into brick `(row, column)` from below, and
/// ticks until it has bounced off.
fn shoot_up_at(s: &mut Session, row: usize, column: usize) {
    let under = brick_box(row, column);
    s.game.serving = false;
    s.game.ball = Vec2::new(under.center().x, under.max.y + 40.0);
    s.game.velocity = Vec2::new(0.0, -300.0);
    until(s, 60, |g| g.velocity.y > 0.0 || g.cleared);
}

fn brick_at(s: &Session, row: usize, column: usize) -> Option<Brick> {
    s.game.standing.iter().copied().find(|b| (b.row, b.column) == (row, column))
}

/// Whether brick `handle` shows its crack `n`.
fn cracked(s: &Session, handle: Handle, kind: project::Kind, n: u32) -> bool {
    let comp = &s.project.compositions[&brick_comp(kind, 0)];
    let node = comp.node_named(&format!("crack {n}")).unwrap();
    s.world.node_override(handle, node, Property::Visible) == Some(Value::Bool(true))
}

#[test]
fn a_stone_brick_cracks_on_the_first_hit_and_breaks_on_the_second() {
    let (row, column) = (3, 2);
    let mut s = column_open_to(row, column);
    let brick = brick_at(&s, row, column).unwrap();
    assert_eq!((brick.kind, brick.hits_left), (project::Kind::Stone, 2));
    s.heard.clear();
    shoot_up_at(&mut s, row, column);
    assert_eq!(brick_at(&s, row, column).map(|b| b.hits_left), Some(1), "still standing");
    assert!(cracked(&s, brick.handle, brick.kind, 1), "and cracked");
    assert!(!hidden(&s, brick.handle));
    assert_eq!((s.game.score, score_shown(&s)), (0, "Score 0".to_owned()), "a chip scores nothing");
    assert_eq!(names(&s.heard), ["chip"]);

    shoot_up_at(&mut s, row, column);
    assert_eq!(brick_at(&s, row, column), None, "broken");
    assert!(breaking(&s, brick.handle));
    assert_eq!((s.game.score, score_shown(&s)), (3, "Score 3".to_owned()));
    assert_eq!(names(&s.heard), ["chip", "brick"]);
    s.game.velocity = Vec2::ZERO;
    after_breaks(&mut s);
    assert!(hidden(&s, brick.handle));
}

#[test]
fn a_bronze_brick_takes_three_hits_and_cracks_twice() {
    let (row, column) = (1, 1);
    let mut s = column_open_to(row, column);
    let brick = brick_at(&s, row, column).unwrap();
    assert_eq!(brick.kind, project::Kind::Bronze);
    shoot_up_at(&mut s, row, column);
    assert!(cracked(&s, brick.handle, brick.kind, 1) && !cracked(&s, brick.handle, brick.kind, 2));
    shoot_up_at(&mut s, row, column);
    assert!(cracked(&s, brick.handle, brick.kind, 2), "the second crack");
    assert_eq!(brick_at(&s, row, column).map(|b| b.hits_left), Some(1));
    shoot_up_at(&mut s, row, column);
    assert_eq!(brick_at(&s, row, column), None);
    assert_eq!(s.game.score, 5);
}

#[test]
fn a_tech_brick_breaks_at_a_touch_and_sets_off_a_surge() {
    let (row, column) = (2, 2);
    let mut s = column_open_to(row, column);
    assert_eq!(brick_at(&s, row, column).unwrap().kind, project::Kind::Tech);
    s.heard.clear();
    shoot_up_at(&mut s, row, column);
    assert_eq!(brick_at(&s, row, column), None);
    assert_eq!((s.game.score, s.game.surges), (7, 1));
    assert_eq!(names(&s.heard), ["brick", "surge"]);
}

/// Solas's left bomb, with the column under it cleared.
fn under_the_bomb() -> (Session, Brick) {
    let (row, column) = (1, 2);
    let s = column_open_to(row, column);
    let bomb = brick_at(&s, row, column).unwrap();
    assert_eq!(bomb.kind, project::Kind::Bomb);
    (s, bomb)
}

#[test]
fn a_bomb_breaks_the_bricks_around_it_with_ceremony() {
    let (mut s, bomb) = under_the_bomb();
    let around: Vec<Brick> = neighbours(1, 2).into_iter().filter_map(|(r, c)| brick_at(&s, r, c)).collect();
    assert_eq!(around.len(), 7, "the brick under it was cleared to reach it");
    assert!(around.iter().any(|b| b.kind == project::Kind::Bronze), "three-hit bricks go too");
    s.heard.clear();
    shoot_up_at(&mut s, 1, 2);
    for b in around.iter().chain([&bomb]) {
        assert_eq!(brick_at(&s, b.row, b.column), None, "{b:?}");
        assert!(breaking(&s, b.handle), "{b:?} plays its break");
    }
    let points: u32 = around.iter().chain([&bomb]).map(|b| b.kind.points()).sum();
    assert_eq!(
        (s.game.score, s.game.blasts, s.game.surges),
        (points, 1, 1),
        "the tech brick beside it surges"
    );
    assert_eq!(score_shown(&s), project::score_text(points));
    assert_eq!(names(&s.heard), ["boom", "surge"]);
    // The screen shakes on real time while the field holds.
    let shake = s.world.camera().shake.expect("shaking");
    assert_eq!(shake.amplitude, project::SHAKE);
    assert_eq!(shake.clock, None);
    assert!(s.world.camera().offset != Vec2::ZERO);
    let ball = s.game.ball;
    let held = project::HEAVY_STOP.flicks() / s.project.tick().flicks();
    s.ticks(held as u32);
    assert_eq!(s.game.ball, ball, "held {held} ticks");
    s.ticks(1);
    assert!(s.game.ball.y > ball.y, "then on: {}", s.game.ball);
    let shake_ticks = project::SHAKE_FOR.flicks() / s.project.tick().flicks();
    s.ticks(shake_ticks as u32);
    assert_eq!(s.world.camera().view(), Vec2::ZERO, "the shake dies away");
}

#[test]
fn a_bomb_sets_off_a_bomb_beside_it() {
    let (mut s, _) = under_the_bomb();
    // Make the glass brick to its right a bomb too (only the rules see it).
    let i = s.game.standing.iter().position(|b| (b.row, b.column) == (1, 3)).unwrap();
    s.game.standing[i].kind = project::Kind::Bomb;
    shoot_up_at(&mut s, 1, 2);
    assert_eq!(s.game.blasts, 2);
    for (r, c) in neighbours(1, 3) {
        assert_eq!(brick_at(&s, r, c), None, "({r}, {c}): the second bomb's neighbours go too");
    }
    assert!(brick_at(&s, 0, 5).is_some(), "but no further");
    assert_eq!(s.world.camera().shake.unwrap().amplitude, project::SHAKE + project::SHAKE_PER_CHAIN);
    assert_eq!(names(&s.heard).iter().filter(|&&n| n == "boom").count(), 1, "one boom for the chain");
}

#[test]
fn every_brick_scores_by_its_kind() {
    use project::Kind::*;
    let scored: Vec<u32> = [Glass, Stone, Bronze, Tech, Bomb].iter().map(|k| k.points()).collect();
    assert_eq!(scored, [1, 3, 5, 7, 5]);
    let hits: Vec<u32> = [Glass, Stone, Bronze, Tech, Bomb].iter().map(|k| k.hits()).collect();
    assert_eq!(hits, [1, 2, 3, 1, 1]);
    // A glass brick on the bottom row breaks at once and scores 1.
    let mut s = started();
    shoot_up_at(&mut s, ROWS - 1, 8);
    assert_eq!(brick_at(&s, ROWS - 1, 8), None);
    assert_eq!(score_shown(&s), "Score 1");
}

#[test]
fn the_score_starts_over_with_each_game() {
    let mut s = started();
    s.game.score = 41;
    s.game.lives = 1;
    s.game.serving = false;
    s.game.ball = Vec2::new(STAGE_W / 2.0, STAGE_H + 50.0);
    s.game.velocity = Vec2::new(0.0, 100.0);
    s.ticks(2);
    assert_eq!(s.scene(), "Over");
    s.tap(Key::Enter);
    assert_eq!(s.scene(), "Title");
    s.tap(Key::Enter);
    assert_eq!(s.scene(), "Solas");
    assert_eq!((s.game.score, score_shown(&s)), (0, "Score 0".to_owned()));
}

fn names(heard: &[(u64, String)]) -> Vec<&str> {
    heard.iter().map(|(_, name)| name.as_str()).collect()
}

#[test]
fn launching_bouncing_breaking_and_losing_play_their_sounds() {
    let play = || {
        let mut s = started();
        s.heard.clear();
        s.tap(Key::ArrowUp);
        let launched = s.world.ticks() - 2;
        let mut broke = Vec::new();
        while !s.game.serving {
            let standing = s.game.standing.len();
            s.ticks(1);
            if s.game.standing.len() < standing {
                broke.push(s.world.ticks() - 1);
            }
            assert!(s.world.ticks() < 1200, "the ball never fell");
        }
        (s.heard, launched, broke, s.world.ticks() - 1)
    };
    let (heard, launched, broke, lost) = play();
    assert_eq!(heard.first(), Some(&(launched, "launch".to_owned())), "{heard:?}");
    assert_eq!(heard.last(), Some(&(lost, "lost".to_owned())));
    let names = names(&heard);
    assert!(names.contains(&"wall") && !broke.is_empty(), "{names:?}");
    for tick in broke {
        assert!(heard.contains(&(tick, "brick".to_owned())), "a brick broke at tick {tick} without a sound");
    }
    assert_eq!(play().0, heard, "the same inputs, the same sounds");
}

#[test]
fn the_paddle_sounds_when_the_ball_lands_on_it() {
    let mut s = in_flight(Vec2::new(200.0, PADDLE_Y - 60.0), Vec2::new(0.0, 300.0));
    s.game.paddle_x = 200.0;
    s.heard.clear();
    until(&mut s, 60, |g| g.velocity.y < 0.0);
    assert_eq!(names(&s.heard), ["paddle"]);
}

#[test]
fn every_sound_the_game_plays_is_in_the_project_and_bakes() {
    let project = project();
    for (name, _) in project::SOUNDS {
        assert!(project.sound_named(name).is_some(), "{name}");
    }
    let (bank, problems) = backstage_audio::Bank::load(&project, &asset_files());
    assert!(problems.is_empty(), "{problems:?}");
    for (name, id) in project::SOUNDS {
        let clips = &bank.sound(id).unwrap().clips;
        let sound = &project.sounds[&id];
        assert_eq!(sound.name, name);
        assert_eq!(clips.len(), 1, "{}", sound.name);
        let peak = clips[0].samples.iter().fold(0f32, |m, s| m.max(s.abs()));
        assert!(clips[0].frames() > 1000, "{}", sound.name);
        assert!((0.2..0.9).contains(&peak), "{}: peak {peak}", sound.name);
    }
}

#[test]
fn the_theme_plays_from_the_start_across_scenes() {
    let mut s = Session::new();
    let theme = project::THEME_ID;
    let playing = |s: &Session| s.world.music().values().filter(|m| m.sound == theme).count();
    assert_eq!(playing(&s), 1, "started with the game, on the title");
    assert!(s.game.music.is_some());
    s.tap(Key::Enter);
    assert_eq!(s.scene(), "Solas");
    s.ticks(30);
    assert_eq!(playing(&s), 1, "the same theme, not a second one");
    assert_eq!(s.world.music().keys().next(), s.game.music.as_ref());
}

#[test]
fn the_theme_is_a_song_that_bakes() {
    let project = project();
    let (bank, problems) = backstage_audio::Bank::load(&project, &asset_files());
    assert!(problems.is_empty(), "{problems:?}");
    let song = bank.sound(project::THEME_ID).unwrap().song.as_ref().expect("a song");
    assert_eq!(song.length, 32.0, "eight bars of four");
    assert_eq!((song.clips.len(), song.onsets.len()), (32, 184), "distinct notes baked, and notes");
}

/// What each group of the backdrop's fibres plays on top: the last layer of
/// its mixer, else its default.
fn backdrop_playing(s: &Session) -> Vec<backstage_core::AnimId> {
    assert_eq!(s.game.handles.fibres.len(), 2, "the level has both groups of fibres");
    let playing = |fibres| {
        let instance = s.world.get(fibres).unwrap();
        match instance.mixer.as_ref().and_then(|m| m.layers.last()) {
            Some(layer) => Some(layer.animation),
            None => s.world.default_animation(&s.project, fibres),
        }
    };
    s.game.handles.fibres.iter().map(|&f| playing(f).unwrap()).collect()
}

fn idle() -> Vec<backstage_core::AnimId> {
    project::backdrop::FIBRES.iter().map(|f| f.1).collect()
}

fn surge() -> Vec<backstage_core::AnimId> {
    project::backdrop::FIBRES.iter().map(|f| f.2).collect()
}

/// How bright the first group of fibres is drawn now: its colour multiply
/// in its strongest channel (the level's tint times its clip's brightness),
/// which times their emission past 1 glows.
fn fibre_brightness(s: &Session) -> f32 {
    let fibres = &s.project.compositions[&project::ids::FIBRES_A];
    let group = fibres.node_named("fibres").unwrap();
    let fibre = fibres.nodes[&group].children[0];
    let shown = s.world.looking_ahead(&s.project, backstage_core::Time::ZERO);
    let now = backstage_core::Time::from_flicks(s.project.tick().flicks() * s.world.ticks() as i64);
    let scene = backstage_core::evaluate(&s.project, &shown, now);
    let item = scene.items.iter().find(|i| i.node == fibre).expect("the fibre is drawn");
    item.color.multiply[..3].iter().copied().fold(0.0, f32::max)
}

#[test]
fn breaking_a_tech_brick_flares_the_backdrop_then_it_settles() {
    let (row, column) = (2, 2);
    let mut s = column_open_to(row, column);
    assert_eq!(backdrop_playing(&s), idle());
    let resting = fibre_brightness(&s);
    assert!(resting < 1.0, "at rest the fibres don't glow: {resting}");
    shoot_up_at(&mut s, row, column);
    assert_eq!(s.game.surges, 1);
    assert_eq!(backdrop_playing(&s), surge(), "both groups");
    s.ticks(4);
    let flare = fibre_brightness(&s);
    assert!(flare > 2.0, "they flare past white: {flare}");
    // The surge plays out, then the backdrop fades back to idle.
    s.ticks(70);
    assert_eq!(backdrop_playing(&s), idle());
    assert_eq!(s.game.surge_left, None);
    s.ticks(30);
    let settled = fibre_brightness(&s);
    assert!(settled < 1.0, "and they rest again: {settled}");
}

#[test]
fn other_bricks_dont_flare_the_backdrop() {
    let (row, column) = (3, 2);
    let mut s = column_open_to(row, column);
    shoot_up_at(&mut s, row, column);
    shoot_up_at(&mut s, row, column);
    assert_eq!(brick_at(&s, row, column), None, "the stone broke");
    assert_eq!(s.game.surges, 0);
    assert_eq!(backdrop_playing(&s), idle());
}

/// The live instances whose lights are shining now.
fn lit_by(s: &Session) -> Vec<Handle> {
    let shown = s.world.looking_ahead(&s.project, backstage_core::Time::ZERO);
    let scene = backstage_core::evaluate(&s.project, &shown, backstage_core::Time::ZERO);
    scene.lights.iter().filter_map(|l| l.instance).collect()
}

#[test]
fn each_tech_brick_is_a_light_that_goes_out_when_it_breaks() {
    let (row, column) = (2, 2);
    let mut s = column_open_to(row, column);
    let tech: Vec<Handle> =
        s.game.standing.iter().filter(|b| b.kind == project::Kind::Tech).map(|b| b.handle).collect();
    let bombs: Vec<Handle> =
        s.game.standing.iter().filter(|b| b.kind == project::Kind::Bomb).map(|b| b.handle).collect();
    let ball = s.game.handles.ball.unwrap();
    let lit = lit_by(&s);
    assert!(lit.contains(&ball), "the ball carries a light");
    assert!(tech.iter().all(|h| lit.contains(h)), "every tech brick shines");
    assert!(bombs.iter().all(|h| lit.contains(h)), "and every bomb smoulders");
    assert_eq!(lit.len(), tech.len() + bombs.len() + 1, "and nothing else");
    let gone = brick_at(&s, row, column).unwrap().handle;
    shoot_up_at(&mut s, row, column);
    assert!(breaking(&s, gone) && !hidden(&s, gone), "it's still showing its break");
    let lit = lit_by(&s);
    assert!(!lit.contains(&gone), "but its light went out at once");
    assert_eq!(lit.len(), tech.len() + bombs.len(), "the others shine on");
}

/// What brick `handle` draws now, by node name: its colour multiply and
/// opacity.
fn drawn(s: &Session, handle: Handle, kind: project::Kind) -> Vec<(String, f32, f32)> {
    let comp = &s.project.compositions[&brick_comp(kind, 0)];
    let shown = s.world.looking_ahead(&s.project, backstage_core::Time::ZERO);
    let now = backstage_core::Time::from_flicks(s.project.tick().flicks() * s.world.ticks() as i64);
    let scene = backstage_core::evaluate(&s.project, &shown, now);
    scene
        .items
        .iter()
        .filter(|i| i.instance == Some(handle))
        .map(|i| (comp.nodes[&i.node].name.clone(), i.color.multiply[0], i.opacity))
        .collect()
}

#[test]
fn a_broken_brick_plays_its_break_then_hides() {
    use project::BREAK_LENGTH;
    use project::bricks::{FLASH, break_clip};
    let (row, column) = (ROWS - 1, 3);
    let under = brick_box(row, column);
    let mut s = in_flight(Vec2::new(under.center().x, under.max.y + 40.0), Vec2::new(0.0, -300.0));
    until(&mut s, 60, |g| g.standing.len() < ROWS * COLUMNS);
    let broke = s.world.ticks();
    let gone = s.game.handles.bricks[row * COLUMNS + column];
    let kind = project::level_kinds(0).into_iter().find(|&(r, c, _)| (r, c) == (row, column)).unwrap().2;
    let instance = s.world.get(gone).unwrap();
    let playing = instance.mixer.as_ref().and_then(|m| m.layers.last()).map(|l| l.animation);
    assert_eq!(playing, Some(break_clip(brick_comp(kind, 0))), "it plays its break");
    assert!(!hidden(&s, gone), "and still shows");

    // It flashes: the whole brick drawn brighter than white.
    let items = drawn(&s, gone, kind);
    let body = items.iter().find(|(name, _, _)| name == "body").expect("the body shows");
    assert!(body.1 > 1.5, "it flashes: {items:?}");
    assert!(!items.iter().any(|(name, _, _)| name.starts_with("shard")), "no shards yet");

    // The ball already passes through it, on up to the brick above.
    assert!(!s.game.obstacles().iter().any(|&(_, c)| c == backstage_core::collide::Collider::Aabb(under)));
    s.game.ball = Vec2::new(under.center().x, under.max.y + 10.0);
    s.game.velocity = Vec2::new(0.0, -300.0);
    until(&mut s, 30, |g| g.ball.y < under.center().y);
    assert!(s.game.velocity.y < 0.0, "nothing turned it: {}", s.game.velocity);
    s.game.velocity = Vec2::ZERO;

    // After the flash, shards, fading.
    let tick = s.project.tick().flicks();
    while s.world.ticks() < broke + (FLASH.flicks() / tick) as u64 + 2 {
        s.ticks(1);
    }
    let items = drawn(&s, gone, kind);
    assert!(!items.iter().any(|(name, _, _)| name == "body"), "the body's gone: {items:?}");
    assert!(items.iter().any(|(name, _, _)| name.starts_with("shard")), "shards: {items:?}");

    // Hidden once the clip has played, not a tick before.
    let length = (BREAK_LENGTH.flicks() / tick) as u64;
    while s.world.ticks() < broke + length {
        assert!(!hidden(&s, gone), "tick {}", s.world.ticks());
        s.ticks(1);
    }
    assert!(hidden(&s, gone), "hidden {length} ticks after it broke");
    assert!(s.game.breaking.is_empty());
}

/// Solas's left drop brick, `(row, column)`, with the column under it
/// cleared.
fn under_a_drop() -> (Session, Brick) {
    let (row, column, power) = project::level_drops(0)[0];
    assert_eq!(power, Power::Wide);
    let s = column_open_to(row, column);
    let brick = brick_at(&s, row, column).unwrap();
    assert_eq!(brick.drop, Some(Power::Wide));
    (s, brick)
}

/// Breaks the drop brick from below, then parks the ball on the paddle so
/// it stays out of the way.
fn break_for_a_drop(s: &mut Session, brick: Brick) {
    shoot_up_at(s, brick.row, brick.column);
    assert_eq!(brick_at(s, brick.row, brick.column), None);
    s.game.serving = true;
}

fn shown(s: &Session, handle: Handle) -> bool {
    s.world.placement_override(handle, Property::Visible) == Some(Value::Bool(true))
}

fn paddle_scale(s: &Session) -> Option<Value> {
    s.world.placement_override(s.game.handles.paddle.unwrap(), Property::ScaleX)
}

#[test]
fn each_level_has_a_pool_of_drops_and_two_bricks_carrying_one() {
    let mut s = started();
    assert_eq!((s.game.handles.drops.len(), s.game.handles.multi_drops.len()), (DROPS, DROPS));
    assert_eq!(s.game.handles.extra_balls.len(), EXTRA_BALLS);
    let marked: Vec<_> =
        s.game.standing.iter().filter_map(|b| b.drop.map(|p| (b.row, b.column, p))).collect();
    assert_eq!(marked, project::level_drops(0));
    // The next level finds its own.
    break_the_last_brick(&mut s);
    s.ticks(hold_ticks(&s) + 1);
    assert_eq!(s.scene(), "Muir");
    assert_eq!(s.game.handles.drops.len(), DROPS);
    assert_eq!(s.game.handles.extra_balls.len(), EXTRA_BALLS);
    assert_eq!(s.game.standing.iter().filter(|b| b.drop.is_some()).count(), 2);
}

#[test]
fn breaking_a_brick_with_a_drop_lets_it_fall() {
    let (mut s, brick) = under_a_drop();
    break_for_a_drop(&mut s, brick);
    assert_eq!(s.game.drops.len(), 1);
    let drop = s.game.drops[0];
    assert!(shown(&s, drop.handle), "shown from the pool");
    let from = project::brick_position(brick.row, brick.column);
    assert_eq!(drop.at.x, from.x, "falls straight down from the brick");
    assert!(drop.at.y >= from.y);
    s.ticks(30);
    let fallen = s.game.drops[0].at.y - drop.at.y;
    assert!((fallen - DROP_SPEED / 2.0).abs() < 1e-2, "half a second's fall: {fallen}");
    assert_eq!(s.placed_x(Some(drop.handle)), from.x, "the instance follows");
}

#[test]
fn a_caught_drop_widens_the_paddle_for_a_while() {
    let (mut s, brick) = under_a_drop();
    s.game.paddle_x = project::brick_position(brick.row, brick.column).x;
    s.heard.clear();
    break_for_a_drop(&mut s, brick);
    let drop = s.game.drops[0].handle;
    for _ in 0..300 {
        if s.game.drops.is_empty() {
            break;
        }
        s.ticks(1);
    }
    assert!(s.game.drops.is_empty(), "caught");
    assert!(hidden(&s, drop), "back in the pool");
    assert!(names(&s.heard).contains(&"catch"), "{:?}", s.heard);
    assert_eq!(s.game.paddle_half_w(), WIDE_HALF_W);
    s.ticks(1);
    assert_eq!(paddle_scale(&s), Some(Value::Number(WIDE_HALF_W / PADDLE_HALF_W)), "drawn wide");
    // It stops at the wall at its new width.
    s.tick_with(&[InputEvent::KeyDown(Key::ArrowRight)]);
    s.ticks(90);
    assert_eq!(s.game.paddle_x, RIGHT - WIDE_HALF_W);
    s.tick_with(&[InputEvent::KeyUp(Key::ArrowRight)]);
    // Until it wears off.
    let ticks = project::WIDE_FOR.flicks() / s.project.tick().flicks();
    s.ticks(ticks as u32);
    assert_eq!(s.game.paddle_half_w(), PADDLE_HALF_W, "narrow again");
    s.ticks(1);
    assert_eq!(paddle_scale(&s), Some(Value::Number(1.0)));
    assert_eq!(s.game.paddle_x, RIGHT - WIDE_HALF_W, "where it was, shrunk about its middle");
}

#[test]
fn a_missed_drop_falls_away_hidden() {
    let (mut s, brick) = under_a_drop();
    s.game.paddle_x = RIGHT - PADDLE_HALF_W;
    break_for_a_drop(&mut s, brick);
    let drop = s.game.drops[0].handle;
    for _ in 0..300 {
        if s.game.drops.is_empty() {
            break;
        }
        s.ticks(1);
    }
    assert!(s.game.drops.is_empty(), "gone off the bottom");
    assert!(hidden(&s, drop));
    assert_eq!(s.game.wide_left, None, "not caught");
}

#[test]
fn the_wide_paddle_reaches_further_and_aims_from_its_own_ends() {
    let mid = STAGE_W / 2.0;
    // Past where the narrow paddle ends, but on the wide one's end.
    let mut s = in_flight(Vec2::new(mid + WIDE_HALF_W, PADDLE_Y - 60.0), Vec2::new(0.0, 300.0));
    s.game.wide_left = Some(project::WIDE_FOR);
    until(&mut s, 60, |g| g.velocity.y < 0.0);
    let v = s.game.velocity;
    assert!((v.x / -v.y - PADDLE_SLOPE).abs() < 1e-3, "the end: the steepest: {v}");
}

#[test]
fn losing_a_ball_narrows_the_paddle() {
    let x = STAGE_W / 2.0 + WIDE_HALF_W + BALL_R + 1.0;
    let mut s = in_flight(Vec2::new(x, PADDLE_Y - 60.0), Vec2::new(0.0, 300.0));
    s.game.wide_left = Some(project::WIDE_FOR);
    s.until_served(120);
    assert_eq!(s.game.lives, 2);
    assert_eq!(s.game.paddle_half_w(), PADDLE_HALF_W);
}

#[test]
fn a_blast_lets_fall_no_more_drops_than_the_pool_holds() {
    let (mut s, bomb) = under_the_bomb();
    for b in s.game.standing.iter_mut() {
        b.drop = Some(Power::Wide);
    }
    shoot_up_at(&mut s, bomb.row, bomb.column);
    assert_eq!(s.game.drops.len(), DROPS);
    let mut handles: Vec<_> = s.game.drops.iter().map(|d| d.handle).collect();
    handles.dedup();
    assert_eq!(handles.len(), DROPS, "each its own instance");
}

/// A multi drop just over the paddle, about to be caught.
fn multi_drop_caught(s: &mut Session) {
    let handle = s.game.handles.multi_drops[0];
    let at = Vec2::new(s.game.paddle_x, PADDLE_Y - PADDLE_HALF_H - DROP_HALF_H - 1.0);
    s.game.drops.push(Falling { handle, at, power: Power::Multi });
    s.ticks(1);
    assert!(s.game.drops.is_empty(), "caught");
}

/// How many lights the scene shows.
fn lights(s: &Session) -> usize {
    backstage_core::evaluate(&s.project, &s.world, backstage_core::Time::ZERO).lights.len()
}

/// The cosine of the angle between `a` and `b`.
fn cos_between(a: Vec2, b: Vec2) -> f32 {
    (a.x * b.x + a.y * b.y) / (a.length() * b.length())
}

#[test]
fn each_level_has_a_wide_drop_and_a_multi_drop() {
    for level in 0..project::LEVEL_COUNT {
        let powers: Vec<_> = project::level_drops(level).into_iter().map(|(_, _, p)| p).collect();
        assert_eq!(powers, [Power::Wide, Power::Multi]);
    }
    let s = started();
    let (row, column, _) = project::level_drops(0)[1];
    assert_eq!(brick_at(&s, row, column).unwrap().drop, Some(Power::Multi));
}

#[test]
fn breaking_a_multi_brick_lets_fall_a_multi_drop() {
    let (row, column, _) = project::level_drops(0)[1];
    let mut s = column_open_to(row, column);
    let brick = brick_at(&s, row, column).unwrap();
    break_for_a_drop(&mut s, brick);
    let drop = s.game.drops[0];
    assert_eq!(drop.power, Power::Multi);
    assert!(s.game.handles.multi_drops.contains(&drop.handle), "from its own pool");
    assert!(shown(&s, drop.handle));
}

#[test]
fn a_caught_multi_drop_splits_the_ball_into_three_each_with_a_light() {
    let mut s = in_flight(Vec2::new(200.0, 200.0), Vec2::new(100.0, -250.0));
    let before = lights(&s);
    s.heard.clear();
    multi_drop_caught(&mut s);
    assert_eq!(s.game.extra.len(), EXTRA_BALLS);
    assert_eq!(names(&s.heard), ["catch"]);
    let heading = s.game.velocity;
    let (cos, _) = SPLIT_TURN;
    for ball in &s.game.extra {
        assert!(shown(&s, ball.handle), "from the pool");
        assert!((ball.velocity.length() - heading.length()).abs() < 1e-2, "at the same speed");
        assert!((cos_between(ball.velocity, heading) - cos).abs() < 1e-4, "25° off: {}", ball.velocity);
    }
    let (a, b) = (s.game.extra[0].velocity, s.game.extra[1].velocity);
    assert!(a.x * heading.y - a.y * heading.x != b.x * heading.y - b.y * heading.x, "either side");
    assert_eq!(lights(&s), before + EXTRA_BALLS, "a light per ball");
    // They fly.
    let at = s.game.extra[0].at;
    s.ticks(5);
    assert!(s.game.extra[0].at != at);
    assert_eq!(s.placed_x(Some(s.game.extra[0].handle)), s.game.extra[0].at.x, "the instance follows");
}

#[test]
fn a_multi_drop_caught_while_serving_launches_from_the_paddle() {
    let mut s = started();
    multi_drop_caught(&mut s);
    assert!(s.game.serving, "the main ball stays on the paddle");
    assert_eq!(s.game.extra.len(), EXTRA_BALLS);
    for ball in &s.game.extra {
        assert!(ball.velocity.y < 0.0, "up: {}", ball.velocity);
    }
    assert_eq!(s.game.extra[0].velocity.x, -s.game.extra[1].velocity.x, "either side of straight up");
    s.ticks(10);
    assert!(s.game.extra.iter().all(|b| b.at.y < serve_point(s.game.paddle_x).y), "flying");
    assert_eq!(s.game.ball, serve_point(s.game.paddle_x));
}

#[test]
fn a_split_from_a_falling_ball_sends_the_new_ones_up() {
    let mut s = in_flight(Vec2::new(200.0, 200.0), Vec2::new(100.0, 250.0));
    multi_drop_caught(&mut s);
    let up = Vec2::new(s.game.velocity.x, -s.game.velocity.y);
    assert!(s.game.velocity.y > 0.0, "the main ball keeps falling");
    for ball in &s.game.extra {
        assert!(ball.velocity.y < 0.0, "up: {}", ball.velocity);
        assert!((cos_between(ball.velocity, up) - SPLIT_TURN.0).abs() < 1e-4, "25° off its mirror");
    }
}

#[test]
fn there_are_never_more_than_three_balls() {
    let mut s = in_flight(Vec2::new(200.0, 200.0), Vec2::new(100.0, -250.0));
    multi_drop_caught(&mut s);
    multi_drop_caught(&mut s);
    assert_eq!(s.game.extra.len(), EXTRA_BALLS);
    assert_eq!(s.game.balls().len(), 1 + EXTRA_BALLS);
}

#[test]
fn an_extra_ball_breaks_bricks_too() {
    let (row, column) = (4, 0);
    let mut s = started();
    let brick = brick_at(&s, row, column).unwrap();
    let under = brick_box(row, column);
    let handle = s.game.handles.extra_balls[0];
    s.game.extra.push(Ball {
        handle,
        at: Vec2::new(under.center().x, under.max.y + 40.0),
        velocity: Vec2::new(0.0, -300.0),
    });
    until(&mut s, 60, |g| g.extra.first().is_some_and(|b| b.velocity.y > 0.0));
    assert_eq!(brick_at(&s, row, column), None);
    assert!(breaking(&s, brick.handle));
    assert_eq!(s.game.score, 1);
    assert!(s.game.serving, "the main ball never left the paddle");
}

#[test]
fn losing_an_extra_ball_costs_no_life() {
    let mut s = in_flight(Vec2::new(200.0, 200.0), Vec2::new(100.0, -250.0));
    multi_drop_caught(&mut s);
    let gone = s.game.extra[0].handle;
    s.game.extra[0].at = Vec2::new(300.0, STAGE_H + BALL_R - 1.0);
    s.game.extra[0].velocity = Vec2::new(0.0, 300.0);
    s.heard.clear();
    s.ticks(1);
    assert_eq!(s.game.extra.len(), EXTRA_BALLS - 1);
    assert!(hidden(&s, gone), "back in the pool");
    assert_eq!(s.game.lives, 3);
    assert!(!names(&s.heard).contains(&"lost"));
}

#[test]
fn when_the_main_ball_falls_an_extra_takes_its_place() {
    let mut s = in_flight(Vec2::new(200.0, 200.0), Vec2::new(100.0, -250.0));
    multi_drop_caught(&mut s);
    s.game.ball = Vec2::new(300.0, STAGE_H + BALL_R - 1.0);
    s.game.velocity = Vec2::new(0.0, 300.0);
    let next = s.game.extra[0];
    s.ticks(1);
    assert_eq!(s.game.lives, 3, "no life lost");
    assert!(!s.game.serving);
    assert_eq!(s.game.extra.len(), EXTRA_BALLS - 1);
    assert!(hidden(&s, next.handle), "its instance goes back to the pool");
    assert!((s.game.ball - next.at).length() < 10.0, "the main ball is where it was: {}", s.game.ball);
    assert_eq!(s.placed_x(s.game.handles.ball), s.game.ball.x);
    // The last ball falling still costs a life.
    s.game.extra.clear();
    s.game.ball = Vec2::new(300.0, STAGE_H + BALL_R - 1.0);
    s.game.velocity = Vec2::new(0.0, 300.0);
    s.ticks(1);
    assert_eq!(s.game.lives, 2);
    assert!(s.game.serving);
}

#[test]
fn a_clear_stops_every_ball_and_the_next_level_starts_with_one() {
    let mut s = started();
    let handle = s.game.handles.extra_balls[0];
    s.game.extra.push(Ball { handle, at: Vec2::new(100.0, 300.0), velocity: Vec2::new(50.0, -200.0) });
    break_the_last_brick(&mut s);
    assert!(s.game.extra.iter().all(|b| b.velocity == Vec2::ZERO), "{:?}", s.game.extra);
    s.ticks(hold_ticks(&s) + 1);
    assert_eq!(s.scene(), "Muir");
    assert!(s.game.extra.is_empty());
    assert_eq!(s.game.balls().len(), 1);
}
