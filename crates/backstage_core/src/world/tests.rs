use super::*;
use crate::sample::{self, ids::*};
use crate::test_util::run_until;

fn s(n: i64, d: i64) -> Time {
    Time::from_ratio(n, d)
}

fn loaded() -> (Project, World, Handle) {
    let p = sample::bounce();
    let world = World::load(&p, p.home());
    let root = world.root().unwrap();
    (p, world, root)
}

#[test]
fn loading_spawns_the_authored_tree() {
    let (p, world, root) = loaded();
    assert_eq!(world.len(), 4, "the stage, the eyes, and two balls");
    assert_eq!(world.get(root).unwrap().comp, STAGE);
    assert_eq!(world.node_path(root), Some(vec![]));
    for (node, comp) in [(FREE_BALL, BALL), (SYNCED_BALL, BALL), (EYES, BLINKER)] {
        let h = world.child(root, node).unwrap();
        let instance = world.get(h).unwrap();
        assert_eq!((instance.comp, instance.parent, instance.node), (comp, Some(root), Some(node)));
        assert_eq!(world.node_path(h), Some(vec![node]));
    }
    assert_eq!(world.child(root, GROUND), None, "not an instance");
    assert_eq!(World::load(&p, p.home()), world, "deterministic");
}

#[test]
fn worlds_round_trip_through_ron() {
    let (p, mut world, root) = loaded();
    let ball = world.child(root, FREE_BALL).unwrap();
    run_until(&mut world, s(1, 1));
    world.crossfade(&p, ball, BALL_SQUASH, s(1, 5));
    world.despawn(world.child(root, EYES).unwrap());
    let text = ron::to_string(&world).unwrap();
    assert_eq!(ron::from_str::<World>(&text).unwrap(), world);
}

#[test]
fn stale_handles_read_as_gone() {
    let (p, mut world, root) = loaded();
    let ball = world.child(root, FREE_BALL).unwrap();
    assert!(world.despawn(ball));
    assert!(!world.despawn(ball), "already gone");
    assert_eq!(world.get(ball), None);
    assert_eq!(world.child(root, FREE_BALL), None, "unbound from its parent");
    assert_eq!(world.len(), 3);

    // The slot comes back with a new generation; the old handle stays stale.
    let again = world.spawn(&p, BALL, Some((root, FREE_BALL))).unwrap();
    assert_eq!(again.index, ball.index);
    assert_eq!(again.generation, ball.generation + 1);
    assert_eq!(world.get(ball), None);
    assert!(world.get(again).is_some());
    assert!(!world.play(ball, BALL_SQUASH));
}

#[test]
fn despawning_takes_the_subtree() {
    let (p, mut world, root) = loaded();
    let ball = world.child(root, FREE_BALL).unwrap();
    assert!(world.despawn(root));
    assert!(world.is_empty());
    assert_eq!((world.root(), world.get(ball)), (None, None));
    // A new root reuses the freed slots.
    world.spawn(&p, p.home(), None).unwrap();
    assert_eq!(world.len(), 4);
    assert_eq!(world.slots.len(), 4);
}

#[test]
fn spawn_refuses_what_the_document_does_not_say() {
    let (p, mut world, root) = loaded();
    assert_eq!(world.spawn(&p, BALL, Some((root, FREE_BALL))), None, "already bound");
    assert_eq!(world.spawn(&p, BALL, Some((root, GROUND))), None, "not an instance node");
    world.despawn(world.child(root, EYES).unwrap());
    assert_eq!(world.spawn(&p, BALL, Some((root, EYES))), None, "eyes instance the blinker");
    assert_eq!(world.spawn(&p, CompId::from_raw(1), None), None, "no such composition");
    assert!(world.spawn(&p, BLINKER, Some((root, EYES))).is_some());
}

#[test]
fn default_animations_follow_the_authored_nodes() {
    let (p, world, root) = loaded();
    assert_eq!(world.default_animation(&p, root), Some(STAGE_MAIN));
    assert_eq!(world.default_animation(&p, world.child(root, FREE_BALL).unwrap()), Some(BALL_BOUNCE));
    assert_eq!(world.default_animation(&p, world.child(root, EYES).unwrap()), Some(BLINKER_BLINK));
}

#[test]
fn crossfade_from_implicit_default() {
    let (p, mut world, root) = loaded();
    let ball = world.child(root, FREE_BALL).unwrap();
    run_until(&mut world, s(1, 1));
    world.crossfade(&p, ball, BALL_SQUASH, s(1, 5));
    let layers = &world.get(ball).unwrap().mixer.as_ref().unwrap().layers;
    assert_eq!(layers.len(), 2);
    assert_eq!((layers[0].animation, layers[0].started), (BALL_BOUNCE, Time::ZERO));
    assert_eq!((layers[1].animation, layers[1].started), (BALL_SQUASH, s(1, 1)));
    assert_eq!(layers[0].weight.at(s(11, 10)), 0.5);
    assert_eq!(layers[1].weight.at(s(11, 10)), 0.5);
}

#[test]
fn crossfading_back_reuses_the_layer() {
    let (p, mut world, root) = loaded();
    let ball = world.child(root, FREE_BALL).unwrap();
    run_until(&mut world, s(1, 1));
    world.crossfade(&p, ball, BALL_SQUASH, s(1, 5));
    // Halfway through, go back to bounce: it fades up from 0.5, not restarting.
    run_until(&mut world, s(11, 10));
    world.crossfade(&p, ball, BALL_BOUNCE, s(1, 5));
    let layers = &world.get(ball).unwrap().mixer.as_ref().unwrap().layers;
    assert_eq!(layers.len(), 2);
    assert_eq!(layers[0].started, Time::ZERO);
    assert_eq!(layers[0].weight.at(s(11, 10)), 0.5);
    assert_eq!(layers[0].weight.at(s(13, 10)), 1.0);
    assert_eq!(layers[1].weight.at(s(13, 10)), 0.0);
}

#[test]
fn prune_drops_only_finished_fade_outs() {
    let (p, mut world, root) = loaded();
    let ball = world.child(root, FREE_BALL).unwrap();
    run_until(&mut world, s(1, 1));
    world.crossfade(&p, ball, BALL_SQUASH, s(1, 5));
    let layers = |w: &World| w.get(ball).unwrap().mixer.clone().unwrap().layers;
    run_until(&mut world, s(11, 10));
    world.prune();
    assert_eq!(layers(&world).len(), 2, "still fading");
    run_until(&mut world, s(6, 5));
    world.prune();
    assert_eq!(layers(&world).len(), 1);
    assert_eq!(layers(&world)[0].animation, BALL_SQUASH);
}

#[test]
fn zero_duration_crossfade_is_play() {
    let (p, mut a, root) = loaded();
    run_until(&mut a, s(1, 1));
    let mut b = a.clone();
    let ball = a.child(root, FREE_BALL).unwrap();
    a.crossfade(&p, ball, BALL_SQUASH, Time::ZERO);
    b.play(ball, BALL_SQUASH);
    assert_eq!(a, b);
}

// Clocks (ADR 0008's addendum).

use crate::test_util::clocks::*;

fn rate(num: i64, den: i64) -> Rate {
    Rate::new(num, den).unwrap()
}

/// The world of [`clocked_sample`](crate::test_util::clocked_sample).
fn clocked() -> (Project, World, Handle) {
    let p = crate::test_util::clocked_sample();
    let world = World::load(&p, p.home());
    let root = world.root().unwrap();
    (p, world, root)
}

fn time(world: &World, h: Handle) -> Time {
    world.instance_time(h).unwrap()
}

#[test]
fn loading_starts_the_projects_clocks_at_zero() {
    let (_, world, root) = clocked();
    assert_eq!(world.clocks().keys().copied().collect::<Vec<_>>(), [WORLD, PLANTS, UI]);
    let plants = world.clock(PLANTS).unwrap();
    assert_eq!((plants.now(), plants.rate(), plants.parent()), (Time::ZERO, rate(1, 2), Some(WORLD)));
    assert_eq!(
        world.get(world.child(root, FREE_BALL).unwrap()).unwrap().clock,
        Some(PLANTS),
        "from its node"
    );
    assert_eq!(world.get(world.child(root, SYNCED_BALL).unwrap()).unwrap().clock, None);
    assert_eq!(world.get(root).unwrap().clock, None);
}

#[test]
fn clocks_run_at_their_parents_advance_times_their_rate() {
    let (_, mut world, _) = clocked();
    crate::test_util::run(&mut world, s(4, 1));
    let now = |id| world.clock_now(id).unwrap();
    assert_eq!((now(WORLD), now(PLANTS), now(UI)), (s(2, 1), s(1, 1), s(4, 1)));
}

#[test]
fn instances_run_on_their_clock_or_their_parent() {
    let (_, mut world, root) = clocked();
    let (free, synced) = (world.child(root, FREE_BALL).unwrap(), world.child(root, SYNCED_BALL).unwrap());
    crate::test_util::run(&mut world, s(4, 1));
    assert_eq!(time(&world, root), s(4, 1), "the root runs on real time");
    assert_eq!(time(&world, synced), s(4, 1), "inherits the root's");
    assert_eq!(time(&world, free), s(1, 1), "on plants: a quarter");
}

#[test]
fn an_instance_rate_slows_its_subtree_but_not_a_clocked_child() {
    let (_, mut world, root) = clocked();
    let (free, synced) = (world.child(root, FREE_BALL).unwrap(), world.child(root, SYNCED_BALL).unwrap());
    assert!(world.set_rate(root, rate(1, 3)));
    crate::test_util::run(&mut world, s(3, 1));
    assert_eq!(time(&world, root), s(1, 1));
    assert_eq!(time(&world, synced), s(1, 1), "under the root: a third too");
    assert_eq!(time(&world, free), s(3, 4), "its own clock ignores the root's rate");
}

#[test]
fn instance_times_are_exact_at_awkward_rates() {
    let (_, mut world, root) = loaded();
    let free = world.child(root, FREE_BALL).unwrap();
    // A tick doesn't divide by 11: exact only if every remainder carries.
    world.set_rate(free, rate(1, 11));
    crate::test_util::run(&mut world, Time::from_secs(60));
    assert_eq!(time(&world, free), Time::from_flicks(60 * crate::time::FLICKS_PER_SECOND / 11));
}

#[test]
fn a_crossfade_on_a_slowed_instance_takes_longer_in_real_time() {
    let (p, mut world, root) = loaded();
    let ball = world.child(root, FREE_BALL).unwrap();
    world.set_rate(ball, rate(1, 2));
    world.crossfade(&p, ball, BALL_SQUASH, s(1, 5));
    let squash = |w: &World| w.get(ball).unwrap().mixer.as_ref().unwrap().layers[1].weight.at(time(w, ball));
    run_until(&mut world, s(1, 5));
    assert_eq!(squash(&world), 0.5, "half way after 0.2 s");
    run_until(&mut world, s(2, 5));
    assert_eq!(squash(&world), 1.0);
}

#[test]
fn clocked_worlds_round_trip_and_replay_identically() {
    let (_, mut a, root) = clocked();
    a.set_rate(root, rate(2, 3));
    let mut b = a.clone();
    crate::test_util::run(&mut a, s(7, 3));
    crate::test_util::run(&mut b, s(7, 3));
    assert_eq!(a, b, "deterministic");
    let text = ron::to_string(&a).unwrap();
    assert_eq!(ron::from_str::<World>(&text).unwrap(), a);
}

#[test]
fn a_ramp_measured_on_a_slowed_parent_takes_longer() {
    let (_, mut world, _) = clocked();
    // `plants` runs under `world` (half speed): a 1 s ramp takes 2 s real.
    world.ramp_clock_rate(PLANTS, Rate::ONE, s(1, 1));
    crate::test_util::run(&mut world, s(1, 1));
    assert_eq!(world.clock(PLANTS).unwrap().target(), Rate::ONE, "still ramping");
    crate::test_util::run(&mut world, s(1, 1));
    let plants = world.clock(PLANTS).unwrap();
    assert_eq!((plants.rate(), plants.target()), (Rate::ONE, Rate::ONE), "done");
}

#[test]
fn a_hit_stop_on_a_slowed_parent_lasts_longer_in_real_time() {
    let (_, mut world, root) = clocked();
    let free = world.child(root, FREE_BALL).unwrap();
    // 0.1 s of `world` time is 0.2 s real.
    world.hit_stop(PLANTS, s(1, 10));
    crate::test_util::run(&mut world, s(1, 5));
    assert_eq!(world.clock_now(PLANTS), Some(Time::ZERO));
    assert_eq!(time(&world, free), Time::ZERO, "the ball on it stops too");
    assert_eq!(time(&world, root), s(1, 5), "the root doesn't");
    crate::test_util::run(&mut world, s(2, 5));
    assert_eq!(world.clock_now(PLANTS), Some(s(1, 10)), "0.4 s real → 0.2 s world → 0.1 s plants");
}

#[test]
fn pausing_a_parent_freezes_its_children_but_not_a_sibling() {
    let (_, mut world, root) = clocked();
    let free = world.child(root, FREE_BALL).unwrap();
    crate::test_util::run(&mut world, s(1, 1));
    let before = (world.clock_now(WORLD), world.clock_now(PLANTS), time(&world, free));
    assert!(world.pause_clock(WORLD));
    crate::test_util::run(&mut world, s(1, 1));
    assert_eq!((world.clock_now(WORLD), world.clock_now(PLANTS), time(&world, free)), before);
    assert_eq!(world.clock_now(UI), Some(s(2, 1)), "ui keeps running");
    assert!(world.resume_clock(WORLD));
    crate::test_util::run(&mut world, s(1, 1));
    assert_eq!(world.clock_now(WORLD), Some(s(1, 1)), "at its old rate: half of 2 s");
}

#[test]
fn setting_a_rate_during_play_never_jumps() {
    let (_, mut world, _) = clocked();
    crate::test_util::run(&mut world, s(1, 3));
    let before = world.clock_now(UI).unwrap();
    world.set_clock_rate(UI, Rate::new(1, 11).unwrap());
    crate::test_util::run(&mut world, s(11, 1));
    let moved = world.clock_now(UI).unwrap() - before;
    assert!((moved.flicks() - Time::from_secs(1).flicks()).abs() <= 1, "{moved:?}");
}

/// A clock or instance at the end of time has stopped, so what runs on it
/// stops too, however much slower it runs.
#[test]
fn the_end_of_time_stops_children_too() {
    let (_, mut world, root) = clocked();
    let free = world.child(root, FREE_BALL).unwrap();
    // On its parent instance's time, not a clock's.
    world.get_mut(free).unwrap().clock = None;
    world.set_rate(free, Rate::new(1, 1_000).unwrap());
    world.set_rate(root, Rate::MAX);
    world.set_clock_rate(WORLD, Rate::MAX);
    world.set_clock_rate(PLANTS, Rate::new(1, 1_000).unwrap());
    let read = |w: &World| (w.clock_now(PLANTS).unwrap(), time(w, free));
    world.advance(Time::from_secs(4));
    assert_eq!((world.clock_now(WORLD), time(&world, root)), (Some(Time::MAX), Time::MAX));
    let stopped = read(&world);
    assert!(stopped.0 > Time::ZERO && stopped.1 > Time::ZERO);
    world.advance(Time::from_secs(4));
    assert_eq!(read(&world), stopped);
    assert_eq!(world.clock_advance(WORLD), Some(Time::ZERO));
    assert_eq!(world.clock_advance(PLANTS), Some(Time::ZERO));
}

#[test]
fn unknown_clocks_and_gone_instances_are_refused() {
    let (_, mut world, root) = clocked();
    let missing = ClockId::from_raw(99);
    assert!(!world.set_clock_rate(missing, Rate::ONE));
    assert!(!world.ramp_clock_rate(missing, Rate::ONE, s(1, 1)));
    assert!(!world.pause_clock(missing));
    assert!(!world.resume_clock(missing));
    assert!(!world.hit_stop(missing, s(1, 1)));
    assert_eq!(world.clock_now(missing), None);
    let ball = world.child(root, FREE_BALL).unwrap();
    world.despawn(ball);
    assert!(!world.set_rate(ball, Rate::ONE));
    assert_eq!(world.instance_time(ball), None);
}

mod overrides {
    use super::*;
    use crate::animation::{Property, Value};

    #[test]
    fn set_node_checks_before_changing_anything() {
        let (p, mut world, root) = loaded();
        let ball = world.child(root, FREE_BALL).unwrap();
        let before = world.clone();
        let refused = [
            (ball, GROUND, Property::Y, Value::Number(1.0)), // not in the ball's composition
            (ball, BALL_BODY, Property::Y, Value::Bool(true)), // wrong kind
            (ball, BALL_BODY, Property::Drawing, Value::Index(0)), // not a flipbook
            (root, SYNCED_BALL, Property::TimeOffset, Value::Time(Time::ZERO)), // never
        ];
        for (h, node, prop, value) in refused {
            assert!(!world.set_node(&p, h, node, prop, value), "{node:?} {prop:?}");
        }
        assert!(!world.set(&p, root, Property::X, Value::Number(1.0)), "the root has no placement");
        world.despawn(ball);
        let stale = world.clone();
        assert!(!world.set(&p, ball, Property::X, Value::Number(1.0)), "stale");
        assert_eq!(world, stale);
        assert_eq!(before.len(), world.len() + 1);
    }

    #[test]
    fn set_writes_the_placement_on_the_parent_and_clear_removes_it() {
        let (p, mut world, root) = loaded();
        let ball = world.child(root, FREE_BALL).unwrap();
        assert!(world.set(&p, ball, Property::X, Value::Number(10.0)));
        assert_eq!(world.node_override(root, FREE_BALL, Property::X), Some(Value::Number(10.0)));
        assert_eq!(world.placement_override(ball, Property::X), Some(Value::Number(10.0)));
        assert!(world.clear(ball, Property::X));
        assert!(!world.clear(ball, Property::X), "already cleared");
        assert!(world.get(root).unwrap().overrides.is_empty(), "no empty maps left behind");
        assert_eq!(world, World::load(&p, p.home()));
    }

    #[test]
    fn overrides_round_trip_and_cost_nothing_when_unset() {
        let (p, mut world, root) = loaded();
        let plain = ron::to_string(&world).unwrap();
        assert!(!plain.contains("overrides"));
        let ball = world.child(root, FREE_BALL).unwrap();
        world.set(&p, ball, Property::Visible, Value::Bool(false));
        world.set_node(&p, ball, BALL_BODY, Property::Opacity, Value::Number(0.5));
        let text = ron::to_string(&world).unwrap();
        assert_eq!(ron::from_str::<World>(&text).unwrap(), world);
    }

    #[test]
    fn despawning_drops_an_instances_overrides() {
        let (p, mut world, root) = loaded();
        let ball = world.child(root, FREE_BALL).unwrap();
        world.set_node(&p, ball, BALL_BODY, Property::Y, Value::Number(0.0));
        world.despawn(ball);
        let again = world.spawn(&p, BALL, Some((root, FREE_BALL))).unwrap();
        assert!(world.get(again).unwrap().overrides.is_empty());
    }
}

mod find {
    use super::*;

    #[test]
    fn instances_by_name_and_path() {
        let p = sample::crowd(2);
        let world = World::load(&p, p.home());
        let root = world.root().unwrap();
        assert_eq!(world.find(&p, root, "free ball"), world.child(root, FREE_BALL));
        let pair = world.find(&p, root, "pair 1").unwrap();
        let synced = world.find(&p, root, "pair 1/synced").unwrap();
        assert_eq!(world.get(synced).unwrap().parent, Some(pair));
        assert_eq!(world.find(&p, pair, "synced"), Some(synced));
        for missing in ["nobody", "pair 1/nobody", "ground", "free ball/body", ""] {
            assert_eq!(world.find(&p, root, missing), None, "{missing:?}");
        }
    }

    #[test]
    fn duplicate_names_find_the_first_in_tree_order() {
        let mut p = sample::bounce();
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        // Name both balls alike; the free ball comes first among the stage's children.
        stage.nodes.get_mut(&SYNCED_BALL).unwrap().name = "free ball".into();
        assert_eq!(stage.node_named("free ball"), Some(FREE_BALL));
        let children = &mut stage.nodes.get_mut(&STAGE_ROOT).unwrap().children;
        children.retain(|&c| c != SYNCED_BALL);
        children.insert(0, SYNCED_BALL);
        assert_eq!(stage.node_named("free ball"), Some(SYNCED_BALL), "tree order, not ID order");
    }
}

mod texts {
    use super::*;
    use crate::eval::{DrawContent, evaluate};
    use crate::input::InputFrame;
    use crate::node::{NodeKind, Text};

    /// The sample with its ground turned into the text "0", in a font.
    fn with_text() -> (Project, World, Handle) {
        let mut p = sample::bounce();
        let font = crate::AssetId::from_raw(1);
        let asset =
            crate::Asset { name: "Font".into(), path: "assets/f.ttf".into(), kind: crate::AssetKind::Font };
        p.assets.insert(font, asset);
        let ground = p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap();
        ground.kind = NodeKind::Text(Text::new("0", font, 24.0, crate::Color::BLACK));
        p.validate().unwrap();
        let world = World::load(&p, p.home());
        let root = world.root().unwrap();
        (p, world, root)
    }

    /// The strings the scene shows for `node`.
    fn shown(p: &Project, world: &World, node: NodeId) -> Vec<String> {
        let scene = evaluate(p, world, Time::ZERO);
        let strings = scene.items.iter().filter(|i| i.node == node).filter_map(|i| match &i.content {
            DrawContent::Text { string, .. } => Some(string.to_string()),
            _ => None,
        });
        strings.collect()
    }

    #[test]
    fn code_shows_its_string_over_the_nodes_own() {
        let (p, mut world, root) = with_text();
        assert_eq!(shown(&p, &world, GROUND), ["0"]);
        assert!(world.set_text(&p, root, GROUND, "120"));
        assert_eq!(world.text_override(root, GROUND), Some("120"));
        assert_eq!(shown(&p, &world, GROUND), ["120"]);
        assert!(world.set_text(&p, root, GROUND, "130"));
        assert_eq!(shown(&p, &world, GROUND), ["130"]);
        // Frames between ticks show it as set: strings don't interpolate.
        let ahead = world.looking_ahead(&p, Time::from_ratio(1, 120));
        assert_eq!(shown(&p, &ahead, GROUND), ["130"]);

        assert!(world.clear_text(root, GROUND));
        assert!(!world.clear_text(root, GROUND), "already cleared");
        assert_eq!(shown(&p, &world, GROUND), ["0"]);
        assert_eq!(world, World::load(&p, p.home()), "nothing left behind");
    }

    #[test]
    fn set_text_is_only_for_text_nodes_of_live_instances() {
        let (p, mut world, root) = with_text();
        let ball = world.child(root, FREE_BALL).unwrap();
        let before = world.clone();
        assert!(!world.set_text(&p, ball, BALL_BODY, "x"), "a shape");
        assert!(!world.set_text(&p, ball, GROUND, "x"), "not in the ball's composition");
        assert!(!world.set_text(&p, root, NodeId::from_raw(12345), "x"), "no such node");
        world.despawn(ball);
        assert!(!world.set_text(&p, ball, BALL_BODY, "x"), "stale");
        assert_eq!(world.len() + 1, before.len());
        assert!(world.get(root).unwrap().texts.is_empty());
    }

    #[test]
    fn texts_round_trip_and_cost_nothing_when_unset() {
        let (p, mut world, root) = with_text();
        assert!(!ron::to_string(&world).unwrap().contains("texts"));
        world.set_text(&p, root, GROUND, "Score: 7");
        let text = ron::to_string(&world).unwrap();
        assert_eq!(ron::from_str::<World>(&text).unwrap(), world);
    }

    #[test]
    fn game_code_sets_text_by_node_name() {
        let (p, mut world, root) = with_text();
        let input = InputFrame::default();
        let mut cx = crate::Cx::new(&p, &mut world, &input);
        assert!(cx.set_text(root, "ground", "42"));
        assert!(!cx.set_text(root, "eyes", "42"), "an instance node");
        assert!(!cx.set_text(root, "nothing", "42"));
        assert_eq!(shown(&p, &world, GROUND), ["42"]);
        let mut cx = crate::Cx::new(&p, &mut world, &input);
        assert!(cx.clear_text(root, "ground"));
        assert_eq!(shown(&p, &world, GROUND), ["0"]);
    }
}
