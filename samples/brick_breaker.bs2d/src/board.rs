//! The board: where things are, what bricks and drops do, how long things
//! last, and the levels. The project's art is laid out to match
//! (`games/brick_breaker` in the engine's repository, which makes it).

use backstage_core::{Time, Vec2};
use layout::*;
use serde::{Deserialize, Serialize};

/// Where things are, and how many.
pub mod layout {
    pub const STAGE_W: f32 = 550.0;
    pub const STAGE_H: f32 = 400.0;
    /// The walls' inner edges: the field the ball moves in.
    pub const LEFT: f32 = 10.0;
    pub const RIGHT: f32 = 540.0;
    pub const TOP: f32 = 10.0;
    pub const PADDLE_Y: f32 = 370.0;
    pub const PADDLE_HALF_W: f32 = 40.0;
    /// The paddle's half-width while a caught drop widens it.
    pub const WIDE_HALF_W: f32 = 64.0;
    pub const PADDLE_HALF_H: f32 = 6.0;
    pub const BALL_R: f32 = 7.0;
    pub const BRICK_W: f32 = 50.0;
    pub const BRICK_H: f32 = 18.0;
    pub const ROWS: usize = 5;
    pub const COLUMNS: usize = 10;
    pub const LIVES: u32 = 3;
    /// A drop: a small capsule, a piece of paddle.
    pub const DROP_HALF_W: f32 = 14.0;
    pub const DROP_HALF_H: f32 = 5.0;
    /// How many drops of each power a level can show falling at once: its
    /// pools.
    pub const DROPS: usize = 3;
    /// How many balls a level can have in play besides its own: a multi
    /// drop's pool. At most `1 + EXTRA_BALLS` balls are in play.
    pub const EXTRA_BALLS: usize = 2;
}

/// The clock everything in play runs on: the game code moves the paddle
/// and ball by its advance, so a hit-stop on it freezes the field.
pub const PLAY_CLOCK: &str = "play";

/// How long a brick's `break` clip lasts. The game hides the brick after
/// it.
pub const BREAK_LENGTH: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND / 2);

/// How long the fibres' `surge` clips last.
pub const SURGE_LENGTH: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND * 6 / 5);

/// How long a cleared level stays on screen, the last brick breaking and
/// the `cleared` sound playing, before the game raises `cleared`.
pub const CLEAR_HOLD: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND * 3 / 2);

/// A bomb's ceremony: the field (the `play` clock) holds this long while the
/// screen shakes on real time, so the shake carries the freeze.
pub const HEAVY_STOP: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND / 10);
/// How far the screen shakes for one bomb, in px, and how much more for
/// each further bomb it sets off.
pub const SHAKE: f32 = 6.0;
pub const SHAKE_PER_CHAIN: f32 = 2.0;
/// How long the shake takes to die away.
pub const SHAKE_FOR: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND * 2 / 5);

/// How long a caught drop keeps the paddle wide, on the `play` clock.
pub const WIDE_FOR: Time = Time::from_secs(12);

/// What a brick is made of, which sets how many hits it takes, what it
/// scores, and what breaking it does. Each kind is its own composition.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// Breaks at a touch.
    Glass,
    /// Cracks, then breaks.
    Stone,
    /// Takes three hits, cracking twice.
    Bronze,
    /// Breaks at a touch, scores the most, and sets off a surge.
    Tech,
    /// Breaks at a touch and blows up, breaking the bricks around it
    /// outright, and setting off any bombs among them.
    Bomb,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::Glass, Kind::Stone, Kind::Bronze, Kind::Tech, Kind::Bomb];

    /// How many hits it takes to break.
    pub fn hits(self) -> u32 {
        match self {
            Kind::Glass | Kind::Tech | Kind::Bomb => 1,
            Kind::Stone => 2,
            Kind::Bronze => 3,
        }
    }

    /// What breaking it scores.
    pub fn points(self) -> u32 {
        match self {
            Kind::Glass => 1,
            Kind::Stone => 3,
            Kind::Bronze => 5,
            Kind::Tech => 7,
            Kind::Bomb => 5,
        }
    }

    /// The kind a [`Level::layout`] character names: `g`, `s`, `b`, `t`,
    /// or `x`, in either case (capitals carry a drop).
    pub fn from_char(c: char) -> Option<Kind> {
        match c.to_ascii_lowercase() {
            'g' => Some(Kind::Glass),
            's' => Some(Kind::Stone),
            'b' => Some(Kind::Bronze),
            't' => Some(Kind::Tech),
            'x' => Some(Kind::Bomb),
            _ => None,
        }
    }
}

/// What a drop does when the paddle catches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Power {
    /// Widens the paddle for a while ([`WIDE_FOR`]).
    Wide,
    /// Splits the ball into three.
    Multi,
}

impl Power {
    /// The name its pool's instances share, before their number.
    pub fn pool(self) -> String {
        match self {
            Power::Wide => "drop".into(),
            Power::Multi => "multi drop".into(),
        }
    }
}

/// A level: its scene's name, and its bricks.
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    /// Its scene's name (and its composition's).
    pub name: String,
    /// A row of characters a row of bricks: `g`lass, `s`tone, `b`ronze,
    /// `t`ech, a bomb (`x`), or `.` for none. A capital letter is a brick
    /// that lets fall a drop when it breaks. Mirrored left to right.
    pub layout: Vec<String>,
    /// What each drop does, in the layout's reading order (top row first,
    /// left to right): one for each capital.
    pub powers: Vec<Power>,
}

/// How many levels there are.
pub const LEVEL_COUNT: usize = 3;

/// The levels, played in turn.
pub fn levels() -> Vec<Level> {
    let level = |name: &str, rows: [&str; ROWS]| Level {
        name: name.into(),
        layout: rows.iter().map(|r| r.to_string()).collect(),
        powers: vec![Power::Wide, Power::Multi],
    };
    vec![
        // The bottom row all glass, an easy start.
        level("Solas", ["bsstbbtssb", "sbxgssgxbs", "gstgssgtsg", "gGsggggsGg", "gggggggggg"]),
        // A gate: an open arch, quick to clear, with gaps to get behind.
        level("Muir", ["tbsbbbbsbt", "s.gg..gg.s", "s.tx..xt.s", "b.Gg..gG.b", "g.gg..gg.g"]),
        // A crown: dense and bronze-heavy, the hardest.
        level("Tine", ["tbbsbbsbbt", "bsttssttsb", "sbGbggbGbs", "bsxsttsxsb", "gggggggggg"]),
    ]
}

/// Level `n`, of [`levels`].
pub fn level_info(n: usize) -> Level {
    levels().swap_remove(n)
}

/// The level whose scene is named `name`, by index.
pub fn level_named(name: &str) -> Option<usize> {
    levels().iter().position(|l| l.name == name)
}

/// Level `level`'s bricks, `(row, column, kind)`, top row first.
pub fn level_kinds(level: usize) -> Vec<(usize, usize, Kind)> {
    let mut bricks = Vec::new();
    for (row, line) in level_info(level).layout.iter().enumerate() {
        for (column, c) in line.chars().enumerate() {
            if let Some(kind) = Kind::from_char(c) {
                bricks.push((row, column, kind));
            }
        }
    }
    bricks
}

/// The bricks in level `level` that let fall a drop when they break, and
/// what each drop does, `(row, column, power)`, top row first: its layout's
/// capitals, with its [`Level::powers`] in turn.
pub fn level_drops(level: usize) -> Vec<(usize, usize, Power)> {
    let info = level_info(level);
    let mut drops = Vec::new();
    for (row, line) in info.layout.iter().enumerate() {
        for (column, c) in line.chars().enumerate() {
            if c.is_ascii_uppercase() && Kind::from_char(c).is_some() {
                drops.push((row, column, info.powers[drops.len()]));
            }
        }
    }
    drops
}

/// The music, which plays from the start.
pub const THEME: &str = "theme";

/// The score as the play scene shows it.
pub fn score_text(score: u32) -> String {
    format!("Score {score}")
}

/// The Over scene's headline: whether the board was cleared.
pub fn headline_text(cleared: bool) -> String {
    if cleared { "Cleared!".into() } else { "Game over".into() }
}

/// Where brick `(row, column)` sits: centred columns 2 px apart, from y = 60.
pub fn brick_position(row: usize, column: usize) -> Vec2 {
    let pitch = BRICK_W + 2.0;
    let left = (STAGE_W - pitch * COLUMNS as f32 + 2.0) / 2.0 + BRICK_W / 2.0;
    Vec2::new(left + pitch * column as f32, 60.0 + (BRICK_H + 4.0) * row as f32)
}
