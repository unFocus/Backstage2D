//! The brick breaker template (M6): an original game, and the first game
//! code written against the engine API (`backstage_core::game`).
//!
//! The code keeps to ADR 0009's subset, and a test checks it with
//! `backstage_script::subset`: plain data, handles for the world's
//! instances, and borrows only as parameters (`cx: &mut Cx`).
//!
//! What it does so far: the paddle follows the arrow keys (or A and D) or
//! the pointer, and the ball rides on it until `launch`. The ball then
//! bounces off the walls, the paddle (which aims it: the further from the
//! middle, the steeper), and the bricks. Each brick has a kind
//! ([`project::Kind`]): glass and tech break at a touch, stone takes two
//! hits and bronze three, showing a crack for each hit survived. A broken
//! brick stops colliding at once and plays its `break` clip (a flash, then
//! shards that splinter, crumble, crumple, or spark by kind, inside its own
//! footprint), and is hidden when the clip has played. Breaking a tech
//! brick puts out its light at once and sets off a surge (counted in
//! [`BrickBreaker::surges`]): the backdrop's fibres ([`project::backdrop`])
//! play their `surge` clips, flaring, then fade back to `idle`. A bomb
//! breaking breaks the eight bricks around it outright, setting off other
//! bombs in a chain, with a heavy hit's ceremony: the `play` clock holds
//! ([`project::HEAVY_STOP`]) while the screen shakes on real time and a
//! boom sounds (counted in [`BrickBreaker::blasts`]). Some bricks carry a
//! drop (capitals in a level's layout, [`project::level_drops`]): breaking
//! one shows a drop from the level's pool at the brick, and it falls on the
//! `play` clock ([`DROP_SPEED`]). Caught by the paddle, it widens the paddle
//! ([`WIDE_HALF_W`]) for [`project::WIDE_FOR`], or that long again if it's
//! already wide; missed, it's hidden once it falls off the bottom. Losing a
//! ball, or a new level, narrows the paddle again. Collision is
//! `backstage_core::collide`'s swept queries, so a fast ball can't pass
//! through anything. A ball past the bottom costs a life, and after the last
//! one the game raises `lost`. A broken brick scores by its kind
//! ([`project::Kind::points`]), shown by the play scene's `score` text. The paddle and
//! ball move by the `play` clock ([`project::PLAY_CLOCK`]), so a hit-stop on
//! it freezes the field. A bare freeze on every brick read as lag, so only
//! heavy hits (bombs) get one, with a shake and a boom to go with it.
//!
//! There are three levels ([`project::levels`]), each a scene. Breaking a
//! level's last brick stops the ball; a moment later
//! ([`project::CLEAR_HOLD`]) the game raises `cleared`, which takes the
//! director to the next level, where the score and lives carry on, or after
//! the last to the Over scene. `lost` goes to Over from any level. Over
//! shows how it went and the final score.
//! Launching, every bounce (paddle, wall, a brick chipped or broken), a
//! surge, a bomb, a lost ball, and a cleared board play their sounds ([`project::SOUNDS`], synths), and the theme
//! ([`project::THEME`], a song) plays from the start, across scenes.

pub mod project;

use backstage_core::collide::{self, Circle, Collider, Hit};
use backstage_core::{Cx, Game, Handle, MusicId, Property, Time, Value, Vec2};
use project::Kind;
use project::layout::*;
use serde::{Deserialize, Serialize};

pub use project::{asset_files, project};

/// How fast a drop falls, in px/s.
pub const DROP_SPEED: f32 = 120.0;
/// How fast the paddle moves on keys, in px/s.
pub const PADDLE_SPEED: f32 = 420.0;
/// The ball's velocity when launched, in px/s (up and to the right).
pub const LAUNCH_VELOCITY: Vec2 = Vec2::new(170.0, -280.0);
/// How many bounces one tick resolves; any motion left after them is
/// dropped, which bounds the work in a tick.
pub const MAX_BOUNCES: u32 = 8;
/// How steeply the paddle's ends send the ball: across per unit up
/// (tan 60°), so no hit leaves flatter than 30° from horizontal.
pub const PADDLE_SLOPE: f32 = 1.732_050_8;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BrickBreaker {
    pub lives: u32,
    pub score: u32,
    /// The ball rides on the paddle until `launch`.
    pub serving: bool,
    pub paddle_x: f32,
    pub ball: Vec2,
    pub velocity: Vec2,
    /// Where the pointer was last tick, to tell when it moves.
    pub pointer_x: Option<f32>,
    /// The press that started the scene doesn't also launch.
    pub just_started: bool,
    /// The level being played, of [`project::levels`].
    pub level: usize,
    /// Every brick of the level is broken: the ball stops. After the last
    /// level, the game is won.
    pub cleared: bool,
    /// How long until a cleared level raises `cleared`.
    pub clear_left: Option<Time>,
    /// The bricks not yet broken, top row first.
    pub standing: Vec<Brick>,
    /// How many tech bricks have broken this game.
    pub surges: u32,
    /// How many bombs have gone off this game.
    pub blasts: u32,
    /// How much of the fibres' surge is left to play, before they fade
    /// back to idle.
    pub surge_left: Option<Time>,
    /// Bricks playing their `break` clip, hidden when it ends.
    pub breaking: Vec<Breaking>,
    /// Drops falling, each one of the pool's instances.
    pub drops: Vec<Falling>,
    /// How long the paddle stays wide, while a caught drop widens it.
    pub wide_left: Option<Time>,
    pub handles: Handles,
    /// The theme, started once and kept playing.
    pub music: Option<MusicId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Brick {
    pub row: usize,
    pub column: usize,
    pub kind: Kind,
    /// Hits still to take before it breaks.
    pub hits_left: u32,
    /// It lets fall a drop when it breaks.
    pub drop: bool,
    pub handle: Handle,
}

/// A drop falling, shown by one of the level's pooled instances.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Falling {
    pub handle: Handle,
    /// Its middle.
    pub at: Vec2,
}

/// A broken brick playing its `break` clip: the ball already passes
/// through it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Breaking {
    pub handle: Handle,
    /// How much of the clip is left before the brick is hidden.
    pub left: Time,
}

/// What the ball can hit; a brick by its place in `standing`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Obstacle {
    Wall,
    Paddle,
    Brick(usize),
}

/// The level's instances, found when its scene starts. A scene change
/// replaces them all, so they're found again each time.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Handles {
    pub paddle: Option<Handle>,
    pub ball: Option<Handle>,
    pub lives: Vec<Handle>,
    pub bricks: Vec<Handle>,
    /// The backdrop's two groups of fibres.
    pub fibres: Vec<Handle>,
    /// The pool of drops, hidden until one falls.
    pub drops: Vec<Handle>,
}

impl Game for BrickBreaker {
    fn start(&mut self, cx: &mut Cx) {
        self.music = cx.play_music(project::THEME.0);
    }

    fn scene_started(&mut self, cx: &mut Cx) {
        let Some(level) = cx.scene().and_then(project::level_named) else {
            self.handles = Handles::default();
            self.standing.clear();
            self.breaking.clear();
            self.drops.clear();
            self.wide_left = None;
            if cx.scene() == Some("Over")
                && let Some(root) = cx.root()
            {
                cx.set_text(root, "headline", &project::headline_text(self.cleared));
                cx.set_text(root, "score", &project::score_text(self.score));
            }
            return;
        };
        let mut bricks = Vec::new();
        self.standing.clear();
        self.breaking.clear();
        self.drops.clear();
        self.wide_left = None;
        let drops = project::level_drops(level);
        for (row, column, kind) in project::level_kinds(level) {
            if let Some(handle) = cx.find(&format!("brick {row}-{column}")) {
                bricks.push(handle);
                let drop = drops.contains(&(row, column));
                self.standing.push(Brick { row, column, kind, hits_left: kind.hits(), drop, handle });
            }
        }
        let lives = (1..=LIVES).filter_map(|n| cx.find(&format!("life {n}"))).collect();
        self.handles = Handles {
            paddle: cx.find("paddle"),
            ball: cx.find("ball"),
            lives,
            bricks,
            fibres: ["fibres a", "fibres b"].iter().filter_map(|name| cx.find(name)).collect(),
            drops: (1..=DROPS).filter_map(|n| cx.find(&format!("drop {n}"))).collect(),
        };
        self.surge_left = None;
        self.level = level;
        self.cleared = false;
        self.clear_left = None;
        if level == 0 {
            // A new game.
            self.lives = LIVES;
            self.score = 0;
            self.surges = 0;
            self.blasts = 0;
        }
        // Later levels carry the lives on: the spent markers go.
        for &marker in self.handles.lives.iter().skip(self.lives as usize) {
            cx.set(marker, Property::Visible, Value::Bool(false));
        }
        self.show_score(cx);
        self.paddle_x = STAGE_W / 2.0;
        self.pointer_x = cx.input().pointer().map(|p| p.x);
        self.just_started = true;
        self.serve(cx);
    }

    fn tick(&mut self, cx: &mut Cx) {
        if cx.scene().and_then(project::level_named).is_none() {
            return;
        }
        self.settle_backdrop(cx);
        self.settle_breaks(cx);
        if self.cleared {
            self.settle_clear(cx);
            return;
        }
        // The play clock's last tick: zero while a hit-stop holds it, so
        // the field (pointer and keys included) waits it out.
        let dt = cx.clock_dt(project::PLAY_CLOCK.0).unwrap_or(cx.dt());
        if dt == Time::ZERO {
            return;
        }
        self.settle_wide(dt);
        let dt = dt.as_secs_f64() as f32;
        self.move_paddle(cx, dt);
        self.move_drops(cx, dt);
        if self.serving {
            self.ball = serve_point(self.paddle_x);
            if cx.pressed("launch") && !self.just_started {
                self.serving = false;
                self.velocity = LAUNCH_VELOCITY;
                cx.play_sound("launch");
            }
        } else {
            self.move_ball(cx, dt);
        }
        if let Some(ball) = self.handles.ball {
            cx.set_position(ball, self.ball.x, self.ball.y);
        }
        self.just_started = false;
    }
}

impl BrickBreaker {
    /// The paddle's half-width now: wide while a caught drop lasts.
    pub fn paddle_half_w(&self) -> f32 {
        if self.wide_left.is_some() { WIDE_HALF_W } else { PADDLE_HALF_W }
    }

    /// Counts down the wide paddle on the `play` clock's `dt`.
    fn settle_wide(&mut self, dt: Time) {
        let Some(left) = self.wide_left else { return };
        self.wide_left = if left > dt { Some(left - dt) } else { None };
    }

    fn move_paddle(&mut self, cx: &mut Cx, dt: f32) {
        let mut x = self.paddle_x;
        let pointer = cx.input().pointer().map(|p| p.x);
        if let Some(px) = pointer
            && pointer != self.pointer_x
        {
            x = px;
        }
        self.pointer_x = pointer;
        let direction = f32::from(u8::from(cx.held("right"))) - f32::from(u8::from(cx.held("left")));
        x += direction * PADDLE_SPEED * dt;
        let half_w = self.paddle_half_w();
        self.paddle_x = x.clamp(LEFT + half_w, RIGHT - half_w);
        if let Some(paddle) = self.handles.paddle {
            cx.set_position(paddle, self.paddle_x, PADDLE_Y);
            cx.set(paddle, Property::ScaleX, Value::Number(half_w / PADDLE_HALF_W));
        }
    }

    /// Moves the drops down a tick. One the paddle touches is caught: it
    /// widens the paddle. One past the bottom is gone. Either way it's
    /// hidden, back in the pool.
    fn move_drops(&mut self, cx: &mut Cx, dt: f32) {
        let paddle = paddle_box_w(self.paddle_x, self.paddle_half_w());
        let mut falling = Vec::new();
        for mut drop in self.drops.clone() {
            drop.at.y += DROP_SPEED * dt;
            let caught = drop_box(drop.at).overlaps(&paddle);
            if caught {
                self.wide_left = Some(project::WIDE_FOR);
                cx.play_sound("catch");
            }
            if caught || drop.at.y - DROP_HALF_H > STAGE_H {
                cx.set(drop.handle, Property::Visible, Value::Bool(false));
            } else {
                cx.set_position(drop.handle, drop.at.x, drop.at.y);
                falling.push(drop);
            }
        }
        self.drops = falling;
    }

    /// Shows a drop from the pool falling from `at`, if one is free.
    fn let_fall(&mut self, cx: &mut Cx, at: Vec2) {
        let free = self.handles.drops.iter().copied().find(|&h| self.drops.iter().all(|d| d.handle != h));
        let Some(handle) = free else { return };
        self.drops.push(Falling { handle, at });
        cx.set(handle, Property::Visible, Value::Bool(true));
        cx.set_position(handle, at.x, at.y);
        cx.snap(handle);
    }

    /// Moves the ball a tick, bouncing off whatever it meets first, then
    /// moving on with the time left.
    fn move_ball(&mut self, cx: &mut Cx, dt: f32) {
        let mut left = 1.0;
        for _ in 0..MAX_BOUNCES {
            let motion = self.velocity * (dt * left);
            let ball = Circle::new(self.ball, BALL_R);
            let Some((what, hit)) = collide::first_hit(ball, motion, self.obstacles()) else {
                self.ball += motion;
                break;
            };
            self.ball += motion * hit.t;
            left *= 1.0 - hit.t;
            self.bounce(cx, what, hit);
            if self.cleared {
                return;
            }
        }
        if self.ball.y - BALL_R > STAGE_H {
            self.lose_ball(cx);
        }
    }

    /// The walls (as boxes outside the field), the paddle, and the bricks
    /// still standing, in that order.
    pub fn obstacles(&self) -> Vec<(Obstacle, Collider)> {
        let far = 100.0;
        let mut list = vec![
            (Obstacle::Wall, Collider::aabb(Vec2::new(LEFT - far, -far), Vec2::new(LEFT, STAGE_H + far))),
            (Obstacle::Wall, Collider::aabb(Vec2::new(RIGHT, -far), Vec2::new(RIGHT + far, STAGE_H + far))),
            (Obstacle::Wall, Collider::aabb(Vec2::new(-far, -far), Vec2::new(STAGE_W + far, TOP))),
            (Obstacle::Paddle, Collider::Aabb(paddle_box_w(self.paddle_x, self.paddle_half_w()))),
        ];
        for (i, brick) in self.standing.iter().enumerate() {
            list.push((Obstacle::Brick(i), Collider::Aabb(brick_box(brick.row, brick.column))));
        }
        list
    }

    fn bounce(&mut self, cx: &mut Cx, what: Obstacle, hit: Hit) {
        match what {
            Obstacle::Paddle if hit.normal.y < 0.0 => {
                let offset = (self.ball.x - self.paddle_x) * PADDLE_HALF_W / self.paddle_half_w();
                self.velocity = aim(offset, self.velocity.length());
                cx.play_sound("paddle");
            }
            Obstacle::Paddle => {
                self.velocity = collide::reflect(self.velocity, hit.normal);
                cx.play_sound("paddle");
            }
            Obstacle::Wall => {
                self.velocity = collide::reflect(self.velocity, hit.normal);
                cx.play_sound("wall");
            }
            Obstacle::Brick(i) => {
                self.velocity = collide::reflect(self.velocity, hit.normal);
                self.hit_brick(cx, i);
            }
        }
    }

    /// Brick `i` of `standing` takes a hit: it cracks, or it breaks. A
    /// bomb breaking breaks the bricks around it outright (the eight
    /// neighbours, whatever hits they had left), setting off any bombs
    /// among them in turn, all in this tick, with one ceremony: the field
    /// holds, the screen shakes (harder for each further bomb), and a boom.
    fn hit_brick(&mut self, cx: &mut Cx, i: usize) {
        self.standing[i].hits_left = self.standing[i].hits_left.saturating_sub(1);
        let brick = self.standing[i];
        if brick.hits_left > 0 {
            let crack = brick.kind.hits() - brick.hits_left;
            cx.set_node(brick.handle, &format!("crack {crack}"), Property::Visible, Value::Bool(true));
            cx.play_sound("chip");
            return;
        }
        // Only a bomb sets off a chain, so the first brick says which sound.
        cx.play_sound(if brick.kind == Kind::Bomb { "boom" } else { "brick" });
        let mut to_break = vec![(brick.row, brick.column)];
        let mut bombs = 0;
        while let Some((row, column)) = to_break.pop() {
            if self.break_brick(cx, row, column) != Some(Kind::Bomb) {
                continue;
            }
            bombs += 1;
            for (r, c) in neighbours(row, column) {
                if self.standing.iter().any(|b| (b.row, b.column) == (r, c)) {
                    to_break.push((r, c));
                }
            }
        }
        self.show_score(cx);
        if bombs > 0 {
            self.blasts += bombs;
            cx.hit_stop(project::PLAY_CLOCK.0, project::HEAVY_STOP);
            cx.shake(project::SHAKE + project::SHAKE_PER_CHAIN * (bombs - 1) as f32, project::SHAKE_FOR);
        }
        if self.standing.is_empty() {
            self.cleared = true;
            self.clear_left = Some(project::CLEAR_HOLD);
            self.velocity = Vec2::ZERO;
            cx.play_sound("cleared");
        }
    }

    /// Breaks the standing brick at `(row, column)`, if there is one, and
    /// says what it was. The ball passes through it from now; it's hidden
    /// once its `break` clip has played. A tech brick's light goes out at
    /// once, and it sets off a surge.
    fn break_brick(&mut self, cx: &mut Cx, row: usize, column: usize) -> Option<Kind> {
        let i = self.standing.iter().position(|b| (b.row, b.column) == (row, column))?;
        let brick = self.standing.remove(i);
        cx.play(brick.handle, "break");
        self.breaking.push(Breaking { handle: brick.handle, left: project::bricks::BREAK_LENGTH });
        self.score += brick.kind.points();
        if brick.drop {
            self.let_fall(cx, project::brick_position(brick.row, brick.column));
        }
        if brick.kind == Kind::Tech {
            cx.set_node(brick.handle, "light", Property::Visible, Value::Bool(false));
            self.surges += 1;
            cx.play_sound("surge");
            for &fibres in &self.handles.fibres {
                cx.play(fibres, "surge");
                self.surge_left = Some(project::SURGE_LENGTH);
            }
        }
        Some(brick.kind)
    }

    /// Counts down a cleared level's moment on screen, then raises
    /// `cleared`, once.
    fn settle_clear(&mut self, cx: &mut Cx) {
        let Some(left) = self.clear_left else { return };
        if left > cx.dt() {
            self.clear_left = Some(left - cx.dt());
            return;
        }
        self.clear_left = None;
        cx.raise("cleared");
    }

    /// Counts down a surge on the fibres, then fades them back to idle.
    fn settle_backdrop(&mut self, cx: &mut Cx) {
        let Some(left) = self.surge_left else { return };
        if left > cx.dt() {
            self.surge_left = Some(left - cx.dt());
            return;
        }
        self.surge_left = None;
        for &fibres in &self.handles.fibres {
            cx.crossfade(fibres, "idle", Time::from_ratio(3, 10));
        }
    }

    /// Counts down the bricks breaking, and hides each whose clip has
    /// played.
    fn settle_breaks(&mut self, cx: &mut Cx) {
        let dt = cx.dt();
        for b in self.breaking.iter_mut() {
            if b.left > dt {
                b.left -= dt;
            } else {
                b.left = Time::ZERO;
                cx.set(b.handle, Property::Visible, Value::Bool(false));
            }
        }
        self.breaking.retain(|b| b.left > Time::ZERO);
    }

    fn show_score(&self, cx: &mut Cx) {
        if let Some(root) = cx.root() {
            cx.set_text(root, "score", &project::score_text(self.score));
        }
    }

    fn lose_ball(&mut self, cx: &mut Cx) {
        cx.play_sound("lost");
        self.wide_left = None;
        self.lives = self.lives.saturating_sub(1);
        if let Some(&marker) = self.handles.lives.get(self.lives as usize) {
            cx.set(marker, Property::Visible, Value::Bool(false));
        }
        if self.lives == 0 {
            cx.raise("lost");
        }
        self.serve(cx);
    }

    /// Puts the ball back on the paddle, at once (no streak across the
    /// screen between ticks).
    fn serve(&mut self, cx: &mut Cx) {
        self.serving = true;
        self.velocity = Vec2::ZERO;
        self.ball = serve_point(self.paddle_x);
        if let Some(ball) = self.handles.ball {
            cx.set_position(ball, self.ball.x, self.ball.y);
            cx.snap(ball);
        }
    }
}

/// Where the ball rests on a paddle at `paddle_x`.
pub fn serve_point(paddle_x: f32) -> Vec2 {
    Vec2::new(paddle_x, PADDLE_Y - PADDLE_HALF_H - BALL_R)
}

/// The places around `(row, column)` on the grid: up to eight.
pub fn neighbours(row: usize, column: usize) -> Vec<(usize, usize)> {
    let mut around = Vec::new();
    for r in row.saturating_sub(1)..=(row + 1).min(ROWS - 1) {
        for c in column.saturating_sub(1)..=(column + 1).min(COLUMNS - 1) {
            if (r, c) != (row, column) {
                around.push((r, c));
            }
        }
    }
    around
}

/// The paddle's box at `paddle_x`, at its usual width.
pub fn paddle_box(paddle_x: f32) -> collide::Aabb {
    paddle_box_w(paddle_x, PADDLE_HALF_W)
}

/// The paddle's box at `paddle_x`, `half_w` either side.
pub fn paddle_box_w(paddle_x: f32, half_w: f32) -> collide::Aabb {
    collide::Aabb::from_center(Vec2::new(paddle_x, PADDLE_Y), Vec2::new(half_w, PADDLE_HALF_H))
}

/// A drop's box with its middle at `at`.
pub fn drop_box(at: Vec2) -> collide::Aabb {
    collide::Aabb::from_center(at, Vec2::new(DROP_HALF_W, DROP_HALF_H))
}

/// Brick `(row, column)`'s box, where the project puts it.
pub fn brick_box(row: usize, column: usize) -> collide::Aabb {
    collide::Aabb::from_center(project::brick_position(row, column), Vec2::new(BRICK_W, BRICK_H) * 0.5)
}

/// The velocity off the paddle for a hit `offset` px from its middle:
/// straight up in the middle, up to `PADDLE_SLOPE` across at the ends
/// (and past them, on the rounded corners), at `speed`.
pub fn aim(offset: f32, speed: f32) -> Vec2 {
    let across = (offset / PADDLE_HALF_W).clamp(-1.0, 1.0) * PADDLE_SLOPE;
    Vec2::new(across, -1.0).normalize() * speed
}
