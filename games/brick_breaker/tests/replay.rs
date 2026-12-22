//! Recorded input replays (ADR 0008's replay tier): each log in
//! `tests/replays/` played through `step` from the game's start must give
//! what its `.expect.ron` says: the tick count, each scene change, the
//! score, lives, and outcome, and a hash of the whole world and game state
//! at the end. Golden frames of the `clear` replay (and `lose`'s end)
//! check what it looks like.
//!
//! `BACKSTAGE_BLESS=1 cargo test -p brick_breaker --test replay` rewrites
//! the expectations and the golden frames (look at the frames first); it
//! never touches the inputs. New replays come from
//! `cargo run -p brick_breaker -- --record <file>` (real play) or
//! `cargo run -p brick_breaker --example autopilot`.

use backstage_core::replay::{InputLog, state_hash};
use backstage_core::{Project, Time, World, evaluate, game, step};
use backstage_render::golden::{self, image::RgbaImage};
use backstage_render::{Frame, Presentation};
use brick_breaker::project::layout::*;
use brick_breaker::*;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

fn dir(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join(name)
}

fn blessing() -> bool {
    std::env::var("BACKSTAGE_BLESS").is_ok_and(|v| v == "1")
}

/// What a replay must come to.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
struct Expected {
    ticks: u64,
    /// Each scene entered, with the ticks run when it was.
    scenes: Vec<(u64, String)>,
    /// The last game's score and lives, and whether it cleared the board.
    score: u32,
    lives: u32,
    cleared: bool,
    /// `state_hash` of the world and game at the end, in hex.
    hash: String,
}

/// A replay in progress.
struct Replay {
    project: Project,
    world: World,
    game: BrickBreaker,
    scenes: Vec<(u64, String)>,
}

impl Replay {
    fn new() -> Self {
        let project = project();
        let mut game = BrickBreaker::default();
        let world = game::start(&project, &mut game);
        let mut replay = Replay { project, world, game, scenes: Vec::new() };
        replay.note_scene();
        replay
    }

    fn scene(&self) -> String {
        self.world.scene().map_or(String::new(), |id| self.project.director.states[&id].name.clone())
    }

    fn note_scene(&mut self) {
        let scene = self.scene();
        if self.scenes.last().is_none_or(|(_, last)| *last != scene) {
            self.scenes.push((self.world.ticks(), scene));
        }
    }

    fn step(&mut self, frame: &backstage_core::InputFrame) {
        step(&self.project, &mut self.world, &mut self.game, frame);
        self.note_scene();
    }

    fn expected(&self) -> Expected {
        Expected {
            ticks: self.world.ticks(),
            scenes: self.scenes.clone(),
            score: self.game.score,
            lives: self.game.lives,
            cleared: self.game.cleared,
            hash: format!("{:016x}", state_hash(&self.world, &self.game)),
        }
    }

    /// The world as the player shows it at a tick, at the stage's size.
    fn frame(&self) -> RgbaImage {
        self.frame_at(1)
    }

    /// The world at a tick, at `zoom` times the stage's size.
    fn frame_at(&self, zoom: u32) -> RgbaImage {
        let shown = self.world.looking_ahead(&self.project, Time::ZERO);
        let at = Time::from_flicks(self.project.tick().flicks() * self.world.ticks() as i64);
        let scene = evaluate(&self.project, &shown, at);
        let assets = asset_files();
        let frame = Frame {
            project: &self.project,
            assets: &assets,
            scene: &scene,
            scale: 1.0,
            presentation: Presentation::Player,
            framing: None,
            outlines: &[],
            origin_marker: None,
            overlay: &[],
            grid: None,
            view: backstage_core::ViewMode::Lit,
            preview_light: None,
        };
        golden::render(&frame, (STAGE_W as u32 * zoom, STAGE_H as u32 * zoom))
    }
}

fn load(name: &str) -> InputLog {
    InputLog::load(&dir("replays").join(format!("{name}.ron"))).unwrap()
}

/// Plays `name`'s log, checking it against its expectation (or blessing
/// one). `shoot` gets each tick's replay, to take golden frames.
fn check_replay(name: &str, mut shoot: impl FnMut(&Replay)) {
    if blessing() && !cfg!(target_os = "linux") {
        panic!(
            "replays include golden frames and must be blessed on Linux (lavapipe), not {}",
            std::env::consts::OS
        );
    }
    let mut replay = Replay::new();
    for frame in load(name).frames() {
        replay.step(frame);
        shoot(&replay);
    }
    let actual = replay.expected();
    let path = dir("replays").join(format!("{name}.expect.ron"));
    if blessing() {
        std::fs::write(&path, backstage_core::io::to_ron_line(&actual).unwrap() + "\n").unwrap();
        eprintln!("blessed {}", path.display());
        return;
    }
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e} (run with BACKSTAGE_BLESS=1 to create)", path.display()));
    let expected: Expected = backstage_core::io::from_ron_line(&text).unwrap();
    assert_eq!(actual, expected, "{name}: the replay went differently (bless if that's intended)");
}

#[test]
fn every_checked_in_replay_has_a_test() {
    let mut names: Vec<_> = std::fs::read_dir(dir("replays"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| !n.ends_with(".expect.ron"))
        .collect();
    names.sort();
    assert_eq!(names, ["clear.ron", "lose.ron"], "add a test for each new replay");
}

/// The autopilot clears every level: its frames show the title, the first
/// level ten bricks in, the backdrop flaring at the first surge, the first
/// first drop falling, the paddle widened by catching it, and the ball
/// split into three by a multi drop (all before the first surge), the first
/// bomb going off (the screen shaken, its blast
/// lighting the bricks), the second
/// and third levels ten bricks in (each its own colour story), and the Over
/// scene.
#[test]
fn the_clear_replay_clears_every_level() {
    let mut shot_mid_play = false;
    let mut first_surge = None;
    let mut first_blast = None;
    let mut first_drop = None;
    let mut first_catch = None;
    let mut first_split = None;
    let mut shots = Vec::new();
    let mut shot_levels = Vec::new();
    check_replay("clear", |r| {
        let ticks = r.world.ticks();
        if ticks == 30 {
            shots.push(("clear_title", r.frame()));
        }
        // Each later level ten bricks in.
        for (n, name, shot) in [(1, "Muir", "clear_muir"), (2, "Tine", "clear_tine")] {
            let laid = project::level_kinds(n).len();
            if !shot_levels.contains(&n) && r.scene() == name && r.game.standing.len() <= laid - 10 {
                shot_levels.push(n);
                shots.push((shot, r.frame()));
            }
        }
        // The tick ten bricks are down, mid-play.
        if !shot_mid_play && r.scene() == "Solas" && r.game.standing.len() <= ROWS * COLUMNS - 10 {
            shot_mid_play = true;
            shots.push(("clear_mid_play", r.frame()));
        }
        // Four ticks after the first tech brick breaks: near the flare's peak.
        if first_surge.is_none() && r.game.surges == 1 {
            first_surge = Some(ticks);
        }
        if first_surge.is_some_and(|at| ticks == at + 4) {
            shots.push(("clear_surge", r.frame()));
        }
        // Three ticks after the first bomb: shaking, the blast flaring.
        if first_blast.is_none() && r.game.blasts > 0 {
            first_blast = Some(ticks);
        }
        if first_blast.is_some_and(|at| ticks == at + 3) {
            assert!(r.world.camera().view() != backstage_core::Vec2::ZERO, "it shakes");
            shots.push(("clear_blast", r.frame()));
        }
        // Half a second after the first drop starts to fall.
        if first_drop.is_none() && !r.game.drops.is_empty() {
            first_drop = Some(ticks);
        }
        if first_drop.is_some_and(|at| ticks == at + 30) {
            assert!(!r.game.drops.is_empty(), "still falling");
            shots.push(("clear_drop", r.frame()));
        }
        // Half a second after the paddle first widens.
        if first_catch.is_none() && r.game.wide_left.is_some() {
            first_catch = Some(ticks);
        }
        if first_catch.is_some_and(|at| ticks == at + 30) {
            shots.push(("clear_wide", r.frame()));
        }
        // Half a second after the ball first splits into three.
        if first_split.is_none() && r.game.extra.len() == EXTRA_BALLS {
            first_split = Some(ticks);
        }
        if first_split.is_some_and(|at| ticks == at + 30) {
            shots.push(("clear_multi", r.frame()));
        }
        if r.scenes.last().is_some_and(|(at, scene)| scene == "Over" && ticks == at + 30) {
            shots.push(("clear_over", r.frame()));
        }
    });
    let names: Vec<_> = shots.iter().map(|(name, _)| *name).collect();
    assert_eq!(
        names,
        [
            "clear_title",
            "clear_mid_play",
            "clear_drop",
            "clear_wide",
            "clear_multi",
            "clear_surge",
            "clear_blast",
            "clear_muir",
            "clear_tine",
            "clear_over"
        ]
    );
    for (name, image) in &shots {
        golden::check(&dir("golden"), name, image);
    }
}

#[test]
fn the_lose_replay_loses_every_ball() {
    let mut over = None;
    check_replay("lose", |r| {
        if over.is_none()
            && r.scenes.last().is_some_and(|(at, scene)| scene == "Over" && r.world.ticks() == at + 30)
        {
            over = Some(r.frame());
        }
    });
    golden::check(&dir("golden"), "lose_over", &over.expect("it reached Over"));
}

/// What the expectations say, read by eye: the replays do what their names
/// say, whatever the hash.
#[test]
fn the_expectations_say_what_the_replays_do() {
    let read = |name: &str| -> Expected {
        let text = std::fs::read_to_string(dir("replays").join(format!("{name}.expect.ron"))).unwrap();
        backstage_core::io::from_ron_line(&text).unwrap()
    };
    let scenes = |e: &Expected| e.scenes.iter().map(|(_, s)| s.as_str()).collect::<Vec<_>>().join(" → ");
    let clear = read("clear");
    assert!(clear.cleared);
    assert_eq!(scenes(&clear), "Title → Solas → Muir → Tine → Over → Title");
    let lose = read("lose");
    assert!(!lose.cleared);
    assert_eq!(lose.lives, 0);
    assert_eq!(scenes(&lose), "Title → Solas → Over → Title");
    // Over goes back by itself after 6 s when nobody presses anything.
    let (over, title) = (lose.scenes[2].0, lose.scenes[3].0);
    assert_eq!(title - over, 360);
}

/// A replay is only a test if the game is deterministic: the same log twice
/// gives the same hash at every tick.
#[test]
fn replaying_twice_gives_the_same_state_every_tick() {
    let log = load("lose");
    let (mut a, mut b) = (Replay::new(), Replay::new());
    for frame in log.frames() {
        a.step(frame);
        b.step(frame);
        assert_eq!(state_hash(&a.world, &a.game), state_hash(&b.world, &b.game), "tick {}", a.world.ticks());
    }
}

/// A replay just into the first level, the ball served.
fn in_play() -> Replay {
    use backstage_core::{InputEvent, InputState, input::Key};
    let mut replay = Replay::new();
    let mut keys = InputState::default();
    for event in [Some(InputEvent::KeyDown(Key::Enter)), Some(InputEvent::KeyUp(Key::Enter)), None] {
        if let Some(e) = event {
            keys.apply(e);
        }
        replay.step(&keys.take_frame());
    }
    assert_eq!(replay.scene(), "Solas");
    replay
}

/// The bricks up close: the first level at 2×, the ball just under them,
/// cropped to the brick rows. One of each material, lit by the ball and the
/// tech bricks' own lights: reeded glass bending the backdrop, carved
/// stone, hammered bronze, and the tech bricks' ogham.
#[test]
fn the_bricks_up_close() {
    use backstage_core::{Property, Value};
    let mut replay = in_play();
    let ball = replay.game.handles.ball.unwrap();
    let project = replay.project.clone();
    replay.world.set(&project, ball, Property::X, Value::Number(250.0));
    replay.world.set(&project, ball, Property::Y, Value::Number(172.0));
    replay.world.snap(ball);
    let image = replay.frame_at(2);
    let rows = golden::image::imageops::crop_imm(&image, 0, 2 * 45, 2 * STAGE_W as u32, 2 * 135).to_image();
    golden::check(&dir("golden"), "bricks_2x", &rows);
}

/// One brick of each kind mid-break, at 2×, a fifth of a second in: glass
/// splintering, stone crumbling, bronze crumpling, tech sparking as its
/// panel goes dark, its light already out, and a bomb bursting into iron
/// and embers, its blast lighting the bricks around it. Each stays in its
/// own place.
#[test]
fn the_bricks_breaking_up_close() {
    use backstage_core::{InputFrame, Property, Value, Vec2};
    use brick_breaker::project::bricks::break_clip;
    use brick_breaker::project::{Kind, brick_position};
    let mut replay = in_play();
    let project = replay.project.clone();
    let broken = [
        (1, 1, Kind::Bronze),
        (1, 2, Kind::Bomb),
        (2, 0, Kind::Glass),
        (2, 1, Kind::Stone),
        (2, 2, Kind::Tech),
    ];
    for (row, column, kind) in broken {
        let handle = replay.game.handles.bricks[row * COLUMNS + column];
        assert!(replay.world.play(handle, break_clip(kind.comp(0))), "{kind:?}");
        if kind == Kind::Tech {
            let light = project.compositions[&kind.comp(0)].node_named("light").unwrap();
            replay.world.set_node(&project, handle, light, Property::Visible, Value::Bool(false));
        }
    }
    for _ in 0..12 {
        replay.step(&InputFrame::default());
    }
    let image = replay.frame_at(2);
    let (from, to) = (brick_position(1, 0), brick_position(2, 3));
    let half = Vec2::new(BRICK_W, BRICK_H) * 0.5 + Vec2::splat(4.0);
    let (x, y) = ((from.x - half.x) as u32 * 2, (from.y - half.y) as u32 * 2);
    let (w, h) = (((to.x - from.x) + 2.0 * half.x) as u32 * 2, ((to.y - from.y) + 2.0 * half.y) as u32 * 2);
    let crop = golden::image::imageops::crop_imm(&image, x, y, w, h).to_image();
    golden::check(&dir("golden"), "bricks_breaking_2x", &crop);
}
