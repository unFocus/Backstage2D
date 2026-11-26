use super::*;
use crate::sample::{self, ids::*};

fn s(n: i64, d: i64) -> Time {
    Time::from_ratio(n, d)
}

fn loaded() -> (Project, World, Handle) {
    let p = sample::bounce();
    let world = World::load(&p, p.root);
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
    assert_eq!(World::load(&p, p.root), world, "deterministic");
}

#[test]
fn worlds_round_trip_through_ron() {
    let (p, mut world, root) = loaded();
    let ball = world.child(root, FREE_BALL).unwrap();
    world.crossfade(&p, ball, BALL_SQUASH, s(1, 1), s(1, 5));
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
    assert!(!world.play(ball, BALL_SQUASH, Time::ZERO));
}

#[test]
fn despawning_takes_the_subtree() {
    let (p, mut world, root) = loaded();
    let ball = world.child(root, FREE_BALL).unwrap();
    assert!(world.despawn(root));
    assert!(world.is_empty());
    assert_eq!((world.root(), world.get(ball)), (None, None));
    // A new root reuses the freed slots.
    world.spawn(&p, p.root, None).unwrap();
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
    world.crossfade(&p, ball, BALL_SQUASH, s(1, 1), s(1, 5));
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
    world.crossfade(&p, ball, BALL_SQUASH, s(1, 1), s(1, 5));
    // Halfway through, go back to bounce: it fades up from 0.5, not restarting.
    world.crossfade(&p, ball, BALL_BOUNCE, s(11, 10), s(1, 5));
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
    world.crossfade(&p, ball, BALL_SQUASH, s(1, 1), s(1, 5));
    let layers = |w: &World| w.get(ball).unwrap().mixer.clone().unwrap().layers;
    world.prune(s(11, 10));
    assert_eq!(layers(&world).len(), 2, "still fading");
    world.prune(s(6, 5));
    assert_eq!(layers(&world).len(), 1);
    assert_eq!(layers(&world)[0].animation, BALL_SQUASH);
}

#[test]
fn zero_duration_crossfade_is_play() {
    let (p, mut a, root) = loaded();
    let mut b = a.clone();
    let ball = a.child(root, FREE_BALL).unwrap();
    a.crossfade(&p, ball, BALL_SQUASH, s(1, 1), Time::ZERO);
    b.play(ball, BALL_SQUASH, s(1, 1));
    assert_eq!(a, b);
}
