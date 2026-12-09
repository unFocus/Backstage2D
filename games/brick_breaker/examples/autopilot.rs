//! A scripted player that plays the brick breaker through `step` and writes
//! its input as an input log (`backstage_core::replay`): the checked-in
//! replays in `tests/replays/` came from here.
//!
//! `cargo run -p brick_breaker --example autopilot -- <clear | lose> <out.ron>`
//!
//! - `clear` steers with the pointer under the ball, offset so the paddle
//!   aims it at the lowest brick still standing (and while the ball is far
//!   off, under any drop falling), through every level until
//!   the last is clear, then presses Enter on the Over scene to go back to
//!   the title.
//! - `lose` launches and moves the paddle away from the ball, three times,
//!   then waits on Over until it goes back to the title by itself.
//!
//! It reads the game's state to steer, which only it can; what it writes is
//! plain input, which plays back the same without it. Rerun it only to make
//! a new replay: blessing the replay tests rewrites their expectations,
//! never these inputs.

use anyhow::{Context, Result, bail};
use backstage_core::input::Key;
use backstage_core::replay::InputLog;
use backstage_core::{InputEvent, InputState, Project, Vec2, World, game, step};
use brick_breaker::project::layout::*;
use brick_breaker::*;
use std::path::PathBuf;

/// Gives up after this many ticks (fifteen minutes at 60 Hz).
const MAX_TICKS: u64 = 15 * 60 * 60;

struct Pilot {
    project: Project,
    world: World,
    game: BrickBreaker,
    keys: InputState,
    log: InputLog,
}

impl Pilot {
    fn new() -> Self {
        let project = project();
        let mut game = BrickBreaker::default();
        let world = game::start(&project, &mut game);
        Pilot { project, world, game, keys: InputState::default(), log: InputLog::default() }
    }

    fn scene(&self) -> &str {
        self.world.scene().map_or("", |id| self.project.director.states[&id].name.as_str())
    }

    fn tick(&mut self, events: &[InputEvent]) -> Result<()> {
        if self.world.ticks() >= MAX_TICKS {
            bail!("gave up after {MAX_TICKS} ticks in {} (score {})", self.scene(), self.game.score);
        }
        for &e in events {
            self.keys.apply(e);
        }
        let frame = self.keys.take_frame();
        step(&self.project, &mut self.world, &mut self.game, &frame);
        self.log.push(frame);
        Ok(())
    }

    fn idle(&mut self, n: u32) -> Result<()> {
        (0..n).try_for_each(|_| self.tick(&[]))
    }

    fn tap(&mut self, key: Key) -> Result<()> {
        self.tick(&[InputEvent::KeyDown(key)])?;
        self.tick(&[InputEvent::KeyUp(key)])
    }

    /// From the title, a moment's wait, then Enter into the first level.
    fn start(&mut self) -> Result<()> {
        self.idle(45)?;
        self.tap(Key::Enter)?;
        self.idle(20)
    }

    fn until_scene(&mut self, name: &str, each: impl Fn(&Self) -> Vec<InputEvent>) -> Result<()> {
        while self.scene() != name {
            let events = each(self);
            self.tick(&events)?;
        }
        Ok(())
    }
}

/// Where to put the paddle, if anywhere: only while the ball comes down
/// close by (so the input log stays short), under it and offset so it
/// leaves towards `target`, in whole pixels.
fn steer(game: &BrickBreaker, target: Vec2) -> Option<f32> {
    let ball = lowest_falling(game)?;
    if ball.y < PADDLE_Y - 40.0 {
        return None;
    }
    // `aim`: across = offset / half-width * PADDLE_SLOPE per unit up.
    let across = (target.x - ball.x) / (PADDLE_Y - target.y);
    let offset = (across / PADDLE_SLOPE).clamp(-0.9, 0.9) * game.paddle_half_w();
    Some((ball.x - offset).round())
}

/// Where to put the paddle to catch a drop, if one is falling and the ball
/// is still far off (going up, or high): under the lowest drop, in whole
/// pixels.
fn catch(game: &BrickBreaker) -> Option<f32> {
    let ball_far = lowest_falling(game).is_none_or(|ball| ball.y < PADDLE_Y - 160.0);
    let lowest = game.drops.iter().max_by(|a, b| a.at.y.partial_cmp(&b.at.y).expect("finite"))?;
    ball_far.then(|| lowest.at.x.round())
}

/// The lowest ball in play coming down, if any (the main ball counts
/// only off the paddle).
fn lowest_falling(game: &BrickBreaker) -> Option<Vec2> {
    let mut balls = game.balls();
    if game.serving {
        balls.remove(0);
    }
    balls
        .into_iter()
        .filter(|(_, velocity)| velocity.y > 0.0)
        .map(|(at, _)| at)
        .max_by(|a, b| a.y.partial_cmp(&b.y).expect("finite"))
}

/// The lowest brick still standing, the one nearest the ball first.
fn target(game: &BrickBreaker) -> Vec2 {
    let pick = game.standing.iter().max_by(|a, b| {
        let near = |brick: &&Brick| -(brick_box(brick.row, brick.column).center().x - game.ball.x).abs();
        (a.row, near(a)).partial_cmp(&(b.row, near(b))).expect("finite")
    });
    pick.map_or(Vec2::new(STAGE_W / 2.0, TOP), |b| brick_box(b.row, b.column).center())
}

fn clear(pilot: &mut Pilot) -> Result<()> {
    pilot.start()?;
    pilot.tap(Key::ArrowUp)?;
    pilot.until_scene("Over", |p| {
        let mut events: Vec<_> = steer(&p.game, target(&p.game))
            .or_else(|| catch(&p.game))
            .map(|x| InputEvent::PointerMoved(Vec2::new(x, 300.0)))
            .into_iter()
            .collect();
        // If a ball is lost, serve again.
        if p.game.serving && p.world.ticks() % 30 == 0 {
            events.push(InputEvent::KeyDown(Key::ArrowUp));
        } else {
            events.push(InputEvent::KeyUp(Key::ArrowUp));
        }
        events
    })?;
    if !pilot.game.cleared {
        bail!("lost every ball at score {}", pilot.game.score);
    }
    pilot.idle(90)?;
    pilot.tap(Key::Enter)?;
    pilot.idle(30)
}

fn lose(pilot: &mut Pilot) -> Result<()> {
    pilot.start()?;
    pilot.until_scene("Over", |p| {
        if p.game.serving {
            let key = if p.world.ticks() % 40 == 0 {
                InputEvent::KeyDown(Key::ArrowUp)
            } else {
                InputEvent::KeyUp(Key::ArrowUp)
            };
            return vec![key];
        }
        // Away from where the ball is heading.
        let away = if p.game.ball.x > STAGE_W / 2.0 { LEFT } else { RIGHT };
        vec![InputEvent::KeyUp(Key::ArrowUp), InputEvent::PointerMoved(Vec2::new(away, 300.0))]
    })?;
    if pilot.game.cleared {
        bail!("cleared the board while trying to lose");
    }
    pilot.until_scene("Title", |_| Vec::new())?;
    pilot.idle(30)
}

fn main() -> Result<()> {
    let usage = "usage: autopilot <clear | lose> <out.ron>";
    let mut args = std::env::args().skip(1);
    let (Some(mode), Some(out)) = (args.next(), args.next()) else { bail!(usage) };
    let mut pilot = Pilot::new();
    match mode.as_str() {
        "clear" => clear(&mut pilot)?,
        "lose" => lose(&mut pilot)?,
        _ => bail!(usage),
    }
    let out = PathBuf::from(out);
    pilot.log.save(&out).with_context(|| format!("writing {}", out.display()))?;
    eprintln!(
        "autopilot: {mode}: {} ticks ({} runs of input), score {}, written to {}",
        pilot.log.ticks(),
        pilot.log.to_text().lines().count() - 2,
        pilot.game.score,
        out.display()
    );
    Ok(())
}
