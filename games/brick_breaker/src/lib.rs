//! The brick breaker template (M6): an original game, and the first game
//! code written against the engine API (`backstage_core::game`).
//!
//! The code keeps to ADR 0009's subset, and a test checks it with
//! `backstage_script::subset`: plain data, handles for the world's
//! instances, and borrows only as parameters (`cx: &mut Cx`).
//!
//! What it does so far: the paddle follows the arrow keys (or A and D) or
//! the pointer, and the ball rides on it until `launch`. The ball then
//! bounces off the walls. A ball past the bottom costs a life, and after the
//! last one the game raises `lost`, which takes the director back to the
//! title. The ball passes through the paddle and the bricks for now:
//! hitting them comes with collision queries, the next roadmap item.

pub mod project;

use backstage_core::{Cx, Game, Handle, Vec2};
use project::layout::*;
use serde::{Deserialize, Serialize};

pub use project::project;

/// How fast the paddle moves on keys, in px/s.
pub const PADDLE_SPEED: f32 = 420.0;
/// The ball's velocity when launched, in px/s (up and to the right).
pub const LAUNCH_VELOCITY: Vec2 = Vec2::new(170.0, -280.0);

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BrickBreaker {
    pub lives: u32,
    /// The ball rides on the paddle until `launch`.
    pub serving: bool,
    pub paddle_x: f32,
    pub ball: Vec2,
    pub velocity: Vec2,
    /// Where the pointer was last tick, to tell when it moves.
    pub pointer_x: Option<f32>,
    /// The press that started the scene doesn't also launch.
    pub just_started: bool,
    pub handles: Handles,
}

/// The play scene's instances, found when it starts. A scene change
/// replaces them all, so they're found again each time.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Handles {
    pub paddle: Option<Handle>,
    pub ball: Option<Handle>,
    pub lives: Vec<Handle>,
    pub bricks: Vec<Handle>,
}

impl Game for BrickBreaker {
    fn scene_started(&mut self, cx: &mut Cx) {
        if cx.scene() != Some("Play") {
            self.handles = Handles::default();
            return;
        }
        let mut bricks = Vec::new();
        for row in 0..ROWS {
            for column in 0..COLUMNS {
                if let Some(h) = cx.find(&format!("brick {row}-{column}")) {
                    bricks.push(h);
                }
            }
        }
        let lives = (1..=LIVES).filter_map(|n| cx.find(&format!("life {n}"))).collect();
        self.handles = Handles { paddle: cx.find("paddle"), ball: cx.find("ball"), lives, bricks };
        self.lives = LIVES;
        self.paddle_x = STAGE_W / 2.0;
        self.pointer_x = cx.input().pointer().map(|p| p.x);
        self.just_started = true;
        self.serve(cx);
    }

    fn tick(&mut self, cx: &mut Cx) {
        if cx.scene() != Some("Play") {
            return;
        }
        let dt = cx.dt().as_secs_f64() as f32;
        self.move_paddle(cx, dt);
        if self.serving {
            self.ball = serve_point(self.paddle_x);
            if cx.pressed("launch") && !self.just_started {
                self.serving = false;
                self.velocity = LAUNCH_VELOCITY;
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
        self.paddle_x = x.clamp(LEFT + PADDLE_HALF_W, RIGHT - PADDLE_HALF_W);
        if let Some(paddle) = self.handles.paddle {
            cx.set_position(paddle, self.paddle_x, PADDLE_Y);
        }
    }

    fn move_ball(&mut self, cx: &mut Cx, dt: f32) {
        let mut at = self.ball + self.velocity * dt;
        // Reflect off the walls: the ball's edge never passes one.
        if at.x - BALL_R < LEFT {
            at.x = 2.0 * (LEFT + BALL_R) - at.x;
            self.velocity.x = self.velocity.x.abs();
        }
        if at.x + BALL_R > RIGHT {
            at.x = 2.0 * (RIGHT - BALL_R) - at.x;
            self.velocity.x = -self.velocity.x.abs();
        }
        if at.y - BALL_R < TOP {
            at.y = 2.0 * (TOP + BALL_R) - at.y;
            self.velocity.y = self.velocity.y.abs();
        }
        self.ball = at;
        if at.y - BALL_R > STAGE_H {
            self.lose_ball(cx);
        }
    }

    fn lose_ball(&mut self, cx: &mut Cx) {
        self.lives = self.lives.saturating_sub(1);
        if let Some(&marker) = self.handles.lives.get(self.lives as usize) {
            cx.set(marker, backstage_core::Property::Visible, backstage_core::Value::Bool(false));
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
