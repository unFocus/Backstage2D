//! The starter's game code, as the editor copies it into a project.

#[path = "../src/game.rs"]
mod game;

use backstage_core::replay::state_hash;
use backstage_core::{Cx, Game, InputFrame, NoGame, Property, World, sample};

/// The game started and run for `ticks`, by its world's hash.
fn play(mut game: impl Game, ticks: usize) -> u64 {
    let project = sample::bounce();
    let mut world = backstage_core::game::start(&project, &mut game);
    for _ in 0..ticks {
        backstage_core::step(&project, &mut world, &mut game, &InputFrame::default());
    }
    state_hash(&world, &())
}

/// Adding game code changes nothing until some is written.
#[test]
fn a_project_plays_as_it_did_without_code() {
    assert_eq!(play(game::MyGame::default(), 60), play(NoGame, 60));
}

/// The example in `tick`'s comment: this is the same code, run.
fn example(cx: &mut Cx) {
    if let Some(ball) = cx.find("ball") {
        let x = cx.number(ball, Property::X).unwrap_or(0.0);
        cx.set_number(ball, Property::X, x + 100.0 * cx.dt().as_secs_f64() as f32);
    }
}

#[test]
fn the_example_in_the_comment_works() {
    let squeezed = |text: &str| text.split_whitespace().collect::<String>();
    let comment: Vec<_> =
        include_str!("../src/game.rs").lines().filter_map(|line| line.trim().strip_prefix("///")).collect();
    let shown = comment.join("\n").split("```").nth(1).unwrap().trim_start_matches("ignore").to_owned();
    assert!(squeezed(include_str!("starter.rs")).contains(&squeezed(&shown)), "it isn't `example`:\n{shown}");

    let project = sample::scenes();
    let mut world = World::start(&project);
    let input = InputFrame::default();
    let mut cx = Cx::new(&project, &mut world, &input);
    let ball = cx.find("ball").unwrap();
    let before = cx.number(ball, Property::X).unwrap();
    example(&mut cx);
    let moved = cx.number(ball, Property::X).unwrap() - before;
    let expected = 100.0 * project.tick().as_secs_f64() as f32;
    assert!((moved - expected).abs() < 1e-3, "{moved}, not {expected}");
}
