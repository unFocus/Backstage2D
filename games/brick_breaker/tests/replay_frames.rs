//! What the recorded replays look like: golden frames along the way, drawn on
//! lavapipe (or a Mac's GPU, locally). What happens in them is `replay.rs`,
//! which runs on every platform.
//!
//! `BACKSTAGE_BLESS=1 cargo test -p brick_breaker --test replay_frames`
//! rewrites them, on Linux only (look at them first).

mod replaying;

use backstage_core::{Time, evaluate};
use backstage_render::golden::{self, image::RgbaImage};
use backstage_render::{Frame, Presentation};
use brick_breaker::project::layout::*;
use brick_breaker::*;
use replaying::*;

/// Compares a frame with its golden (or blesses one, on lavapipe only).
fn check(name: &str, image: &RgbaImage) {
    if blessing() && !cfg!(target_os = "linux") {
        panic!("golden frames must be blessed on Linux (lavapipe), not {}", std::env::consts::OS);
    }
    golden::check(&dir("golden"), name, image);
}

/// The world as the player shows it at a tick, at the stage's size.
fn frame(r: &Replay) -> RgbaImage {
    frame_at(r, 1)
}

/// The world at a tick, at `zoom` times the stage's size.
fn frame_at(r: &Replay, zoom: u32) -> RgbaImage {
    let shown = r.world.looking_ahead(&r.project, Time::ZERO);
    let at = Time::from_flicks(r.project.tick().flicks() * r.world.ticks() as i64);
    let scene = evaluate(&r.project, &shown, at);
    let assets = asset_files();
    let frame = Frame {
        project: &r.project,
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

/// The autopilot clears every level: its frames show the title, the first
/// level ten bricks in, the backdrop flaring at the first surge, the
/// first drop falling, the paddle widened by catching it, and the ball
/// split into three by a multi drop (all before the first surge), the first
/// bomb going off (the screen shaken, its blast
/// lighting the bricks), the second
/// and third levels ten bricks in (each its own colour story), and the Over
/// scene.
#[test]
fn the_clear_replay_looks_as_it_did() {
    let mut shot_mid_play = false;
    let mut first_surge = None;
    let mut first_blast = None;
    let mut first_drop = None;
    let mut first_catch = None;
    let mut first_split = None;
    let mut shots = Vec::new();
    let mut shot_levels = Vec::new();
    play(CLEAR, |r| {
        let ticks = r.world.ticks();
        if ticks == 30 {
            shots.push(("clear_title", frame(r)));
        }
        // Each later level ten bricks in.
        for (n, name, shot) in [(1, "Muir", "clear_muir"), (2, "Tine", "clear_tine")] {
            let laid = project::level_kinds(n).len();
            if !shot_levels.contains(&n) && r.scene() == name && r.game.standing.len() <= laid - 10 {
                shot_levels.push(n);
                shots.push((shot, frame(r)));
            }
        }
        // The tick ten bricks are down, mid-play.
        if !shot_mid_play && r.scene() == "Solas" && r.game.standing.len() <= ROWS * COLUMNS - 10 {
            shot_mid_play = true;
            shots.push(("clear_mid_play", frame(r)));
        }
        // Four ticks after the first tech brick breaks: near the flare's peak.
        if first_surge.is_none() && r.game.surges == 1 {
            first_surge = Some(ticks);
        }
        if first_surge.is_some_and(|at| ticks == at + 4) {
            shots.push(("clear_surge", frame(r)));
        }
        // Three ticks after the first bomb: shaking, the blast flaring.
        if first_blast.is_none() && r.game.blasts > 0 {
            first_blast = Some(ticks);
        }
        if first_blast.is_some_and(|at| ticks == at + 3) {
            assert!(r.world.camera().view() != backstage_core::Vec2::ZERO, "it shakes");
            shots.push(("clear_blast", frame(r)));
        }
        // Half a second after the first drop starts to fall.
        if first_drop.is_none() && !r.game.drops.is_empty() {
            first_drop = Some(ticks);
        }
        if first_drop.is_some_and(|at| ticks == at + 30) {
            assert!(!r.game.drops.is_empty(), "still falling");
            shots.push(("clear_drop", frame(r)));
        }
        // Half a second after the paddle first widens.
        if first_catch.is_none() && r.game.wide_left.is_some() {
            first_catch = Some(ticks);
        }
        if first_catch.is_some_and(|at| ticks == at + 30) {
            shots.push(("clear_wide", frame(r)));
        }
        // Half a second after the ball first splits into three.
        if first_split.is_none() && r.game.extra.len() == EXTRA_BALLS {
            first_split = Some(ticks);
        }
        if first_split.is_some_and(|at| ticks == at + 30) {
            shots.push(("clear_multi", frame(r)));
        }
        if r.scenes.last().is_some_and(|(at, scene)| scene == "Over" && ticks == at + 30) {
            shots.push(("clear_over", frame(r)));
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
        check(name, image);
    }
}

#[test]
fn the_lose_replay_looks_as_it_did() {
    let mut over = None;
    play(LOSE, |r| {
        if over.is_none()
            && r.scenes.last().is_some_and(|(at, scene)| scene == "Over" && r.world.ticks() == at + 30)
        {
            over = Some(frame(r));
        }
    });
    check("lose_over", &over.expect("it reached Over"));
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
    let image = frame_at(&replay, 2);
    let rows = golden::image::imageops::crop_imm(&image, 0, 2 * 45, 2 * STAGE_W as u32, 2 * 135).to_image();
    check("bricks_2x", &rows);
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
    use brick_breaker::project::{Kind, brick_comp, brick_position};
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
        assert!(replay.world.play(handle, break_clip(brick_comp(kind, 0))), "{kind:?}");
        if kind == Kind::Tech {
            let light = project.compositions[&brick_comp(kind, 0)].node_named("light").unwrap();
            replay.world.set_node(&project, handle, light, Property::Visible, Value::Bool(false));
        }
    }
    for _ in 0..12 {
        replay.step(&InputFrame::default());
    }
    let image = frame_at(&replay, 2);
    let (from, to) = (brick_position(1, 0), brick_position(2, 3));
    let half = Vec2::new(BRICK_W, BRICK_H) * 0.5 + Vec2::splat(4.0);
    let (x, y) = ((from.x - half.x) as u32 * 2, (from.y - half.y) as u32 * 2);
    let (w, h) = (((to.x - from.x) + 2.0 * half.x) as u32 * 2, ((to.y - from.y) + 2.0 * half.y) as u32 * 2);
    let crop = golden::image::imageops::crop_imm(&image, x, y, w, h).to_image();
    check("bricks_breaking_2x", &crop);
}
