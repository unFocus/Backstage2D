//! `step`: one fixed logic tick of the world, and the [`Ticker`] that turns
//! real time into whole ticks. See ADR 0008 ("`step` and `evaluate`") and
//! its "The fixed tick and input (M6)" implementation note.
//!
//! The world only ever moves in whole ticks, so the same project and inputs
//! give the same world at any frame rate. Rendering between ticks evaluates
//! a look-ahead copy ([`World::looking_ahead`]) and never feeds back.

use crate::game::{Cx, Game};
use crate::graph::Fired;
use crate::input::InputFrame;
use crate::project::Project;
use crate::time::Time;
use crate::world::World;

/// Most ticks one frame runs. Real time beyond that (a stall, a breakpoint,
/// a suspended laptop) is dropped, so the game slows down rather than
/// spending ever longer catching up.
pub const MAX_TICKS_PER_FRAME: u32 = 8;

/// Runs one logic tick of `project.tick()`, in ADR 0008's order:
/// input, the director, state machines, game code, collision, then the
/// clocks. State machines and collision come later.
pub fn step(project: &Project, world: &mut World, game: &mut impl Game, input: &InputFrame) {
    let tick = project.tick();
    world.played.clear();
    // 1. Input is this tick's frame; game code reads it below.
    // 2. The director: at most one scene change.
    direct(project, world, input, tick);
    // 3. State machines come with their item.
    // 4. Game code: first news of a scene entered since it last ran (by the
    //    director just now, or by its own `go_to` last tick), then its tick.
    let entered = std::mem::take(&mut world.entered);
    world.remember_overrides();
    let mut cx = Cx::new(project, world, input);
    if entered {
        game.scene_started(&mut cx);
    }
    game.tick(&mut cx);
    // 5. Collision comes with its item.
    // 6. Clocks, and with them every instance's time. After a scene change
    //    this is the new scene's first tick.
    world.advance(tick);
    // 7. The camera's shake, on its clock's advance.
    world.settle_camera(tick);
    world.finish_music(tick);
    world.ticks += 1;
}

/// The director's part of a tick: count the time in the scene, then take
/// the first transition whose trigger fired. The events it sees are those
/// raised since it last ran (so an event game code raises later in a tick
/// reaches the next one), and each is seen once.
fn direct(project: &Project, world: &mut World, input: &InputFrame, tick: Time) {
    let events = std::mem::take(&mut world.events);
    let Some(director) = world.director.as_mut() else { return };
    director.since += tick;
    let fired = Tick { project, input, events: &events, in_state: director.since };
    if let Some(next) = project.director.next(director.scene, &fired) {
        world.go_to(project, next);
    }
}

/// What happened this tick, as the director's triggers see it.
struct Tick<'a> {
    project: &'a Project,
    input: &'a InputFrame,
    events: &'a [String],
    in_state: Time,
}

impl Fired for Tick<'_> {
    fn action_pressed(&self, action: &str) -> bool {
        self.input.pressed(self.project, action)
    }
    fn event_raised(&self, event: &str) -> bool {
        self.events.iter().any(|e| e == event)
    }
    fn in_state(&self) -> Time {
        self.in_state
    }
}

/// How much of a frame's real time became ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Elapsed {
    /// Whole ticks to run now.
    pub ticks: u32,
    /// Real time dropped because the frame would have run more than
    /// [`MAX_TICKS_PER_FRAME`].
    pub dropped: Time,
}

/// Turns real time, a frame at a time, into whole ticks, keeping the
/// remainder for the next frame. Exact: a second of frames of any length is
/// always a second of ticks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ticker {
    tick: Time,
    /// Real time not yet run as a tick, in `0..tick`.
    leftover: Time,
}

impl Ticker {
    pub fn new(tick: Time) -> Self {
        assert!(tick > Time::ZERO, "a tick takes time");
        Self { tick, leftover: Time::ZERO }
    }

    /// Adds `real` time (negative counts as none) and says how many ticks
    /// are due.
    pub fn elapse(&mut self, real: Time) -> Elapsed {
        let total = self.leftover + real.max(Time::ZERO);
        let due = total.flicks() / self.tick.flicks();
        let ticks = due.min(MAX_TICKS_PER_FRAME as i64);
        let dropped = self.tick * (due - ticks);
        self.leftover = total - self.tick * due;
        Elapsed { ticks: ticks as u32, dropped }
    }

    /// Real time since the last tick: how far to look ahead when rendering.
    pub fn leftover(&self) -> Time {
        self.leftover
    }

    pub fn tick(&self) -> Time {
        self.tick
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::NoGame;
    use crate::sample;
    use crate::time::FLICKS_PER_SECOND;

    const TICK: Time = Time::from_flicks(FLICKS_PER_SECOND / 60);

    fn ms(n: i64) -> Time {
        Time::from_ratio(n, 1000)
    }

    #[test]
    fn whole_ticks_and_the_remainder() {
        let mut t = Ticker::new(TICK);
        assert_eq!(t.elapse(ms(10)), Elapsed { ticks: 0, dropped: Time::ZERO });
        assert_eq!(t.leftover(), ms(10));
        assert_eq!(t.elapse(ms(10)).ticks, 1, "20 ms is one 16.7 ms tick");
        assert_eq!(t.leftover(), ms(20) - TICK);
        assert_eq!(t.elapse(TICK * 3).ticks, 3);
        assert_eq!(t.elapse(Time::ZERO).ticks, 0);
        assert_eq!(t.elapse(-ms(5)).ticks, 0, "time never runs backwards");
        assert_eq!(t.leftover(), ms(20) - TICK);
    }

    #[test]
    fn an_hour_of_irregular_frames_is_an_hour_of_ticks() {
        let mut t = Ticker::new(TICK);
        let frames = [ms(7), Time::from_ratio(1, 60), ms(33), Time::from_ratio(1, 144), ms(16)];
        let (mut real, mut ticks) = (Time::ZERO, 0i64);
        let mut i = 0;
        while real < Time::from_secs(3600) {
            let frame = frames[i % frames.len()];
            real += frame;
            ticks += t.elapse(frame).ticks as i64;
            i += 1;
        }
        assert_eq!(TICK * ticks + t.leftover(), real, "nothing lost or invented");
    }

    #[test]
    fn a_stall_runs_at_most_the_cap_and_drops_the_rest() {
        let mut t = Ticker::new(TICK);
        let e = t.elapse(Time::from_secs(2) + ms(5));
        assert_eq!(e.ticks, MAX_TICKS_PER_FRAME);
        assert_eq!(e.dropped, TICK * (120 - MAX_TICKS_PER_FRAME as i64));
        assert_eq!(t.leftover(), Time::from_secs(2) + ms(5) - TICK * 120, "the fraction is kept");
    }

    #[test]
    fn step_moves_one_tick_of_the_projects_rate() {
        let mut p = sample::bounce();
        let mut world = World::load(&p, p.home());
        step(&p, &mut world, &mut NoGame, &InputFrame::default());
        assert_eq!((world.ticks(), world.instance_time(world.root().unwrap())), (1, Some(TICK)));
        p.settings.tick_rate = 30;
        step(&p, &mut world, &mut NoGame, &InputFrame::default());
        assert_eq!(world.instance_time(world.root().unwrap()), Some(TICK + Time::from_ratio(1, 30)));
        assert_eq!(world.ticks(), 2);
    }

    /// Plays `world` for `seconds` with frames of `frame`, the way the
    /// player does, and returns the world and what the last frame drew from.
    fn play(project: &Project, frame: Time, seconds: i64) -> (World, World) {
        let mut world = World::load(project, project.home());
        let mut ticker = Ticker::new(project.tick());
        let mut real = Time::ZERO;
        let end = Time::from_secs(seconds);
        while real < end {
            let dt = frame.min(end - real);
            real += dt;
            for _ in 0..ticker.elapse(dt).ticks {
                step(project, &mut world, &mut NoGame, &InputFrame::default());
            }
        }
        let shown = world.looking_ahead(project, ticker.leftover());
        (world, shown)
    }

    #[test]
    fn the_world_is_the_same_at_any_frame_rate() {
        let p = crate::test_util::clocked_sample();
        let (want, _) = play(&p, TICK, 3);
        for frame in [Time::from_ratio(1, 30), Time::from_ratio(1, 144), ms(7), ms(41)] {
            let (world, _) = play(&p, frame, 3);
            assert_eq!(world, want, "{frame:?} frames");
        }
    }

    #[test]
    fn what_is_drawn_between_ticks_is_the_world_at_that_moment() {
        // Frames of 7 ms never line up with ticks; what each frame draws is
        // still exactly the world advanced by the real time so far.
        let p = crate::test_util::clocked_sample();
        let (_, shown) = play(&p, ms(7), 1);
        let mut exact = World::load(&p, p.home());
        exact.advance(Time::from_secs(1));
        let times = |w: &World| (w.iter().map(|(_, i)| i.time).collect::<Vec<_>>(), w.clocks().clone());
        let (shown_times, exact_times) = (times(&shown), times(&exact));
        assert_eq!(shown_times.0, exact_times.0);
        for (id, clock) in &exact_times.1 {
            assert_eq!(shown_times.1[id].now(), clock.now(), "{id:?}");
        }
        assert_eq!(
            crate::evaluate(&p, &shown, Time::ZERO),
            crate::evaluate(&p, &exact, Time::ZERO),
            "and so is what it draws"
        );
    }

    mod director {
        use super::*;
        use crate::graph::{Transition, Trigger};
        use crate::input::{InputEvent, InputState, Key};
        use crate::sample::ids::*;

        fn tick(p: &Project, w: &mut World, input: &InputFrame) -> Option<crate::StateId> {
            step(p, w, &mut NoGame, input);
            w.scene()
        }

        fn idle(p: &Project, w: &mut World, n: u64) {
            for _ in 0..n {
                step(p, w, &mut NoGame, &InputFrame::default());
            }
        }

        fn enter(state: &mut InputState, down: bool) -> InputFrame {
            state.apply(if down { InputEvent::KeyDown(Key::Enter) } else { InputEvent::KeyUp(Key::Enter) });
            state.take_frame()
        }

        #[test]
        fn starting_loads_the_start_scene() {
            let p = sample::scenes();
            let w = World::start(&p);
            assert_eq!(w.scene(), Some(TITLE_SCENE));
            assert_eq!(w.get(w.root().unwrap()).unwrap().comp, TITLE);
            assert_eq!(World::load(&p, p.home()).scene(), None, "a loaded world runs no director");
        }

        #[test]
        fn an_action_changes_scene_on_its_press_only() {
            let mut p = sample::scenes();
            // Make Play go back on the same action, so a held key would bounce.
            p.director.transitions.insert(
                0,
                Transition { from: Some(PLAY_SCENE), to: TITLE_SCENE, on: Trigger::Action("start".into()) },
            );
            let (mut w, mut keys) = (World::start(&p), InputState::default());
            assert_eq!(tick(&p, &mut w, &keys.take_frame()), Some(TITLE_SCENE));
            assert_eq!(tick(&p, &mut w, &enter(&mut keys, true)), Some(PLAY_SCENE));
            for _ in 0..3 {
                assert_eq!(tick(&p, &mut w, &keys.take_frame()), Some(PLAY_SCENE), "held, not pressed again");
            }
            tick(&p, &mut w, &enter(&mut keys, false));
            assert_eq!(tick(&p, &mut w, &enter(&mut keys, true)), Some(TITLE_SCENE), "a new press");
        }

        #[test]
        fn after_fires_on_the_exact_tick() {
            for rate in [60u32, 30] {
                let mut p = sample::scenes();
                p.settings.tick_rate = rate;
                let mut w = World::start(&p);
                let mut keys = InputState::default();
                assert_eq!(tick(&p, &mut w, &enter(&mut keys, true)), Some(PLAY_SCENE));
                let changed = w.ticks();
                let ten_seconds = 10 * rate as u64;
                idle(&p, &mut w, ten_seconds - 1);
                assert_eq!(w.scene(), Some(PLAY_SCENE), "{rate} Hz: not yet at {}", w.ticks());
                idle(&p, &mut w, 1);
                assert_eq!(w.scene(), Some(TITLE_SCENE), "{rate} Hz: 10 s after tick {changed}");
            }
        }

        #[test]
        fn events_fire_once() {
            let mut p = sample::scenes();
            p.director.transitions = vec![
                Transition { from: Some(TITLE_SCENE), to: PLAY_SCENE, on: Trigger::Event("go".into()) },
                Transition { from: Some(PLAY_SCENE), to: TITLE_SCENE, on: Trigger::Event("go".into()) },
            ];
            let mut w = World::start(&p);
            w.raise("go");
            assert_eq!(tick(&p, &mut w, &InputFrame::default()), Some(PLAY_SCENE));
            assert_eq!(tick(&p, &mut w, &InputFrame::default()), Some(PLAY_SCENE), "seen once, then gone");
            w.raise("other");
            assert_eq!(tick(&p, &mut w, &InputFrame::default()), Some(PLAY_SCENE));
        }

        #[test]
        fn at_most_one_scene_change_per_tick() {
            // Title → Play → Over, all on the same event: one tick moves one step.
            let mut p = sample::scenes();
            let over = crate::StateId::from_raw(0x0e7e);
            p.director.states.insert(over, crate::project::Scene::new("Over", BALL));
            let go = || Trigger::Event("go".into());
            p.director.transitions = vec![
                Transition { from: Some(TITLE_SCENE), to: PLAY_SCENE, on: go() },
                Transition { from: Some(PLAY_SCENE), to: over, on: go() },
            ];
            let mut w = World::start(&p);
            w.raise("go");
            assert_eq!(tick(&p, &mut w, &InputFrame::default()), Some(PLAY_SCENE), "not on to Over");
            w.raise("go");
            assert_eq!(tick(&p, &mut w, &InputFrame::default()), Some(over));
        }

        #[test]
        fn a_scene_change_replaces_the_tree_and_the_clocks_run_on() {
            let mut p = sample::scenes();
            let ui = crate::ClockId::from_raw(1);
            p.clocks.insert(ui, crate::ClockDef::new("ui"));
            let mut w = World::start(&p);
            idle(&p, &mut w, 30);
            let title_ball = w.child(w.root().unwrap(), TITLE_BALL).unwrap();
            let mut keys = InputState::default();
            tick(&p, &mut w, &enter(&mut keys, true));
            assert_eq!(w.get(title_ball), None, "the title's instances are gone");
            let root = w.get(w.root().unwrap()).unwrap();
            assert_eq!(root.comp, STAGE);
            assert_eq!(root.time, p.tick(), "the new scene has run one tick");
            assert_eq!(w.len(), 4, "the stage's tree, loaded as at the start");
            assert_eq!(w.clock_now(ui), Some(p.tick() * 31), "the clocks carried on");
        }

        #[test]
        fn going_to_a_scene() {
            let p = sample::scenes();
            let mut w = World::start(&p);
            assert!(w.go_to(&p, PLAY_SCENE));
            assert_eq!((w.scene(), w.get(w.root().unwrap()).unwrap().comp), (Some(PLAY_SCENE), STAGE));
            assert!(!w.go_to(&p, crate::StateId::from_raw(9)), "no such scene");
            assert_eq!(w.scene(), Some(PLAY_SCENE));
            let mut loaded = World::load(&p, p.home());
            assert!(!loaded.go_to(&p, PLAY_SCENE), "no director");
        }

        #[test]
        fn the_same_inputs_give_the_same_game() {
            let p = sample::scenes();
            let script: Vec<InputFrame> = {
                let mut keys = InputState::default();
                (0..900u32)
                    .map(|t| match t {
                        10 | 700 => enter(&mut keys, true),
                        11 | 701 => enter(&mut keys, false),
                        _ => keys.take_frame(),
                    })
                    .collect()
            };
            let run = || {
                let mut w = World::start(&p);
                let scenes: Vec<_> = script.iter().map(|f| tick(&p, &mut w, f)).collect();
                (w, scenes)
            };
            let (a, scenes) = run();
            assert_eq!(run(), (a.clone(), scenes.clone()));
            let changes: Vec<usize> = (1..scenes.len()).filter(|&i| scenes[i] != scenes[i - 1]).collect();
            assert_eq!(changes, [10, 610, 700], "play, back to the title after 10 s, play again");
            let text = ron::to_string(&a).unwrap();
            assert_eq!(ron::from_str::<World>(&text).unwrap(), a, "director state included");
        }
    }

    mod game {
        use super::*;
        use crate::animation::Property;
        use crate::game::{self, Cx, Game};
        use crate::graph::{Transition, Trigger};
        use crate::input::{Binding, InputEvent, InputState, Key};
        use crate::sample::ids::*;
        use serde::{Deserialize, Serialize};

        /// Moves the play scene's free ball right while "right" is held,
        /// and after 30 ticks in Play raises "done", which takes the
        /// director back to the title.
        #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
        struct Mover {
            started: u32,
            /// Each `scene_started`: the scene, and the ticks run before it.
            entered: Vec<(String, u64)>,
            in_play: u32,
            ticks: u64,
        }

        impl Game for Mover {
            fn start(&mut self, _cx: &mut Cx) {
                self.started += 1;
            }
            fn scene_started(&mut self, cx: &mut Cx) {
                self.entered.push((cx.scene().unwrap().to_owned(), cx.ticks()));
                self.in_play = 0;
            }
            fn tick(&mut self, cx: &mut Cx) {
                self.ticks += 1;
                if cx.scene() != Some("Play") {
                    return;
                }
                self.in_play += 1;
                let ball = cx.find("free ball").expect("the play scene has a free ball");
                if cx.held("right") {
                    let x = cx.number(ball, Property::X).unwrap();
                    cx.set_number(ball, Property::X, x + 2.0);
                }
                if self.in_play == 30 {
                    cx.raise("done");
                }
            }
        }

        fn project() -> Project {
            let mut p = sample::scenes();
            p.actions.insert("right".into(), vec![Binding::Key(Key::ArrowRight)]);
            p.director.transitions.push(Transition {
                from: Some(PLAY_SCENE),
                to: TITLE_SCENE,
                on: Trigger::Event("done".into()),
            });
            p
        }

        /// Enter on tick 3, the right arrow held over ticks 5..15.
        fn script() -> Vec<InputFrame> {
            let mut keys = InputState::default();
            (0..60u32)
                .map(|t| {
                    match t {
                        3 => keys.apply(InputEvent::KeyDown(Key::Enter)),
                        4 => keys.apply(InputEvent::KeyUp(Key::Enter)),
                        5 => keys.apply(InputEvent::KeyDown(Key::ArrowRight)),
                        15 => keys.apply(InputEvent::KeyUp(Key::ArrowRight)),
                        _ => {}
                    }
                    keys.take_frame()
                })
                .collect()
        }

        fn run(p: &Project, frames: &[InputFrame]) -> (World, Mover) {
            let mut mover = Mover::default();
            let mut world = game::start(p, &mut mover);
            for frame in frames {
                step(p, &mut world, &mut mover, frame);
            }
            (world, mover)
        }

        #[test]
        fn hooks_run_in_order_and_code_moves_things() {
            let p = project();
            let frames = script();
            let (world, mover) = run(&p, &frames[..20]);
            assert_eq!(mover.started, 1);
            // The start scene at once; Play on the tick Enter was pressed,
            // before that tick's `tick` (which counts toward `in_play`).
            assert_eq!(mover.entered, [("Title".into(), 0), ("Play".into(), 3)]);
            assert_eq!(mover.ticks, 20);
            assert_eq!(mover.in_play, 17);
            // Ten ticks held, 2 px each, from the rest x of 400.
            let ball = world.child(world.root().unwrap(), FREE_BALL).unwrap();
            assert_eq!(world.placement_override(ball, Property::X), Some(crate::Value::Number(420.0)));
            let ball_x = crate::evaluate(&p, &world, Time::ZERO).nodes[&FREE_BALL].props.transform.position.x;
            assert_eq!(ball_x, 420.0, "and the scene shows it");
        }

        #[test]
        fn an_event_game_code_raises_reaches_the_director_next_tick() {
            let p = project();
            let (_, mover) = run(&p, &script());
            // Play entered with 3 ticks run; its 30th tick (ticks 3..=32)
            // raises "done"; the director takes it on the next.
            assert_eq!(mover.entered.last(), Some(&("Title".into(), 33)));
        }

        #[test]
        fn a_scene_game_code_enters_is_announced_next_tick() {
            #[derive(Clone, Default, Serialize, Deserialize)]
            struct Jumper(Vec<(String, u64)>);
            impl Game for Jumper {
                fn scene_started(&mut self, cx: &mut Cx) {
                    self.0.push((cx.scene().unwrap().into(), cx.ticks()));
                }
                fn tick(&mut self, cx: &mut Cx) {
                    if cx.ticks() == 2 {
                        assert!(cx.go_to("Play"));
                        assert_eq!(cx.scene(), Some("Play"), "at once");
                        assert!(!cx.go_to("Nowhere"));
                    }
                }
            }
            let p = project();
            let mut jumper = Jumper::default();
            let mut world = game::start(&p, &mut jumper);
            for _ in 0..5 {
                step(&p, &mut world, &mut jumper, &InputFrame::default());
            }
            assert_eq!(jumper.0, [("Title".into(), 0), ("Play".into(), 3)]);
        }

        /// Moves the free ball 6 px right a tick, hides it on tick 3,
        /// and teleports it back to x = 0 on tick 5.
        #[derive(Clone, Default, Serialize, Deserialize)]
        struct Slider;
        impl Game for Slider {
            fn tick(&mut self, cx: &mut Cx) {
                let Some(ball) = cx.find("free ball") else { return };
                let x = cx.number(ball, Property::X).unwrap();
                cx.set_number(ball, Property::X, x + 6.0);
                if cx.ticks() == 2 {
                    cx.set(ball, Property::Visible, crate::Value::Bool(false));
                }
                if cx.ticks() == 4 {
                    cx.set_number(ball, Property::X, 0.0);
                    cx.snap(ball);
                }
            }
        }

        #[test]
        fn code_motion_is_interpolated_between_ticks() {
            let mut p = project();
            p.director.start = PLAY_SCENE;
            let mut slider = Slider;
            let mut world = game::start(&p, &mut slider);
            let ball = world.child(world.root().unwrap(), FREE_BALL).unwrap();
            let shown_x = |w: &World, dt: Time| {
                let x = w.looking_ahead(&p, dt).placement_override(ball, Property::X);
                let Some(crate::Value::Number(x)) = x else { panic!("no x override") };
                x
            };
            let half = Time::from_flicks(p.tick().flicks() / 2);
            step(&p, &mut world, &mut slider, &InputFrame::default());
            // Just set: nothing to come from, so it shows where it is.
            assert_eq!(shown_x(&world, half), 406.0);
            step(&p, &mut world, &mut slider, &InputFrame::default());
            assert_eq!(shown_x(&world, Time::ZERO), 406.0, "a tick behind at the tick");
            assert_eq!(shown_x(&world, half), 409.0, "halfway from 406 to 412");
            assert_eq!(shown_x(&world, p.tick()), 412.0);
            assert_eq!(world.placement_override(ball, Property::X), Some(crate::Value::Number(412.0)));

            step(&p, &mut world, &mut slider, &InputFrame::default());
            let hidden = world.looking_ahead(&p, Time::ZERO).placement_override(ball, Property::Visible);
            assert_eq!(hidden, Some(crate::Value::Bool(false)), "discrete values snap");

            step(&p, &mut world, &mut slider, &InputFrame::default());
            step(&p, &mut world, &mut slider, &InputFrame::default());
            assert_eq!(shown_x(&world, Time::ZERO), 0.0, "a snapped teleport doesn't streak");
            assert_eq!(world.looking_ahead(&p, half), world.looking_ahead(&p, half), "deterministic");
        }

        /// Records `clock_dt("slow")` each tick, and hit-stops that clock
        /// for 1.5 ticks on tick 3.
        #[derive(Clone, Default, Serialize, Deserialize)]
        struct Stopper(Vec<Option<Time>>);
        impl Game for Stopper {
            fn tick(&mut self, cx: &mut Cx) {
                self.0.push(cx.clock_dt("slow"));
                assert_eq!(cx.clock_dt("nowhere"), None);
                if cx.ticks() == 3 {
                    assert!(cx.hit_stop("slow", Time::from_flicks(cx.dt().flicks() * 3 / 2)));
                }
            }
        }

        #[test]
        fn code_reads_a_clocks_last_advance_and_stops_with_it() {
            let mut p = project();
            let slow = crate::id::ClockId::from_raw(1);
            p.clocks.insert(slow, crate::ClockDef::new("slow").with_rate(crate::Rate::new(1, 2).unwrap()));
            let mut stopper = Stopper::default();
            let mut world = game::start(&p, &mut stopper);
            for _ in 0..7 {
                step(&p, &mut world, &mut stopper, &InputFrame::default());
            }
            let half = Some(Time::from_flicks(p.tick().flicks() / 2));
            let quarter = Some(Time::from_flicks(p.tick().flicks() / 4));
            // Zero before the first advance; the hit-stop set on tick 3
            // holds from tick 4: one still tick, then the rest of the next.
            let zero = Some(Time::ZERO);
            assert_eq!(stopper.0, [zero, half, half, half, zero, quarter, half]);
            let text = ron::to_string(&world).unwrap();
            assert_eq!(ron::from_str::<World>(&text).unwrap().clock_advance(slow), half, "it serializes");
        }

        #[test]
        fn the_same_inputs_give_the_same_world_and_game() {
            let p = project();
            let frames = script();
            let (world, mover) = run(&p, &frames);
            assert_eq!(run(&p, &frames), (world.clone(), mover.clone()));
            let text = ron::to_string(&(&world, &mover)).unwrap();
            assert_eq!(ron::from_str::<(World, Mover)>(&text).unwrap(), (world, mover), "both serialize");
        }
    }

    mod camera {
        use super::*;
        use crate::game::{self, Cx, Game};
        use crate::geom::Vec2;
        use serde::{Deserialize, Serialize};

        /// Shakes on tick 2: in real time, or on the "slow" clock, which it
        /// hit-stops on the same tick.
        #[derive(Clone, Default, Serialize, Deserialize)]
        struct Shaker {
            on_clock: bool,
        }
        impl Game for Shaker {
            fn tick(&mut self, cx: &mut Cx) {
                if cx.ticks() != 2 {
                    return;
                }
                let four = Time::from_flicks(cx.dt().flicks() * 4);
                if self.on_clock {
                    assert!(cx.shake_on("slow", 6.0, four));
                    assert!(!cx.shake_on("nowhere", 6.0, four));
                    assert!(cx.hit_stop("slow", four));
                } else {
                    cx.shake(6.0, four);
                    cx.hit_stop("slow", four);
                }
            }
        }

        fn project() -> Project {
            let mut p = sample::scenes();
            let slow = crate::id::ClockId::from_raw(1);
            p.clocks.insert(slow, crate::ClockDef::new("slow"));
            p
        }

        /// The view after each of `n` ticks.
        fn views(p: &Project, shaker: Shaker, n: usize) -> Vec<Vec2> {
            let mut shaker = shaker;
            let mut world = game::start(p, &mut shaker);
            (0..n)
                .map(|_| {
                    step(p, &mut world, &mut shaker, &InputFrame::default());
                    world.camera().view()
                })
                .collect()
        }

        #[test]
        fn a_shake_runs_in_real_time_through_a_hit_stop() {
            let p = project();
            let v = views(&p, Shaker { on_clock: false }, 9);
            assert!(v[..2].iter().all(|v| *v == Vec2::ZERO), "{v:?}");
            assert!(v[2..5].iter().all(|v| *v != Vec2::ZERO), "{v:?}");
            assert!(v[6..].iter().all(|v| *v == Vec2::ZERO), "over after four ticks: {v:?}");
            assert_eq!(views(&p, Shaker { on_clock: false }, 9), v, "deterministic");
        }

        #[test]
        fn a_camera_at_rest_stays_out_of_saved_worlds() {
            let p = project();
            let mut shaker = Shaker::default();
            let mut world = game::start(&p, &mut shaker);
            for _ in 0..10 {
                step(&p, &mut world, &mut shaker, &InputFrame::default());
            }
            assert_eq!(world.camera(), &crate::world::Camera::default(), "back at rest after the shake");
            let text = ron::to_string(&world).unwrap();
            assert!(!text.contains("camera"), "replay hashes don't change: {text}");
        }

        #[test]
        fn a_shake_on_a_clock_waits_out_its_hit_stop() {
            let p = project();
            let v = views(&p, Shaker { on_clock: true }, 12);
            assert!(v[2..9].iter().all(|v| *v != Vec2::ZERO), "held four ticks, then four more: {v:?}");
            assert!(v[10..].iter().all(|v| *v == Vec2::ZERO), "{v:?}");
        }

        #[test]
        fn frames_between_ticks_move_the_view_smoothly() {
            let p = project();
            let mut shaker = Shaker::default();
            let mut world = game::start(&p, &mut shaker);
            for _ in 0..4 {
                step(&p, &mut world, &mut shaker, &InputFrame::default());
            }
            let before = {
                let mut w = world.clone();
                w.remember_overrides();
                w
            };
            let from = before.camera().view();
            step(&p, &mut world, &mut shaker, &InputFrame::default());
            let to = world.camera().view();
            let half = Time::from_flicks(p.tick().flicks() / 2);
            let shown = world.looking_ahead(&p, half).camera().view();
            assert!((shown - from.lerp(to, 0.5)).length() < 1e-4, "{from} → {to}: {shown}");
            world.snap_camera();
            assert_eq!(world.looking_ahead(&p, half).camera().view(), to, "a cut doesn't move");
            let text = ron::to_string(&world).unwrap();
            assert_eq!(ron::from_str::<World>(&text).unwrap(), world, "it serializes");
        }
    }

    mod sound {
        use super::*;
        use crate::game::{self, Cx, Game};
        use crate::id::{AssetId, SoundId};
        use crate::sound::{MusicId, Sound};
        use crate::{Asset, AssetKind};
        use serde::{Deserialize, Serialize};

        const HIT: SoundId = SoundId::from_raw(1);
        const THEME: SoundId = SoundId::from_raw(2);

        fn project() -> Project {
            let mut p = sample::bounce();
            let asset = AssetId::from_raw(1);
            p.assets.insert(
                asset,
                Asset { name: "blip".into(), path: "assets/blip.wav".into(), kind: AssetKind::Audio },
            );
            p.sounds.insert(HIT, Sound::file("hit", asset));
            p.sounds.insert(THEME, Sound { looping: true, ..Sound::file("theme", asset) });
            p
        }

        /// Hits twice on tick 2 and once on tick 5; starts the theme on tick
        /// 1, and stops it on tick 6 with a fade of 3 ticks (50 ms).
        #[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
        struct Band {
            theme: Option<MusicId>,
            unknown: Option<bool>,
        }

        impl Game for Band {
            fn tick(&mut self, cx: &mut Cx) {
                match cx.ticks() {
                    1 => self.theme = cx.play_music("theme"),
                    2 => {
                        cx.play_sound("hit");
                        cx.play_sound("hit");
                        self.unknown = Some(cx.play_sound("nope"));
                    }
                    5 => _ = cx.play_sound("hit"),
                    6 => assert!(cx.stop_music(self.theme.unwrap(), Time::from_ratio(1, 20))),
                    7 => assert!(!cx.stop_music(self.theme.unwrap(), Time::ZERO), "already stopping"),
                    _ => {}
                }
            }
        }

        /// Each tick's one-shots and music after it.
        fn run(p: &Project, ticks: usize) -> Vec<(Vec<SoundId>, Vec<MusicId>)> {
            let mut band = Band::default();
            let mut world = game::start(p, &mut band);
            (0..ticks)
                .map(|_| {
                    step(p, &mut world, &mut band, &InputFrame::default());
                    assert!(
                        world
                            .looking_ahead(p, Time::from_flicks(TICK.flicks() / 2))
                            .sounds_played()
                            .is_empty(),
                        "look-ahead is silent"
                    );
                    (world.sounds_played().to_vec(), world.music().keys().copied().collect())
                })
                .collect()
        }

        #[test]
        fn one_shots_are_their_ticks_events_and_music_is_state() {
            let p = project();
            let ticks = run(&p, 12);
            let played: Vec<_> = ticks.iter().map(|(s, _)| s.clone()).collect();
            let mut expected = vec![vec![]; 12];
            expected[2] = vec![HIT, HIT];
            expected[5] = vec![HIT];
            assert_eq!(played, expected);

            let playing: Vec<bool> = ticks.iter().map(|(_, m)| m == &[MusicId(0)]).collect();
            // Stopped in tick 6 with a 3-tick fade, which ends with tick 8:
            // forgotten as tick 8 ends.
            let expected: Vec<bool> = (0..12).map(|t| (1..=7).contains(&t)).collect();
            assert_eq!(playing, expected);
        }

        #[test]
        fn music_survives_scene_changes_and_serializes() {
            let p = project();
            let mut band = Band::default();
            let mut world = game::start(&p, &mut band);
            for _ in 0..3 {
                step(&p, &mut world, &mut band, &InputFrame::default());
            }
            assert_eq!(band.unknown, Some(false), "an unknown sound plays nothing");
            let theme = *world.music().get(&MusicId(0)).unwrap();
            assert_eq!((theme.sound, theme.started, theme.stopping), (THEME, 1, None));
            assert!(world.go_to(&p, p.director.start));
            assert_eq!(world.music().len(), 1);
            let text = ron::to_string(&world).unwrap();
            assert_eq!(ron::from_str::<World>(&text).unwrap(), world);
            assert_eq!(run(&p, 12), run(&p, 12), "deterministic");
        }

        #[test]
        fn music_stopped_without_a_fade_ends_with_its_tick() {
            let p = project();
            let mut world = World::start(&p);
            let id = world.play_music(THEME);
            assert_eq!(world.play_music(THEME), MusicId(1), "handles aren't reused");
            assert!(world.stop_music(id, Time::ZERO));
            step(&p, &mut world, &mut crate::game::NoGame, &InputFrame::default());
            assert_eq!(world.music().keys().copied().collect::<Vec<_>>(), [MusicId(1)]);
            assert!(!world.stop_music(id, Time::ZERO), "gone");
        }
    }
}
