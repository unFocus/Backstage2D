//! The brick breaker's project, built in code with fixed IDs so its files
//! are stable. `samples/brick_breaker.bs2d/` is `project()` saved to disk; a
//! test keeps them in sync. Our own art: flat shapes on a 550×400 stage.
//!
//! - **Title** (the start): a big paddle under a hopping ball and three rows
//!   of the first level's bricks. `start` (Enter, or a click) goes to the
//!   first level.
//! - **The levels**, [`levels`] in turn: Solas, Muir, and Tine (light, sea,
//!   and fire). Each is a scene of its own: walls on three sides, up to
//!   5 × 10 bricks of five kinds laid out by its [`Level::layout`] (see
//!   [`Kind`]), some carrying a drop ([`Power`]), the paddle, the ball,
//!   three life markers, the score, and hidden pools for the game to show:
//!   drops of each power ([`DROPS`]) and extra balls ([`EXTRA_BALLS`]).
//!   The game raises `cleared` a moment ([`CLEAR_HOLD`]) after the last
//!   brick breaks, which goes on to the next level, or to Over after the
//!   last; `lost`, when the last ball falls, goes to Over. Everything in
//!   play moves on the `play` clock ([`PLAY_CLOCK`]), so a hit-stop on it
//!   would freeze the field.
//! - **Over**: "Cleared!" or "Game over" and the final score, filled in by
//!   the game. `start`, or 6 s, goes back to Title.
//!
//! Each level tells its own colour story the way stage lighting does
//! ([`Palette`]): the art stays mostly neutral, and the level's scene brings
//! its own lighting settings (ambient, exposure, bloom), coloured lights,
//! and tints on its instances (the backdrop's weave and fibres, the ball and
//! its light, glass, and the tech bricks' inlay and light).
//!
//! Text is set in Atkinson Hyperlegible Next (SIL Open Font License; see
//! `assets/fonts/atkinson-hyperlegible-next/OFL.txt` at the repository's
//! root), a project asset built into the game with [`asset_files`]. The
//! sound effects ([`SOUNDS`]) are synths, and the music ([`THEME`]) is a
//! song of synths: sound as math, with no files.

use backstage_core::Figures;
use backstage_core::input::Key;
use backstage_core::{
    Align, AnimId, Animation, Asset, AssetFiles, AssetId, AssetKind, Beats, Binding, Bloom, ClockDef,
    ClockId, Color, CompId, Composition, Ease, EasePreset, Envelope, Graph, Instance, Instrument,
    Key as Keyframe, Light, Lighting, LoopMode, Material, MaterialId, Node, NodeId, NodeKind, Note, Paint,
    Part, PathCmd, Pattern, Pitch, PointerButton, Project, Property, Props, ReliefLayer, Shape, Song,
    SongNote, Sound, SoundId, StateId, Stroke, StyledPath, Synth, Text, TimeMode, Track, Transition, Trigger,
    Value, Vec2, Vibrato, Voice, Wave,
};
use backstage_core::{EditorPrefs, ProjectSettings, PublishSettings, Time};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub mod backdrop;
pub mod bricks;

/// Where things are, shared with the game code.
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

use layout::*;

pub mod ids {
    use super::*;

    pub const TITLE: CompId = CompId::from_raw(0xbb01_0001);
    pub const PLAY: CompId = CompId::from_raw(0xbb02_0001);
    pub const PADDLE: CompId = CompId::from_raw(0xbb03_0001);
    pub const BALL: CompId = CompId::from_raw(0xbb04_0001);
    pub const GLASS: CompId = CompId::from_raw(0xbb05_0001);
    pub const STONE: CompId = CompId::from_raw(0xbb07_0001);
    pub const BRONZE: CompId = CompId::from_raw(0xbb08_0001);
    /// The tech bricks, one per level for its inscription.
    pub const TECH: CompId = CompId::from_raw(0xbb09_0001);
    pub const TECH_MUIR: CompId = CompId::from_raw(0xbb0f_0001);
    pub const TECH_TINE: CompId = CompId::from_raw(0xbb10_0001);
    /// The second and third levels (the first is `PLAY`).
    pub const BOMB: CompId = CompId::from_raw(0xbb13_0001);
    pub const MUIR: CompId = CompId::from_raw(0xbb11_0001);
    pub const TINE: CompId = CompId::from_raw(0xbb12_0001);
    pub const OVER: CompId = CompId::from_raw(0xbb06_0001);
    pub const WEAVE_TILE: CompId = CompId::from_raw(0xbb0a_0001);
    /// The backdrop: the weave, and two groups of fibres over it.
    pub const WEAVE: CompId = CompId::from_raw(0xbb0b_0001);
    pub const FIBRES_A: CompId = CompId::from_raw(0xbb0d_0001);
    pub const FIBRES_B: CompId = CompId::from_raw(0xbb0e_0001);
    pub const LIFE: CompId = CompId::from_raw(0xbb0c_0001);
    /// A drop that widens the paddle, and one that splits the ball, pooled
    /// in each level.
    pub const DROP: CompId = CompId::from_raw(0xbb14_0001);
    pub const MULTI_DROP: CompId = CompId::from_raw(0xbb15_0001);

    pub const BALL_HOP: AnimId = AnimId::from_raw(0xbb04_2000);
    /// Each fibre group's clips.
    pub const FIBRES_A_IDLE: AnimId = AnimId::from_raw(0xbb0d_2000);
    pub const FIBRES_A_SURGE: AnimId = AnimId::from_raw(0xbb0d_2001);
    pub const FIBRES_B_IDLE: AnimId = AnimId::from_raw(0xbb0e_2000);
    pub const FIBRES_B_SURGE: AnimId = AnimId::from_raw(0xbb0e_2001);

    /// Text shows its own colour, unlit.
    pub const INK_MATERIAL: MaterialId = MaterialId::from_raw(0xbb00_7001);
    /// The backdrop's fibres: self-lit, glowing past white.
    pub const FIBRE: MaterialId = MaterialId::from_raw(0xbb00_7002);
    /// The ball: it shines.
    pub const GLOW: MaterialId = MaterialId::from_raw(0xbb00_7003);
    /// The bricks' materials (see [`bricks`](super::bricks)).
    pub const GLASS_MATERIAL: MaterialId = MaterialId::from_raw(0xbb00_7004);
    pub const STONE_MATERIAL: MaterialId = MaterialId::from_raw(0xbb00_7005);
    pub const BRONZE_MATERIAL: MaterialId = MaterialId::from_raw(0xbb00_7006);
    pub const PANEL_MATERIAL: MaterialId = MaterialId::from_raw(0xbb00_7007);
    /// The tech side's self-lit inlay: the ogham, the paddle's strip.
    pub const INLAY_MATERIAL: MaterialId = MaterialId::from_raw(0xbb00_7008);
    /// The paddle's lacquer and the walls' polished slate.
    pub const LACQUER: MaterialId = MaterialId::from_raw(0xbb00_7009);
    pub const SLATE: MaterialId = MaterialId::from_raw(0xbb00_700a);
    /// The bomb's dark iron, and its ember rune.
    pub const IRON: MaterialId = MaterialId::from_raw(0xbb00_700b);
    pub const EMBER: MaterialId = MaterialId::from_raw(0xbb00_700c);

    pub const TITLE_SCENE: StateId = StateId::from_raw(0xbb01_3000);
    /// The levels' scenes.
    pub const PLAY_SCENE: StateId = StateId::from_raw(0xbb02_3000);
    pub const MUIR_SCENE: StateId = StateId::from_raw(0xbb11_3000);
    pub const TINE_SCENE: StateId = StateId::from_raw(0xbb12_3000);
    pub const OVER_SCENE: StateId = StateId::from_raw(0xbb06_3000);

    pub const FONT: AssetId = AssetId::from_raw(0xbb00_4001);
}

/// The clock everything in play runs on: the game code moves the paddle
/// and ball by its advance, so a hit-stop on it freezes the field.
pub const PLAY_CLOCK: (&str, ClockId) = ("play", ClockId::from_raw(0xbb00_6001));

/// How long the fibres' `surge` clips last.
pub const SURGE_LENGTH: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND * 6 / 5);

/// How long a cleared level stays on screen, the last brick breaking and
/// the `cleared` sound playing, before the game raises `cleared`.
pub const CLEAR_HOLD: Time = Time::from_flicks(backstage_core::FLICKS_PER_SECOND * 3 / 2);

/// How long the Over scene stays before going back to the title.
pub const OVER_FOR: Time = Time::from_secs(6);

/// The sound effects, each a sound of that name made by [`synth`], which
/// the game code plays.
pub const SOUNDS: [(&str, SoundId); 10] = [
    ("launch", SoundId::from_raw(0xbb00_5001)),
    ("paddle", SoundId::from_raw(0xbb00_5002)),
    ("wall", SoundId::from_raw(0xbb00_5003)),
    ("brick", SoundId::from_raw(0xbb00_5004)),
    ("lost", SoundId::from_raw(0xbb00_5005)),
    ("cleared", SoundId::from_raw(0xbb00_5006)),
    ("chip", SoundId::from_raw(0xbb00_5007)),
    ("surge", SoundId::from_raw(0xbb00_5008)),
    ("boom", SoundId::from_raw(0xbb00_5009)),
    ("catch", SoundId::from_raw(0xbb00_500a)),
];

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
/// scores, and what breaking it does. Each kind is its own composition
/// ([`Kind::comp`]); tech has one per level, for its inscription.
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

    /// Its composition in level `level` (only tech's differs by level).
    pub fn comp(self, level: usize) -> CompId {
        match self {
            Kind::Glass => GLASS,
            Kind::Stone => STONE,
            Kind::Bronze => BRONZE,
            Kind::Tech => [TECH, TECH_MUIR, TECH_TINE][level],
            Kind::Bomb => BOMB,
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
    /// Its drop's composition.
    pub fn comp(self) -> CompId {
        match self {
            Power::Wide => DROP,
            Power::Multi => MULTI_DROP,
        }
    }

    /// The name its pool's instances share, before their number.
    pub fn pool(self) -> String {
        match self {
            Power::Wide => "drop".into(),
            Power::Multi => "multi drop".into(),
        }
    }
}

/// A level: its scene, its bricks, and its colour story.
#[derive(Debug, Clone, PartialEq)]
pub struct Level {
    /// Its scene's name (and its composition's).
    pub name: String,
    pub scene: StateId,
    pub comp: CompId,
    /// A row of characters a row of bricks: `g`lass, `s`tone, `b`ronze,
    /// `t`ech, a bomb (`x`), or `.` for none. A capital letter is a brick
    /// that lets fall a drop when it breaks. Mirrored left to right.
    pub layout: Vec<String>,
    /// What each drop does, in the layout's reading order (top row first,
    /// left to right): one for each capital.
    pub powers: Vec<Power>,
    /// What its tech bricks are inscribed with, in ogham.
    pub word: String,
    pub palette: Palette,
}

/// A level's colour story, told like stage lighting: its lighting
/// settings, its own lights, and tints (colour multiplies, `0xrrggbb`; white
/// leaves the art as it is) on what it places.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    /// The light everything gets, and the scene's exposure and bloom.
    pub ambient: u32,
    pub exposure: f32,
    pub bloom: f32,
    /// The weave, and the backdrop's two groups of fibres.
    pub weave: u32,
    pub fibres: [u32; 2],
    /// The ball, and the light it carries.
    pub ball: u32,
    /// The tech bricks' inlay and light.
    pub inlay: u32,
    pub glass: u32,
    /// Lights hung over the field, like a theatre's.
    pub lights: Vec<StageLight>,
}

/// A light placed in a level's scene.
#[derive(Debug, Clone, PartialEq)]
pub struct StageLight {
    pub name: String,
    pub color: u32,
    pub at: Vec2,
    pub intensity: f32,
    pub radius: f32,
    pub height: f32,
}

/// How many levels there are.
pub const LEVEL_COUNT: usize = 3;

/// The levels, played in turn.
pub fn levels() -> Vec<Level> {
    let layout = |rows: [&str; ROWS]| rows.iter().map(|r| r.to_string()).collect::<Vec<String>>();
    let light = |name: &str, color, at: Vec2, intensity, radius, height| StageLight {
        name: name.into(),
        color,
        at,
        intensity,
        radius,
        height,
    };
    vec![
        // Light: a slate dusk, cyan and magenta threads, a warm ball.
        Level {
            name: "Solas".into(),
            scene: PLAY_SCENE,
            comp: PLAY,
            // The bottom row all glass, an easy start.
            layout: layout(["bsstbbtssb", "sbxgssgxbs", "gstgssgtsg", "gGsggggsGg", "gggggggggg"]),
            word: "SOLAS".into(),
            powers: vec![Power::Wide, Power::Multi],
            palette: Palette {
                ambient: 0x9a98a8,
                exposure: 1.0,
                bloom: 0.8,
                weave: 0xffffff,
                fibres: [0x40f0ff, 0xff48c8],
                ball: 0xffe4c4,
                inlay: 0x5ee6e0,
                glass: 0xffffff,
                lights: Vec::new(),
            },
        },
        // The sea: a deep blue-green, aqua and pale gold threads, a cool
        // ball, and a teal wash from the left.
        Level {
            name: "Muir".into(),
            scene: MUIR_SCENE,
            comp: MUIR,
            // A gate: an open arch, quick to clear, with gaps to get behind.
            layout: layout(["tbsbbbbsbt", "s.gg..gg.s", "s.tx..xt.s", "b.Gg..gG.b", "g.gg..gg.g"]),
            word: "MUIR".into(),
            powers: vec![Power::Wide, Power::Multi],
            palette: Palette {
                ambient: 0x5e8296,
                exposure: 1.05,
                bloom: 0.9,
                weave: 0xc4e0ea,
                fibres: [0x40ffd0, 0xffd890],
                ball: 0xd8f0ff,
                inlay: 0xffe08a,
                glass: 0xc8f4ec,
                lights: vec![light("wash", 0x30c8c0, Vec2::new(-40.0, 160.0), 1.6, 260.0, 120.0)],
            },
        },
        // Fire: a dark ember, orange and violet threads, an amber ball, and
        // a forge's red glow from below.
        Level {
            name: "Tine".into(),
            scene: TINE_SCENE,
            comp: TINE,
            // A crown: dense and bronze-heavy, the hardest.
            layout: layout(["tbbsbbsbbt", "bsttssttsb", "sbGbggbGbs", "bsxsttsxsb", "gggggggggg"]),
            word: "TINE".into(),
            powers: vec![Power::Wide, Power::Multi],
            palette: Palette {
                ambient: 0x7a5c54,
                exposure: 1.1,
                bloom: 1.1,
                weave: 0xf0d4c4,
                fibres: [0xff8030, 0xa060ff],
                ball: 0xffb878,
                inlay: 0xff9040,
                glass: 0xffd8c0,
                lights: vec![
                    light("forge", 0xff4020, Vec2::new(275.0, 440.0), 2.0, 240.0, 80.0),
                    light("embers", 0x8040ff, Vec2::new(560.0, -20.0), 1.0, 220.0, 120.0),
                ],
            },
        },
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

/// Level `level`'s lighting: its scene's, in place of the project's.
pub fn level_lighting(level: usize) -> Lighting {
    let p = level_info(level).palette;
    Lighting {
        exposure: p.exposure,
        bloom: Some(Bloom { threshold: 1.0, strength: p.bloom, radius: 20.0 }),
        ..Lighting::new(rgb(p.ambient))
    }
}

/// A tint: a colour multiply by `0xrrggbb`.
pub fn tint(rgb_: u32) -> backstage_core::ColorTransform {
    let c = rgb(rgb_);
    backstage_core::ColorTransform { multiply: [c.r, c.g, c.b, 1.0], add: [0.0; 4] }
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

/// The music: [`theme`], looping on the music bus.
pub const THEME: (&str, SoundId) = ("theme", SoundId::from_raw(0xbb00_5101));

/// An original loop in A minor at 132 beats a minute, eight bars (about
/// 15 s): a triangle bass, a square lead, and drums (a falling sine kick,
/// a snare of filtered noise over a triangle, and a hi-hat of hiss).
pub fn theme() -> Song {
    let ms = |n: i64| Time::from_ratio(n, 1000);
    let at = |n: &str| Pitch::Note(n.parse::<Note>().unwrap());
    let envelope = |attack, decay| Envelope { attack: ms(attack), hold: Time::ZERO, decay: ms(decay) };
    let instrument = |name: &str, synth, percussive| Instrument {
        name: name.into(),
        synth,
        root: "C4".parse().unwrap(),
        percussive,
    };
    let lead = Voice {
        vibrato: Some(Vibrato { depth: 0.12, rate: 5.5 }),
        low_pass: Some(3500.0),
        ..Voice::new(Wave::Square { duty: 0.25 }, at("C4"), envelope(5, 140))
    };
    let kick =
        Voice { sweep: Some(Pitch::Hz(40.0)), ..Voice::new(Wave::Sine, Pitch::Hz(160.0), envelope(1, 160)) };
    let snare = Synth {
        voices: vec![
            Voice {
                low_pass: Some(5000.0),
                high_pass: Some(1200.0),
                ..Voice::new(Wave::Noise, Pitch::Hz(9000.0), envelope(1, 120))
            },
            Voice { volume: 0.5, ..Voice::new(Wave::Triangle, Pitch::Hz(190.0), envelope(1, 60)) },
        ],
    };
    let hat =
        Voice { high_pass: Some(7000.0), ..Voice::new(Wave::Noise, Pitch::Hz(16_000.0), envelope(1, 35)) };
    let instruments = vec![
        instrument("bass", Synth::voice(Voice::new(Wave::Triangle, at("C4"), envelope(3, 90))), false),
        instrument("lead", Synth::voice(lead), false),
        instrument("kick", Synth::voice(kick), true),
        instrument("snare", snare, true),
        instrument("hat", Synth::voice(hat), true),
    ];
    let patterns = vec![
        // The bass, a bar a chord: Am, F, C, G, and E to turn around.
        steps("bass am", "A2 .  A2 A3 .  A2 E3 A2"),
        steps("bass f", "F2 .  F2 F3 .  F2 C3 F2"),
        steps("bass c", "C3 .  C3 C4 .  C3 G3 C3"),
        steps("bass g", "G2 .  G2 G3 .  G2 D3 G2"),
        steps("bass e", "E2 .  E2 E3 .  E2 B2 E2"),
        // The tune, two four-bar phrases.
        steps(
            "lead 1",
            "E5 - C5 - A4 C5 E5 -   F5 - E5 - C5 - A4 -   G4 - C5 - E5 - G5 -   D5 - - B4 - - G4 -",
        ),
        steps(
            "lead 2",
            "A5 - G5 E5 - - C5 -   A5 - G5 F5 - - C5 -   G5 - E5 - C5 - E5 -   D5 - B4 - G#4 - B4 -",
        ),
        steps("kick", "x . . . x x . ."),
        steps("snare", ". . x . . . x ."),
        steps("hat", "x x x x x x x x"),
    ];
    let part = |instrument: &str, volume, patterns: &[&str]| Part {
        instrument: instrument.into(),
        volume,
        patterns: patterns.iter().map(|&p| p.into()).collect(),
    };
    Song {
        tempo: 132.0,
        instruments,
        patterns,
        parts: vec![
            part(
                "bass",
                0.45,
                &["bass am", "bass f", "bass c", "bass g", "bass am", "bass f", "bass c", "bass e"],
            ),
            part("lead", 0.16, &["lead 1", "lead 2"]),
            part("kick", 0.6, &["kick"; 8]),
            part("snare", 0.22, &["snare"; 8]),
            part("hat", 0.07, &["hat"; 8]),
        ],
    }
}

/// A pattern of eighth notes, one word each: a note (`A4`, `G#4`), `x` for
/// an instrument's root (drums), `-` to hold the note before another
/// eighth, or `.` for a rest.
fn steps(name: &str, line: &str) -> Pattern {
    let eighth = |n: u32| Beats::new(i64::from(n), 2).unwrap();
    let mut notes: Vec<SongNote> = Vec::new();
    let mut count = 0;
    for word in line.split_whitespace() {
        match word {
            "." => {}
            "-" => {
                let last = notes.last_mut().expect("a hold follows a note");
                last.length = last.length.checked_add(eighth(1)).unwrap();
            }
            _ => {
                let note = if word == "x" { "C4" } else { word };
                let note = note.parse().unwrap();
                notes.push(SongNote { at: eighth(count), length: eighth(1), note, velocity: 1.0 });
            }
        }
        count += 1;
    }
    Pattern { name: name.into(), length: eighth(count), notes }
}

/// The sound effect named `name` (one of [`SOUNDS`]), as a synth.
pub fn synth(name: &str) -> Synth {
    let ms = |n: i64| Time::from_ratio(n, 1000);
    let decay = |n: i64| Envelope { attack: ms(2), hold: Time::ZERO, decay: ms(n) };
    let note = |n: &str| Pitch::Note(n.parse::<Note>().unwrap());
    // A short burst of hiss: the attack of a hit.
    let click = |volume: f32, hz: f32, length: i64| Voice {
        volume,
        high_pass: Some(2000.0),
        ..Voice::new(Wave::Noise, Pitch::Hz(hz), Envelope { decay: ms(length), ..Default::default() })
    };
    match name {
        // A rising chirp, F4 to E5.
        "launch" => Synth::voice(Voice {
            sweep: Some(note("E5")),
            low_pass: Some(3000.0),
            volume: 0.22,
            ..Voice::new(Wave::Square { duty: 0.25 }, note("F4"), decay(150))
        }),
        // A soft, round blip.
        "paddle" => Synth::voice(Voice { volume: 0.45, ..Voice::new(Wave::Triangle, note("G4"), decay(90)) }),
        // A low knock.
        "wall" => Synth {
            voices: vec![
                Voice {
                    low_pass: Some(1200.0),
                    volume: 0.3,
                    ..Voice::new(Wave::Square { duty: 0.5 }, note("G3"), decay(50))
                },
                click(0.12, 6000.0, 10),
            ],
        },
        // A bell: G5, a faint D7 above it, and a tick of glass.
        "brick" => Synth {
            voices: vec![
                Voice { volume: 0.4, ..Voice::new(Wave::Sine, note("G5"), decay(140)) },
                Voice { volume: 0.12, ..Voice::new(Wave::Sine, note("D7"), decay(50)) },
                click(0.1, 12_000.0, 8),
            ],
        },
        // A sinking wail, A4 down two octaves.
        "lost" => Synth::voice(Voice {
            sweep: Some(note("A2")),
            vibrato: Some(Vibrato { depth: 0.3, rate: 7.0 }),
            low_pass: Some(1800.0),
            volume: 0.3,
            ..Voice::new(Wave::Saw, note("A4"), Envelope { attack: ms(5), hold: ms(100), decay: ms(500) })
        }),
        // A bright rising arpeggio, A4 C#5 E5 A5, the last one held.
        "cleared" => Synth {
            voices: ["A4", "C#5", "E5", "A5"]
                .iter()
                .enumerate()
                .map(|(i, &n)| Voice {
                    volume: 0.25,
                    delay: ms(90 * i as i64),
                    low_pass: Some(4000.0),
                    ..Voice::new(Wave::Square { duty: 0.25 }, note(n), decay(if i == 3 { 600 } else { 160 }))
                })
                .collect(),
        },
        // A dull knock with a tick on top: a brick hit that doesn't break it.
        "chip" => Synth {
            voices: vec![
                Voice {
                    low_pass: Some(2500.0),
                    volume: 0.4,
                    ..Voice::new(Wave::Triangle, note("D5"), decay(45))
                },
                click(0.15, 9000.0, 12),
            ],
        },
        // A heavy thump: a sine falling two octaves under a rumble of
        // low noise, and a crack on top. A bomb going off.
        "boom" => Synth {
            voices: vec![
                Voice {
                    sweep: Some(note("A0")),
                    volume: 0.42,
                    ..Voice::new(
                        Wave::Sine,
                        note("A2"),
                        Envelope { attack: ms(2), hold: ms(40), decay: ms(420) },
                    )
                },
                Voice {
                    low_pass: Some(700.0),
                    volume: 0.3,
                    ..Voice::new(
                        Wave::Noise,
                        Pitch::Hz(400.0),
                        Envelope { attack: ms(4), hold: ms(30), decay: ms(360) },
                    )
                },
                click(0.15, 5000.0, 25),
            ],
        },
        // Two quick rising chimes, E5 then B5: a drop caught.
        "catch" => Synth {
            voices: ["E5", "B5"]
                .iter()
                .enumerate()
                .map(|(i, &n)| Voice {
                    volume: 0.3,
                    delay: ms(70 * i as i64),
                    ..Voice::new(Wave::Triangle, note(n), decay(if i == 1 { 240 } else { 90 }))
                })
                .collect(),
        },
        // A rising, warbling buzz, A3 to A5: a tech brick going up.
        "surge" => Synth::voice(Voice {
            sweep: Some(note("A5")),
            vibrato: Some(Vibrato { depth: 0.2, rate: 18.0 }),
            low_pass: Some(2600.0),
            volume: 0.3,
            ..Voice::new(Wave::Saw, note("A3"), Envelope { attack: ms(10), hold: ms(60), decay: ms(260) })
        }),
        _ => panic!("no sound effect named {name:?}"),
    }
}

/// Where the font sits in the project folder.
pub const FONT_PATH: &str = "assets/fonts/AtkinsonHyperlegibleNext-wght.ttf";

/// The project's asset files, built into the game: the font.
pub fn asset_files() -> AssetFiles {
    let font =
        include_bytes!("../../../assets/fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-wght.ttf");
    let mut files = AssetFiles::new();
    files.insert(FONT, font.to_vec());
    files
}

/// The score as the play scene shows it.
pub fn score_text(score: u32) -> String {
    format!("Score {score}")
}

/// The Over scene's headline: whether the board was cleared.
pub fn headline_text(cleared: bool) -> String {
    if cleared { "Cleared!".into() } else { "Game over".into() }
}

use ids::*;

/// Node IDs: the composition's prefix, then a number.
fn node(comp: CompId, n: u64) -> NodeId {
    NodeId::from_raw((comp.raw() & !0xffff) | 0x1000 | n)
}

fn solid(rgb: u32) -> Option<Paint> {
    Some(Paint::Solid(Color::rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)))
}

fn outline(rgb: u32, width: f32) -> Option<Stroke> {
    Some(Stroke::solid(Color::rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8), width))
}

const INK: u32 = 0x1d2433;
/// Text: bone white on the dark backdrop.
const BONE: u32 = 0xe8e2d0;

pub fn project() -> Project {
    let compositions: BTreeMap<CompId, Composition> = [
        title(),
        over(),
        paddle(),
        drop(),
        multi_drop(),
        ball(),
        life(),
        backdrop::tile(),
        backdrop::weave(),
        backdrop::fibres(0),
        backdrop::fibres(1),
    ]
    .into_iter()
    .chain((0..LEVEL_COUNT).map(level))
    .chain([Kind::Glass, Kind::Stone, Kind::Bronze, Kind::Bomb].map(|kind| bricks::brick(kind, 0)))
    .chain((0..LEVEL_COUNT).map(|level| bricks::brick(Kind::Tech, level)))
    .map(|c| (c.id, c))
    .collect();
    let scene = |name: &str, comp| backstage_core::project::Scene::new(name, comp);
    let mut states =
        BTreeMap::from([(TITLE_SCENE, scene("Title", TITLE)), (OVER_SCENE, scene("Over", OVER))]);
    let event = |from, to, name: &str| Transition { from: Some(from), to, on: Trigger::Event(name.into()) };
    let mut transitions =
        vec![Transition { from: Some(TITLE_SCENE), to: PLAY_SCENE, on: Trigger::Action("start".into()) }];
    let all = levels();
    for (n, l) in all.iter().enumerate() {
        states.insert(l.scene, scene(&l.name, l.comp).lit(level_lighting(n)));
        let next = all.get(n + 1).map_or(OVER_SCENE, |next| next.scene);
        transitions.push(event(l.scene, OVER_SCENE, "lost"));
        transitions.push(event(l.scene, next, "cleared"));
    }
    transitions.push(Transition {
        from: Some(OVER_SCENE),
        to: TITLE_SCENE,
        on: Trigger::Action("start".into()),
    });
    transitions.push(Transition { from: Some(OVER_SCENE), to: TITLE_SCENE, on: Trigger::After(OVER_FOR) });
    let director = Graph { start: TITLE_SCENE, states, transitions };
    let keys = |list: &[Key]| list.iter().map(|&k| Binding::Key(k)).collect::<Vec<_>>();
    let mut launch = keys(&[Key::ArrowUp, Key::KeyW, Key::Enter]);
    launch.push(Binding::Pointer(PointerButton::Primary));
    let actions = BTreeMap::from([
        ("left".into(), keys(&[Key::ArrowLeft, Key::KeyA])),
        ("right".into(), keys(&[Key::ArrowRight, Key::KeyD])),
        ("launch".into(), launch),
        ("start".into(), vec![Binding::Key(Key::Enter), Binding::Pointer(PointerButton::Primary)]),
    ]);
    let assets = BTreeMap::from([(
        FONT,
        Asset { name: "Atkinson Hyperlegible Next".into(), path: FONT_PATH.into(), kind: AssetKind::Font },
    )]);
    let mut sounds = BTreeMap::new();
    for &(name, id) in &SOUNDS {
        let mut sound = Sound::synth(name, synth(name));
        // A little variety where a sound repeats a lot.
        sound.pitch_variation = match name {
            "brick" => 0.5,
            "wall" => 1.0,
            _ => 0.0,
        };
        sounds.insert(id, sound);
    }
    // Under the effects: about 0.14 RMS, peaking near 0.65.
    sounds.insert(THEME.1, Sound { volume: 0.5, ..Sound::song(THEME.0, theme()) });
    Project {
        settings: ProjectSettings {
            stage_width: STAGE_W as u32,
            stage_height: STAGE_H as u32,
            background: Color::rgb8(0x15, 0x17, 0x1d),
            // The title and Over: lit as the first level.
            lighting: Some(level_lighting(0)),
            ..ProjectSettings::default()
        },
        editor: EditorPrefs::default(),
        publish: PublishSettings { title: "Brick Breaker".into(), ..PublishSettings::default() },
        director,
        compositions,
        assets,
        clocks: BTreeMap::from([(PLAY_CLOCK.1, ClockDef::new(PLAY_CLOCK.0))]),
        actions,
        sounds,
        materials: BTreeMap::from([
            (INK_MATERIAL, Material::emissive("ink", 1.0)),
            (FIBRE, Material::emissive("fibre", 2.5)),
            (GLOW, Material::emissive("glow", 1.6)),
            (GLASS_MATERIAL, Material { emission: 0.18, ..Material::glass("glass", 8.0, 1.4, 60.0) }),
            (STONE_MATERIAL, Material::glossy("stone", 0.12, 8.0)),
            (BRONZE_MATERIAL, Material::glossy("bronze", 1.3, 48.0)),
            (PANEL_MATERIAL, Material::glossy("panel", 0.6, 30.0)),
            (INLAY_MATERIAL, Material::emissive("inlay", 2.2)),
            (LACQUER, Material::glossy("lacquer", 1.0, 40.0)),
            (SLATE, Material::glossy("slate", 0.6, 24.0)),
            (IRON, Material::glossy("iron", 0.45, 18.0)),
            (EMBER, Material::emissive("ember", 2.6)),
        ]),
    }
}

fn composition(id: CompId, name: &str, nodes: Vec<(NodeId, Node)>, children: Vec<NodeId>) -> Composition {
    let root = node(id, 0);
    let mut map: BTreeMap<NodeId, Node> = nodes.into_iter().collect();
    map.insert(root, Node::new(name.to_lowercase(), NodeKind::Group).with_children(children));
    Composition {
        id,
        name: name.into(),
        root,
        nodes: map,
        animations: BTreeMap::new(),
        default_animation: None,
        source: None,
    }
}

/// A line of text in the project's font, in bone white (unlit), at `(x, y)` on its baseline.
fn text(name: &str, line: &str, size: f32, weight: f32, align: Align, at: Vec2) -> Node {
    let ink = Color::rgb8((BONE >> 16) as u8, (BONE >> 8) as u8, BONE as u8);
    let mut text = Text::new(line, FONT, size, ink);
    text.material = Some(INK_MATERIAL);
    text.weight = weight;
    text.align = align;
    Node::new(name, NodeKind::Text(text)).with_rest(Props::at(at.x, at.y))
}

fn instance(name: impl Into<String>, comp: CompId, animation: Option<AnimId>, rest: Props) -> Node {
    Node::new(name, NodeKind::Instance(Instance::new(comp, TimeMode::Free { animation }))).with_rest(rest)
}

/// The paddle: lacquered, softly pillowed, with a self-lit strip along its
/// top (it belongs to the tech side).
fn paddle() -> Composition {
    let (w, h) = (PADDLE_HALF_W, PADDLE_HALF_H);
    let rect = backstage_core::shape::rect_path(Vec2::new(-w, -h), Vec2::new(2.0 * w, 2.0 * h));
    let mut body = Shape::single(rect.clone(), solid(0x8a93a8), None);
    body.paths[0].material = Some(LACQUER);
    body.relief.push(ReliefLayer::Soft { path: rect.clone(), lift: 4.0, width: 4.0 });
    let strip =
        backstage_core::shape::rect_path(Vec2::new(-w + 6.0, -h + 1.5), Vec2::new(2.0 * w - 12.0, 2.0));
    body.paths.push(StyledPath::new(strip, solid(0x5ee6e0), None).with_material(INLAY_MATERIAL));
    body.paths.push(StyledPath::new(rect, None, outline(INK, 2.0)));
    let id = node(PADDLE, 1);
    composition(PADDLE, "Paddle", vec![(id, Node::new("body", NodeKind::Shape(body)))], vec![id])
}

/// A drop: a little capsule of the paddle's lacquer with its self-lit
/// strip, carrying a small light of the strip's colour, so it shows as it
/// falls past the bricks.
fn drop() -> Composition {
    let (w, h) = (DROP_HALF_W, DROP_HALF_H);
    let pill = capsule_path(w, h);
    let mut body = Shape::single(pill.clone(), solid(0x8a93a8), None);
    body.paths[0].material = Some(LACQUER);
    body.relief.push(ReliefLayer::Soft { path: pill.clone(), lift: 3.0, width: 3.0 });
    let strip = capsule_path(w - 5.0, 1.5);
    body.paths.push(StyledPath::new(strip, solid(0x5ee6e0), None).with_material(INLAY_MATERIAL));
    body.paths.push(StyledPath::new(pill, None, outline(INK, 1.5)));
    let id = node(DROP, 1);
    let lamp = node(DROP, 2);
    let light = Light::new(rgb(0x5ee6e0), 1.2, 50.0, 16.0);
    composition(
        DROP,
        "Drop",
        vec![
            (id, Node::new("body", NodeKind::Shape(body)).with_children(vec![lamp])),
            (lamp, Node::new("lamp", NodeKind::Light(light))),
        ],
        vec![id],
    )
}

/// A multi drop: the same capsule, with three glowing beads for three
/// balls in place of the strip, carrying a warm light like the ball's.
fn multi_drop() -> Composition {
    let (w, h) = (DROP_HALF_W, DROP_HALF_H);
    let pill = capsule_path(w, h);
    let mut body = Shape::single(pill.clone(), solid(0x8a93a8), None);
    body.paths[0].material = Some(LACQUER);
    body.relief.push(ReliefLayer::Soft { path: pill.clone(), lift: 3.0, width: 3.0 });
    for x in [-7.0, 0.0, 7.0] {
        let bead = backstage_core::shape::ellipse_path(Vec2::new(x, 0.0), Vec2::splat(2.4));
        body.paths.push(StyledPath::new(bead, solid(0xfff4e0), None).with_material(GLOW));
    }
    body.paths.push(StyledPath::new(pill, None, outline(INK, 1.5)));
    let id = node(MULTI_DROP, 1);
    let lamp = node(MULTI_DROP, 2);
    let light = Light::new(rgb(0xffd8a8), 1.2, 50.0, 16.0);
    composition(
        MULTI_DROP,
        "Multi drop",
        vec![
            (id, Node::new("body", NodeKind::Shape(body)).with_children(vec![lamp])),
            (lamp, Node::new("lamp", NodeKind::Light(light))),
        ],
        vec![id],
    )
}

/// A capsule `2w` across and `2h` high about the origin: a box with round
/// ends.
fn capsule_path(w: f32, h: f32) -> Vec<PathCmd> {
    let k = h * 0.552_284_8;
    let (x0, x1) = (-w + h, w - h);
    let p = Vec2::new;
    vec![
        PathCmd::MoveTo(p(x0, -h)),
        PathCmd::LineTo(p(x1, -h)),
        PathCmd::CubicTo(p(x1 + k, -h), p(w, -k), p(w, 0.0)),
        PathCmd::CubicTo(p(w, k), p(x1 + k, h), p(x1, h)),
        PathCmd::LineTo(p(x0, h)),
        PathCmd::CubicTo(p(x0 - k, h), p(-w, k), p(-w, 0.0)),
        PathCmd::CubicTo(p(-w, -k), p(x0 - k, -h), p(x0, -h)),
        PathCmd::Close,
    ]
}

/// The ball: it shines, and carries a light low over the stage, which
/// rakes across the backdrop's weave. The light is white: each level's tint
/// on the ball colours it.
fn ball() -> Composition {
    let mut body = Shape::ellipse(Vec2::ZERO, Vec2::splat(BALL_R), solid(0xfff4e0), outline(INK, 2.0));
    body.paths[0].material = Some(GLOW);
    let id = node(BALL, 1);
    let lamp = node(BALL, 2);
    let light = Light::new(Color::WHITE, 2.5, 110.0, 22.0);
    let mut c = composition(
        BALL,
        "Ball",
        vec![
            (id, Node::new("body", NodeKind::Shape(body)).with_children(vec![lamp])),
            (lamp, Node::new("lamp", NodeKind::Light(light))),
        ],
        vec![id],
    );
    // A hop for the title screen; in play the game moves the ball.
    let mut hop = Animation::new("hop", Time::from_ratio(4, 5), LoopMode::Loop);
    let key = |at: Time, y: f32, ease| Keyframe::new(at, Value::Number(y), ease);
    hop.tracks.push(Track {
        node: id,
        property: Property::Y,
        keys: vec![
            key(Time::ZERO, 0.0, Ease::Preset(EasePreset::EaseOut)),
            key(Time::from_ratio(2, 5), -60.0, Ease::Preset(EasePreset::EaseIn)),
            key(Time::from_ratio(4, 5), 0.0, Ease::Linear),
        ],
    });
    c.animations.insert(BALL_HOP, hop);
    c
}

/// A life marker: the ball's look, without its light.
fn life() -> Composition {
    let body = Shape::ellipse(Vec2::ZERO, Vec2::splat(BALL_R), solid(0xfff4e0), outline(INK, 2.0));
    let id = node(LIFE, 1);
    composition(LIFE, "Life", vec![(id, Node::new("body", NodeKind::Shape(body)))], vec![id])
}

/// The backdrop, under everything in a scene: the weave, then its two
/// groups of fibres (`fibres a`, `fibres b`), turned about the stage's
/// middle and tinted by `palette`. Nodes `first`, `first + 1`, and
/// `first + 2` of `comp`.
fn backdrop_nodes(comp: CompId, first: u64, palette: &Palette) -> Vec<(NodeId, Node)> {
    let placed = |colour: u32| {
        let mut props = Props::at(STAGE_W / 2.0, STAGE_H / 2.0);
        props.transform.rotation = backdrop::TURN;
        props.color = tint(colour);
        props
    };
    vec![
        (node(comp, first), instance("weave", WEAVE, None, placed(palette.weave))),
        (node(comp, first + 1), instance("fibres a", FIBRES_A, None, placed(palette.fibres[0]))),
        (node(comp, first + 2), instance("fibres b", FIBRES_B, None, placed(palette.fibres[1]))),
    ]
}

/// A brick of `kind` at `at`, in level `level`'s tints.
fn brick_node(name: String, kind: Kind, level: usize, at: Vec2) -> Node {
    let palette = level_info(level).palette;
    let mut rest = Props::at(at.x, at.y);
    rest.color = match kind {
        Kind::Glass => tint(palette.glass),
        Kind::Tech => tint(palette.inlay),
        Kind::Stone | Kind::Bronze | Kind::Bomb => backstage_core::ColorTransform::default(),
    };
    instance(name, kind.comp(level), None, rest)
}

/// The ball at `rest`, tinted by `palette` (its light too).
fn ball_node(animation: Option<AnimId>, rest: Props, palette: &Palette) -> Node {
    named_ball("ball", animation, rest, palette)
}

/// A ball named `name` at `rest`, tinted by `palette` (its light too).
fn named_ball(name: &str, animation: Option<AnimId>, mut rest: Props, palette: &Palette) -> Node {
    rest.color = tint(palette.ball);
    instance(name, BALL, animation, rest)
}

/// The bricks with the glass ones first, in painter's order: glass shows
/// what was drawn before the first glass item, so this way it shows the
/// backdrop and never a neighbouring brick bent into its edge. Bricks never
/// overlap, so nothing else changes.
fn glass_first(mut bricks: Vec<(usize, usize, Kind)>) -> Vec<(usize, usize, Kind)> {
    bricks.sort_by_key(|&(_, _, kind)| kind != Kind::Glass);
    bricks
}

/// A colour from `0xrrggbb`.
fn rgb(rgb: u32) -> Color {
    Color::rgb8((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

/// The next of a splitmix64 sequence: plain, seeded numbers for laying out
/// the art when the project is built (never at play, which stays
/// deterministic without them).
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Where brick `(row, column)` sits: centred columns 2 px apart, from y = 60.
pub fn brick_position(row: usize, column: usize) -> Vec2 {
    let pitch = BRICK_W + 2.0;
    let left = (STAGE_W - pitch * COLUMNS as f32 + 2.0) / 2.0 + BRICK_W / 2.0;
    Vec2::new(left + pitch * column as f32, 60.0 + (BRICK_H + 4.0) * row as f32)
}

/// Level `n`'s composition (its scene's root).
fn level(n: usize) -> Composition {
    let Level { name, comp, palette, .. } = level_info(n);
    // Polished slate, softly bevelled.
    let wall = |name: &str, origin: Vec2, size: Vec2| {
        let rect = backstage_core::shape::rect_path(origin, size);
        let mut shape = Shape::single(rect.clone(), solid(0x2e3442), None);
        shape.paths[0].material = Some(SLATE);
        shape.relief.push(ReliefLayer::Soft { path: rect, lift: 3.0, width: 4.0 });
        Node::new(name, NodeKind::Shape(shape))
    };
    let mut nodes = backdrop_nodes(comp, 7, &palette);
    nodes.extend([
        (node(comp, 1), wall("wall left", Vec2::ZERO, Vec2::new(LEFT, STAGE_H))),
        (node(comp, 2), wall("wall right", Vec2::new(RIGHT, 0.0), Vec2::new(STAGE_W - RIGHT, STAGE_H))),
        (node(comp, 3), wall("wall top", Vec2::ZERO, Vec2::new(STAGE_W, TOP))),
    ]);
    for life in 0..LIVES {
        let mut rest = Props::at(RIGHT - 14.0 - 18.0 * life as f32, 28.0);
        rest.transform.scale = Vec2::splat(0.75);
        nodes.push((
            node(comp, 10 + u64::from(life)),
            instance(format!("life {}", life + 1), LIFE, None, rest),
        ));
    }
    for (row, column, kind) in glass_first(level_kinds(n)) {
        let id = node(comp, 0x100 + (row * COLUMNS + column) as u64);
        nodes.push((id, brick_node(format!("brick {row}-{column}"), kind, n, brick_position(row, column))));
    }
    // The pools of drops, hidden until the game lets one fall.
    let hidden = || {
        let mut rest = Props::at(0.0, 0.0);
        rest.visible = false;
        rest
    };
    for (p, power) in [Power::Wide, Power::Multi].into_iter().enumerate() {
        for k in 0..DROPS {
            let id = node(comp, 0x30 + (p * DROPS + k) as u64);
            nodes.push((id, instance(format!("{} {}", power.pool(), k + 1), power.comp(), None, hidden())));
        }
    }
    let serve_y = PADDLE_Y - PADDLE_HALF_H - BALL_R;
    nodes.push((node(comp, 4), instance("paddle", PADDLE, None, Props::at(STAGE_W / 2.0, PADDLE_Y))));
    nodes.push((node(comp, 5), ball_node(None, Props::at(STAGE_W / 2.0, serve_y), &palette)));
    // The extra balls a multi drop puts in play, hidden until then.
    for k in 0..EXTRA_BALLS {
        let name = format!("ball {}", k + 2);
        nodes.push((node(comp, 0x40 + k as u64), named_ball(&name, None, hidden(), &palette)));
    }
    // Tabular figures, so the score doesn't shift as its digits change.
    let mut score = text("score", &score_text(0), 20.0, 700.0, Align::Start, Vec2::new(LEFT + 10.0, 36.0));
    if let NodeKind::Text(t) = &mut score.kind {
        t.figures = Figures::Tabular;
    }
    nodes.push((node(comp, 6), score));
    // Its lights, over the field (they draw nothing).
    for (k, l) in palette.lights.iter().enumerate() {
        let light = Light::new(rgb(l.color), l.intensity, l.radius, l.height);
        let at = Props::at(l.at.x, l.at.y);
        nodes.push((
            node(comp, 0x20 + k as u64),
            Node::new(l.name.as_str(), NodeKind::Light(light)).with_rest(at),
        ));
    }
    // Painter's order: the backdrop, walls, lives, bricks, drops, then the paddle, ball, and score.
    let children = nodes.iter().map(|(id, _)| *id).collect();
    composition(comp, &name, nodes, children)
}

fn over() -> Composition {
    let middle = STAGE_W / 2.0;
    let mut nodes = backdrop_nodes(OVER, 4, &level_info(0).palette);
    nodes.extend([
        (
            node(OVER, 1),
            text("headline", &headline_text(false), 48.0, 800.0, Align::Center, Vec2::new(middle, 170.0)),
        ),
        (node(OVER, 2), text("score", &score_text(0), 26.0, 600.0, Align::Center, Vec2::new(middle, 230.0))),
        (node(OVER, 3), text("prompt", "Press Enter", 22.0, 400.0, Align::Center, Vec2::new(middle, 362.0))),
    ]);
    let children = nodes.iter().map(|(id, _)| *id).collect();
    composition(OVER, "Over", nodes, children)
}

fn title() -> Composition {
    let mut nodes = backdrop_nodes(TITLE, 5, &level_info(0).palette);
    for (row, column, kind) in glass_first(level_kinds(0)) {
        if row < 3 && (2..8).contains(&column) {
            let n = node(TITLE, 0x100 + (row * COLUMNS + column) as u64);
            let at = brick_position(row, column) + Vec2::new(0.0, 30.0);
            nodes.push((n, brick_node(format!("brick {row}-{column}"), kind, 0, at)));
        }
    }
    let mut big = Props::at(STAGE_W / 2.0, 300.0);
    big.transform.scale = Vec2::new(2.0, 1.5);
    nodes.push((node(TITLE, 1), instance("paddle", PADDLE, None, big)));
    let mut ball = Props::at(STAGE_W / 2.0, 300.0 - 1.5 * PADDLE_HALF_H - 1.5 * BALL_R);
    ball.transform.scale = Vec2::splat(1.5);
    nodes.push((node(TITLE, 2), ball_node(Some(BALL_HOP), ball, &level_info(0).palette)));
    let middle = STAGE_W / 2.0;
    nodes.push((
        node(TITLE, 3),
        text("name", "Brick Breaker", 40.0, 800.0, Align::Center, Vec2::new(middle, 58.0)),
    ));
    nodes.push((
        node(TITLE, 4),
        text("prompt", "Press Enter", 22.0, 400.0, Align::Center, Vec2::new(middle, 362.0)),
    ));
    let children = nodes.iter().map(|(id, _)| *id).collect();
    composition(TITLE, "Title", nodes, children)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn checked_in() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/brick_breaker.bs2d")
    }

    #[test]
    fn the_project_is_valid() {
        assert_eq!(project().validate(), Ok(()));
    }

    /// `samples/brick_breaker.bs2d/` is `project()` saved, so the editor can
    /// open the game. Rewrite it with
    /// `BACKSTAGE_BLESS=1 cargo test -p brick_breaker checked_in`.
    #[test]
    fn the_checked_in_project_matches_the_code() {
        if std::env::var("BACKSTAGE_BLESS").is_ok_and(|v| v == "1") {
            backstage_core::save_asset_files(&project(), &asset_files(), &checked_in()).unwrap();
            backstage_core::save(&project(), &checked_in()).unwrap();
        }
        let loaded = backstage_core::load(&checked_in()).expect("bless to create it");
        assert!(loaded == project(), "samples/brick_breaker.bs2d differs from project() (bless to update)");
        // Its font too, byte for byte.
        let files = backstage_core::load_asset_files(&loaded, &checked_in()).expect("bless to copy the font");
        assert!(files == asset_files(), "samples/brick_breaker.bs2d's font differs (bless to update)");
    }

    #[test]
    fn every_level_is_mirrored_and_has_every_kind() {
        for (n, level) in levels().iter().enumerate() {
            for line in &level.layout {
                assert_eq!(line.chars().count(), COLUMNS, "{line}");
                assert!(line.chars().eq(line.chars().rev()), "mirrored: {line}");
                assert!(line.chars().all(|c| c == '.' || Kind::from_char(c).is_some()), "{line}");
            }
            let powers: Vec<Power> = level_drops(n).into_iter().map(|(_, _, p)| p).collect();
            assert_eq!(powers, [Power::Wide, Power::Multi], "{}: a drop of each", level.name);
            assert_eq!(level.powers.len(), powers.len(), "{}: a power for each capital", level.name);
            let kinds: Vec<Kind> = level_kinds(n).into_iter().map(|(_, _, k)| k).collect();
            for kind in Kind::ALL {
                assert!(kinds.contains(&kind), "{} {kind:?}", level.name);
            }
            assert_eq!(level_named(&level.name), Some(n));
        }
        assert_eq!(level_kinds(0).len(), ROWS * COLUMNS, "the first level is full");
        assert!(level_info(0).layout[ROWS - 1].chars().all(|c| c == 'g'), "an easy bottom row");
    }

    /// Each level is a scene of its own, lit its own way, which goes on to
    /// the next level when cleared, and to Over when lost.
    #[test]
    fn each_level_is_a_scene_with_its_own_lighting() {
        let project = project();
        let mut seen = Vec::new();
        assert_eq!(levels().len(), LEVEL_COUNT);
        for (n, level) in levels().iter().enumerate() {
            let scene = &project.director.states[&level.scene];
            assert_eq!((scene.name.as_str(), scene.comp), (level.name.as_str(), level.comp));
            let lighting = scene.lighting.expect("lit");
            assert!(!seen.contains(&lighting), "{}: its own lighting", level.name);
            seen.push(lighting);
            assert_eq!(project.lighting_for(Some(level.scene), level.comp), Some(lighting));
            let to = |event: &str| {
                project.director.transitions.iter().find_map(|t| {
                    (t.from == Some(level.scene) && t.on == Trigger::Event(event.into())).then_some(t.to)
                })
            };
            assert_eq!(to("lost"), Some(OVER_SCENE));
            assert_eq!(to("cleared"), Some(levels().get(n + 1).map_or(OVER_SCENE, |l| l.scene)));
        }
        assert_eq!(project.settings.lighting, Some(level_lighting(0)), "the title and Over, lit as Solas");
    }

    /// A brick shows a crack for each hit it survives, and no more.
    #[test]
    fn each_brick_has_a_crack_for_each_hit_it_survives() {
        let project = project();
        for kind in Kind::ALL {
            let comp = &project.compositions[&kind.comp(0)];
            for n in 1..=3 {
                let crack = comp.node_named(&format!("crack {n}"));
                assert_eq!(crack.is_some(), n < kind.hits(), "{kind:?} crack {n}");
                if let Some(id) = crack {
                    assert!(!comp.nodes[&id].rest.visible, "hidden until hit");
                }
            }
        }
    }

    /// Glass shows what was drawn before the first glass item, so no other
    /// brick may come before any glass one.
    #[test]
    fn glass_bricks_are_drawn_before_the_others() {
        let project = project();
        for comp in [PLAY, MUIR, TINE, TITLE] {
            let c = &project.compositions[&comp];
            let kinds: Vec<bool> = c.nodes[&c.root]
                .children
                .iter()
                .filter_map(|id| match &c.nodes[id].kind {
                    NodeKind::Instance(i)
                        if [GLASS, STONE, BRONZE, TECH, TECH_MUIR, TECH_TINE].contains(&i.comp) =>
                    {
                        Some(i.comp == GLASS)
                    }
                    _ => None,
                })
                .collect();
            assert!(kinds.contains(&true) && kinds.contains(&false));
            let first_other = kinds.iter().position(|&glass| !glass).unwrap();
            assert!(kinds[first_other..].iter().all(|&glass| !glass), "{}", c.name);
        }
    }

    #[test]
    fn bricks_fit_between_the_walls_without_overlapping() {
        let first = brick_position(0, 0);
        let last = brick_position(0, COLUMNS - 1);
        assert!(first.x - BRICK_W / 2.0 > LEFT && last.x + BRICK_W / 2.0 < RIGHT);
        assert!(brick_position(0, 1).x - first.x > BRICK_W);
        assert!(brick_position(1, 0).y - first.y > BRICK_H);
    }
}
