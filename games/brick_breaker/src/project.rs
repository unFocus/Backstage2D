//! The brick breaker's project, built in code with fixed IDs so its files
//! are stable. `samples/brick_breaker.bs2d/` is `project()` saved to disk; a
//! test keeps them in sync. Our own art: flat shapes on a 550×400 stage.
//!
//! - **Title** (the start): a big paddle under a hopping ball and three rows
//!   of bricks. `start` (Enter, or a click) goes to Play.
//! - **Play**: walls on three sides, 5 × 10 bricks tinted per row, the
//!   paddle, the ball, three life markers, and the score. The game raises
//!   `lost` when the last ball falls, which goes back to Title.
//!
//! Text is set in Atkinson Hyperlegible Next (SIL Open Font License; see
//! `assets/fonts/atkinson-hyperlegible-next/OFL.txt` at the repository's
//! root), a project asset built into the game with [`asset_files`]. The
//! sound effects ([`SOUNDS`]) are synths: sound as math, with no files.

use backstage_core::Figures;
use backstage_core::input::Key;
use backstage_core::{
    Align, AnimId, Animation, Asset, AssetFiles, AssetId, AssetKind, Binding, Color, CompId, Composition,
    Ease, EasePreset, Envelope, Graph, Instance, Key as Keyframe, LoopMode, Node, NodeId, NodeKind, Note,
    Paint, Pitch, PointerButton, Project, Property, Props, Shape, Sound, SoundId, StateId, Stroke, Synth,
    Text, TimeMode, Track, Transition, Trigger, Value, Vec2, Vibrato, Voice, Wave,
};
use backstage_core::{EditorPrefs, ProjectSettings, PublishSettings, Time};
use std::collections::BTreeMap;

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
    pub const PADDLE_HALF_H: f32 = 6.0;
    pub const BALL_R: f32 = 7.0;
    pub const BRICK_W: f32 = 50.0;
    pub const BRICK_H: f32 = 18.0;
    pub const ROWS: usize = 5;
    pub const COLUMNS: usize = 10;
    pub const LIVES: u32 = 3;
}

use layout::*;

pub mod ids {
    use super::*;

    pub const TITLE: CompId = CompId::from_raw(0xbb01_0001);
    pub const PLAY: CompId = CompId::from_raw(0xbb02_0001);
    pub const PADDLE: CompId = CompId::from_raw(0xbb03_0001);
    pub const BALL: CompId = CompId::from_raw(0xbb04_0001);
    pub const BRICK: CompId = CompId::from_raw(0xbb05_0001);

    pub const BALL_HOP: AnimId = AnimId::from_raw(0xbb04_2000);

    pub const TITLE_SCENE: StateId = StateId::from_raw(0xbb01_3000);
    pub const PLAY_SCENE: StateId = StateId::from_raw(0xbb02_3000);

    pub const FONT: AssetId = AssetId::from_raw(0xbb00_4001);
}

/// The sound effects, each a sound of that name made by [`synth`], which
/// the game code plays.
pub const SOUNDS: [(&str, SoundId); 5] = [
    ("launch", SoundId::from_raw(0xbb00_5001)),
    ("paddle", SoundId::from_raw(0xbb00_5002)),
    ("wall", SoundId::from_raw(0xbb00_5003)),
    ("brick", SoundId::from_raw(0xbb00_5004)),
    ("lost", SoundId::from_raw(0xbb00_5005)),
];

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
/// Row tints, top to bottom, as a color transform's multiply on white bricks.
const ROW_TINTS: [[f32; 4]; ROWS] = [
    [0.93, 0.33, 0.36, 1.0],
    [0.97, 0.60, 0.25, 1.0],
    [0.98, 0.83, 0.30, 1.0],
    [0.40, 0.78, 0.45, 1.0],
    [0.33, 0.60, 0.93, 1.0],
];

pub fn project() -> Project {
    let compositions: BTreeMap<CompId, Composition> =
        [title(), play(), paddle(), ball(), brick()].into_iter().map(|c| (c.id, c)).collect();
    let scene = |name: &str, comp| backstage_core::project::Scene { name: name.into(), comp };
    let director = Graph {
        start: TITLE_SCENE,
        states: BTreeMap::from([(TITLE_SCENE, scene("Title", TITLE)), (PLAY_SCENE, scene("Play", PLAY))]),
        transitions: vec![
            Transition { from: Some(TITLE_SCENE), to: PLAY_SCENE, on: Trigger::Action("start".into()) },
            Transition { from: Some(PLAY_SCENE), to: TITLE_SCENE, on: Trigger::Event("lost".into()) },
        ],
    };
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
    Project {
        settings: ProjectSettings {
            stage_width: STAGE_W as u32,
            stage_height: STAGE_H as u32,
            background: Color::rgb8(0xf4, 0xf1, 0xea),
            ..ProjectSettings::default()
        },
        editor: EditorPrefs::default(),
        publish: PublishSettings { title: "Brick Breaker".into(), ..PublishSettings::default() },
        director,
        compositions,
        assets,
        clocks: BTreeMap::new(),
        actions,
        sounds,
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
    }
}

/// A line of text in the project's font, in ink, at `(x, y)` on its baseline.
fn text(name: &str, line: &str, size: f32, weight: f32, align: Align, at: Vec2) -> Node {
    let ink = Color::rgb8((INK >> 16) as u8, (INK >> 8) as u8, INK as u8);
    let mut text = Text::new(line, FONT, size, ink);
    text.weight = weight;
    text.align = align;
    Node::new(name, NodeKind::Text(text)).with_rest(Props::at(at.x, at.y))
}

fn instance(name: impl Into<String>, comp: CompId, animation: Option<AnimId>, rest: Props) -> Node {
    Node::new(name, NodeKind::Instance(Instance::new(comp, TimeMode::Free { animation }))).with_rest(rest)
}

fn paddle() -> Composition {
    let body = Shape::rect(
        Vec2::new(-PADDLE_HALF_W, -PADDLE_HALF_H),
        Vec2::new(2.0 * PADDLE_HALF_W, 2.0 * PADDLE_HALF_H),
        solid(0x2e3a55),
        outline(INK, 2.0),
    );
    let id = node(PADDLE, 1);
    composition(PADDLE, "Paddle", vec![(id, Node::new("body", NodeKind::Shape(body)))], vec![id])
}

fn ball() -> Composition {
    let body = Shape::ellipse(Vec2::ZERO, Vec2::splat(BALL_R), solid(0xfafafa), outline(INK, 2.0));
    let id = node(BALL, 1);
    let mut c = composition(BALL, "Ball", vec![(id, Node::new("body", NodeKind::Shape(body)))], vec![id]);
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

fn brick() -> Composition {
    let body = Shape::rect(
        Vec2::new(-BRICK_W / 2.0, -BRICK_H / 2.0),
        Vec2::new(BRICK_W, BRICK_H),
        solid(0xffffff),
        outline(INK, 2.0),
    );
    let id = node(BRICK, 1);
    composition(BRICK, "Brick", vec![(id, Node::new("body", NodeKind::Shape(body)))], vec![id])
}

/// Where brick `(row, column)` sits: centred columns 2 px apart, from y = 60.
pub fn brick_position(row: usize, column: usize) -> Vec2 {
    let pitch = BRICK_W + 2.0;
    let left = (STAGE_W - pitch * COLUMNS as f32 + 2.0) / 2.0 + BRICK_W / 2.0;
    Vec2::new(left + pitch * column as f32, 60.0 + (BRICK_H + 4.0) * row as f32)
}

fn tinted(at: Vec2, row: usize) -> Props {
    let mut rest = Props::at(at.x, at.y);
    rest.color.multiply = ROW_TINTS[row];
    rest
}

fn play() -> Composition {
    let wall = |name: &str, origin: Vec2, size: Vec2| {
        Node::new(name, NodeKind::Shape(Shape::rect(origin, size, solid(INK), None)))
    };
    let mut nodes = vec![
        (node(PLAY, 1), wall("wall left", Vec2::ZERO, Vec2::new(LEFT, STAGE_H))),
        (node(PLAY, 2), wall("wall right", Vec2::new(RIGHT, 0.0), Vec2::new(STAGE_W - RIGHT, STAGE_H))),
        (node(PLAY, 3), wall("wall top", Vec2::ZERO, Vec2::new(STAGE_W, TOP))),
    ];
    for life in 0..LIVES {
        let mut rest = Props::at(RIGHT - 14.0 - 18.0 * life as f32, 28.0);
        rest.transform.scale = Vec2::splat(0.75);
        nodes.push((
            node(PLAY, 10 + u64::from(life)),
            instance(format!("life {}", life + 1), BALL, None, rest),
        ));
    }
    for row in 0..ROWS {
        for column in 0..COLUMNS {
            let n = node(PLAY, 0x100 + (row * COLUMNS + column) as u64);
            let rest = tinted(brick_position(row, column), row);
            nodes.push((n, instance(format!("brick {row}-{column}"), BRICK, None, rest)));
        }
    }
    let serve_y = PADDLE_Y - PADDLE_HALF_H - BALL_R;
    nodes.push((node(PLAY, 4), instance("paddle", PADDLE, None, Props::at(STAGE_W / 2.0, PADDLE_Y))));
    nodes.push((node(PLAY, 5), instance("ball", BALL, None, Props::at(STAGE_W / 2.0, serve_y))));
    // Tabular figures, so the score doesn't shift as its digits change.
    let mut score = text("score", &score_text(0), 20.0, 700.0, Align::Start, Vec2::new(LEFT + 10.0, 36.0));
    if let NodeKind::Text(t) = &mut score.kind {
        t.figures = Figures::Tabular;
    }
    nodes.push((node(PLAY, 6), score));
    // Painter's order: walls, lives, bricks, then the paddle, ball, and score.
    let children = nodes.iter().map(|(id, _)| *id).collect();
    composition(PLAY, "Play", nodes, children)
}

fn title() -> Composition {
    let mut nodes = Vec::new();
    for row in 0..3 {
        for column in 2..8 {
            let n = node(TITLE, 0x100 + (row * COLUMNS + column) as u64);
            let at = brick_position(row, column) + Vec2::new(0.0, 30.0);
            nodes.push((n, instance(format!("brick {row}-{column}"), BRICK, None, tinted(at, row))));
        }
    }
    let mut big = Props::at(STAGE_W / 2.0, 300.0);
    big.transform.scale = Vec2::new(2.0, 1.5);
    nodes.push((node(TITLE, 1), instance("paddle", PADDLE, None, big)));
    let mut ball = Props::at(STAGE_W / 2.0, 300.0 - 1.5 * PADDLE_HALF_H - 1.5 * BALL_R);
    ball.transform.scale = Vec2::splat(1.5);
    nodes.push((node(TITLE, 2), instance("ball", BALL, Some(BALL_HOP), ball)));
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
    fn bricks_fit_between_the_walls_without_overlapping() {
        let first = brick_position(0, 0);
        let last = brick_position(0, COLUMNS - 1);
        assert!(first.x - BRICK_W / 2.0 > LEFT && last.x + BRICK_W / 2.0 < RIGHT);
        assert!(brick_position(0, 1).x - first.x > BRICK_W);
        assert!(brick_position(1, 0).y - first.y > BRICK_H);
    }
}
