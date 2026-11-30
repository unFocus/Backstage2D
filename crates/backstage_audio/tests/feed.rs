//! The feed: from `step` to the mixer's messages.

mod common;

use backstage_audio::{Feed, Message};
use backstage_core::{Cx, Game, InputFrame, MusicId, Project, Rate, Time, step};
use common::*;
use serde::{Deserialize, Serialize};

/// Starts `loop` at tick 1, hits `dc` at tick 2, halves the `game` clock at
/// tick 3, hit-stops it for 2 ticks at tick 5, stops the music with a fade
/// of 2 ticks at tick 8, and starts and stops more music at once at tick 9.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Script {
    music: Option<MusicId>,
}

impl Game for Script {
    fn tick(&mut self, cx: &mut Cx) {
        match cx.ticks() {
            1 => self.music = cx.play_music("loop"),
            2 => _ = cx.play_sound("dc"),
            3 => _ = cx.set_clock_rate("game", Rate::new(1, 2).unwrap()),
            5 => _ = cx.hit_stop("game", Time::from_ratio(2, 60)),
            8 => _ = cx.stop_music(self.music.unwrap(), Time::from_ratio(2, 60)),
            9 => {
                let quick = cx.play_music("loop").unwrap();
                cx.stop_music(quick, Time::ZERO);
            }
            _ => {}
        }
    }
}

fn messages(p: &Project) -> Vec<Vec<Message>> {
    let mut game = Script::default();
    let mut world = backstage_core::game::start(p, &mut game);
    let mut feed = Feed::new(&world);
    (0..12)
        .map(|_| {
            step(p, &mut world, &mut game, &InputFrame::default());
            feed.tick(p, &world)
        })
        .collect()
}

#[test]
fn each_ticks_sound() {
    let (p, _) = project();
    let ticks = messages(&p);
    let rates: Vec<f32> = ticks
        .iter()
        .map(|m| {
            m.iter()
                .find_map(|m| if let Message::Rate { rate, .. } = m { Some(*rate) } else { None })
                .unwrap()
        })
        .collect();
    assert_eq!(rates, [1.0, 1.0, 1.0, 0.5, 0.5, 0.0, 0.0, 0.5, 0.5, 0.5, 0.5, 0.5]);

    let others: Vec<(u64, Message)> = ticks
        .iter()
        .enumerate()
        .flat_map(|(t, m)| {
            m.iter().filter(|m| !matches!(m, Message::Rate { .. })).map(move |&m| (t as u64, m))
        })
        .collect();
    let fade = Time::from_ratio(2, 60);
    assert_eq!(
        others,
        [
            (1, Message::StartMusic { tick: 1, id: MusicId(0), sound: LOOP }),
            (2, Message::Play { tick: 2, sound: DC }),
            (8, Message::StopMusic { tick: 8, id: MusicId(0), fade }),
            // Started and stopped within tick 9: never heard.
        ]
    );
    for (t, m) in ticks.iter().enumerate() {
        for m in m {
            let stamped = match *m {
                Message::Rate { tick, .. }
                | Message::Play { tick, .. }
                | Message::StartMusic { tick, .. }
                | Message::StopMusic { tick, .. } => tick,
                _ => unreachable!(),
            };
            assert_eq!(stamped, t as u64);
        }
    }
}

#[test]
fn music_stopped_at_once_after_it_started_is_stopped_in_the_mixer() {
    let (p, _) = project();
    let mut world = backstage_core::World::start(&p);
    let mut feed = Feed::new(&world);
    let id = world.play_music(LOOP);
    step(&p, &mut world, &mut backstage_core::NoGame, &InputFrame::default());
    assert!(feed.tick(&p, &world).contains(&Message::StartMusic { tick: 0, id, sound: LOOP }));
    world.stop_music(id, Time::ZERO);
    step(&p, &mut world, &mut backstage_core::NoGame, &InputFrame::default());
    assert!(feed.tick(&p, &world).contains(&Message::StopMusic { tick: 1, id, fade: Time::ZERO }));
}
