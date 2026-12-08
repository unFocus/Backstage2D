//! `evaluate`: the document plus the world at a moment, as a flat list of
//! things to draw. Pure and deterministic. See ADR 0003 and ADR 0008.

pub mod blend;
pub mod clock;
pub mod ease;
pub mod scene;
pub mod track;

pub use scene::{DrawContent, DrawItem, LightItem, NodeState, Scene};

use crate::animation::{Animation, Property, Track, Value};
use crate::geom::{ColorTransform, Transform};
use crate::id::{CompId, NodeId};
use crate::node::{NodeKind, Repeat, TimeMode};
use crate::project::{Composition, Project};
use crate::time::Time;
use crate::world::{Handle, MAX_DEPTH, World};
use glam::{Affine2, Mat2, Vec2};
use std::borrow::Cow;
use std::collections::BTreeMap;

/// The project's stage at global time `now`.
pub fn evaluate<'p>(project: &'p Project, world: &World, now: Time) -> Scene<'p> {
    let root = world.root().and_then(|h| world.get(h)).map_or_else(|| project.home(), |i| i.comp);
    evaluate_from(project, world, root, now)
}

/// Any composition as the root (the editor edits one composition at a
/// time). The root runs as a free instance; the world's root plays it if it
/// is an instance of `root`, and its defaults play otherwise.
///
/// Live instances play on their own `time` (see [`World::advance`]). `now`
/// times only what the world doesn't: with no live root, the root reads
/// `now`, and so does everything under it that has no live instance.
pub fn evaluate_from<'p>(project: &'p Project, world: &World, root: CompId, now: Time) -> Scene<'p> {
    let mut eval =
        Evaluator { project, world, items: Vec::new(), nodes: BTreeMap::new(), lights: Vec::new() };
    if let Some(comp) = project.compositions.get(&root) {
        let handle = world.root().filter(|&h| world.get(h).is_some_and(|i| i.comp == root));
        let default = comp.default_animation;
        let (layers, reading) = eval.free_layers(comp, handle, default, now);
        // The camera moves everything, lights included: the stage point it
        // looks at is drawn at the origin.
        let view =
            Inherited { transform: Affine2::from_translation(-world.camera().view()), ..Inherited::ROOT };
        eval.composition(comp, layers, Place { handle, top: None, reading }, &view, 0);
    }
    let lighting = project.lighting_for(world.scene(), root);
    Scene { items: eval.items, nodes: eval.nodes, lights: eval.lights, lighting }
}

/// What a node inherits from its ancestors.
#[derive(Clone, Copy)]
struct Inherited {
    transform: Affine2,
    opacity: f32,
    color: ColorTransform,
}

impl Inherited {
    const ROOT: Inherited = Inherited {
        transform: Affine2::IDENTITY,
        opacity: 1.0,
        color: ColorTransform { multiply: [1.0; 4], add: [0.0; 4] },
    };
}

/// An animation to evaluate on a composition instance: which one, its clock
/// reading, how it repeats, and its weight.
struct LayerInput<'p> {
    anim: &'p Animation,
    clock: Time,
    repeat: Repeat,
    weight: f32,
}

/// An active layer of a composition instance, resolved to local time.
struct ActiveLayer<'p> {
    local: Time,
    weight: f32,
    tracks: BTreeMap<NodeId, Vec<&'p Track>>,
}

/// Where a composition instance sits.
#[derive(Clone, Copy)]
struct Place {
    /// The live instance playing it, if the world has one bound there.
    handle: Option<Handle>,
    /// The node of the evaluated composition it sits under; `None` for the
    /// evaluated composition itself.
    top: Option<NodeId>,
    /// Its clock reading: the live instance's time, or else its parent's
    /// reading. Free children with no live instance play on it.
    reading: Time,
}

/// One composition instance being walked.
struct Frame<'p> {
    comp: &'p Composition,
    layers: Vec<ActiveLayer<'p>>,
    /// Local time of the strongest layer; synced children follow it.
    dominant_local: Time,
    place: Place,
    depth: usize,
}

struct Evaluator<'p, 'w> {
    project: &'p Project,
    world: &'w World,
    items: Vec<DrawItem<'p>>,
    nodes: BTreeMap<NodeId, scene::NodeState>,
    lights: Vec<scene::LightItem>,
}

impl<'p> Evaluator<'p, '_> {
    /// Layers of a free instance, and its clock reading: the live
    /// instance's time (else `inherited`), played through its mixer, or
    /// else its default animation at full weight from time zero.
    fn free_layers(
        &self,
        comp: &'p Composition,
        handle: Option<Handle>,
        default: Option<crate::id::AnimId>,
        inherited: Time,
    ) -> (Vec<LayerInput<'p>>, Time) {
        let instance = handle.and_then(|h| self.world.get(h));
        let now = instance.map_or(inherited, |i| i.time);
        let layers = match instance.and_then(|i| i.mixer.as_ref()) {
            Some(mixer) => mixer
                .layers
                .iter()
                .filter_map(|layer| {
                    let anim = comp.animations.get(&layer.animation)?;
                    let weight = layer.weight.at(now);
                    (weight > 0.0).then_some(LayerInput {
                        anim,
                        clock: now - layer.started,
                        repeat: Repeat::Natural,
                        weight,
                    })
                })
                .collect(),
            None => default
                .and_then(|a| comp.animations.get(&a))
                .map(|anim| LayerInput { anim, clock: now, repeat: Repeat::Natural, weight: 1.0 })
                .into_iter()
                .collect(),
        };
        (layers, now)
    }

    fn composition(
        &mut self,
        comp: &'p Composition,
        inputs: Vec<LayerInput<'p>>,
        place: Place,
        inherited: &Inherited,
        depth: usize,
    ) {
        if depth > MAX_DEPTH {
            return;
        }
        let layers: Vec<ActiveLayer<'p>> = inputs
            .into_iter()
            .map(|input| {
                let mut tracks: BTreeMap<NodeId, Vec<&'p Track>> = BTreeMap::new();
                for track in &input.anim.tracks {
                    tracks.entry(track.node).or_default().push(track);
                }
                ActiveLayer {
                    local: clock::local_time(input.anim, input.clock, input.repeat),
                    weight: input.weight,
                    tracks,
                }
            })
            .collect();
        let dominant_local =
            blend::strongest(layers.iter().map(|l| (l.local, l.weight))).unwrap_or(Time::ZERO);
        let frame = Frame { comp, layers, dominant_local, place, depth };
        self.node(&frame, comp.root, inherited);
    }

    fn node(&mut self, frame: &Frame<'p>, id: NodeId, parent: &Inherited) {
        let Some(node) = frame.comp.nodes.get(&id) else { return };

        // Gather every layer's sample of every property this node animates.
        let mut samples: BTreeMap<Property, Vec<(Value, f32)>> = BTreeMap::new();
        for layer in &frame.layers {
            for track in layer.tracks.get(&id).map_or(&[][..], Vec::as_slice) {
                if let Some(value) = track::sample_track(track, layer.local) {
                    samples.entry(track.property).or_default().push((value, layer.weight));
                }
            }
        }
        let mut props = node.rest;
        let mut time_offset = None;
        for (property, contributions) in &samples {
            let rest = match (property, &node.kind) {
                (Property::TimeOffset, NodeKind::Instance(i)) => match i.time {
                    TimeMode::Synced { offset, .. } => Value::Time(offset),
                    TimeMode::Free { .. } => continue,
                },
                _ => props.get(*property),
            };
            let Some(value) = blend::blend(*property, rest, contributions) else { continue };
            if *property == Property::TimeOffset {
                if let Value::Time(t) = value {
                    time_offset = Some(t);
                }
            } else {
                props.set(*property, value);
            }
        }
        // Game code's overrides win over animation (ADR 0008's precedence).
        if let Some(set) =
            frame.place.handle.and_then(|h| self.world.get(h)).and_then(|i| i.overrides.get(&id))
        {
            for (&property, &value) in set {
                props.set(property, value);
            }
        }
        let here = Inherited {
            transform: parent.transform * local_matrix(&props.transform),
            opacity: parent.opacity * props.opacity,
            color: compose(&props.color, &parent.color),
        };
        if frame.depth == 0 {
            self.nodes.insert(id, scene::NodeState { props, world: here.transform });
        }
        if !props.visible {
            return;
        }
        let emit = |this: &mut Self, content| {
            this.items.push(DrawItem {
                instance: frame.place.handle,
                top: frame.place.top.unwrap_or(id),
                node: id,
                transform: here.transform,
                opacity: here.opacity,
                color: here.color,
                blend: props.blend,
                content,
            });
        };
        match &node.kind {
            NodeKind::Group => {}
            NodeKind::Shape(shape) => emit(self, DrawContent::Shape(shape)),
            NodeKind::Flipbook(drawings) => {
                if let Some(d) = drawings.get((props.drawing as usize).min(drawings.len().saturating_sub(1)))
                {
                    emit(self, DrawContent::Shape(&d.shape));
                }
            }
            NodeKind::Bitmap(asset) => emit(self, DrawContent::Bitmap(*asset)),
            NodeKind::Text(text) => {
                // Game code's string wins over the node's own.
                let set = frame.place.handle.and_then(|h| self.world.text_override(h, id));
                let string = set.map_or(Cow::Borrowed(text.text.as_str()), |s| Cow::Owned(s.to_owned()));
                emit(self, DrawContent::Text { text, string });
            }
            NodeKind::Mask => return, // Not yet supported: mask and its children are skipped.
            NodeKind::Light(light) => {
                // Its units are the node's: a scaled light reaches further.
                let m = here.transform.matrix2;
                let scale = (m.determinant().abs()).sqrt();
                let tint =
                    |c: f32, i: usize| (c * here.color.multiply[i] + here.color.add[i]).clamp(0.0, 1.0);
                let c = light.color;
                self.lights.push(scene::LightItem {
                    instance: frame.place.handle,
                    top: frame.place.top.unwrap_or(id),
                    node: id,
                    position: here.transform.translation,
                    height: light.height * scale,
                    radius: light.radius * scale,
                    color: crate::geom::Color { r: tint(c.r, 0), g: tint(c.g, 1), b: tint(c.b, 2), a: 1.0 },
                    intensity: light.intensity * here.opacity,
                });
            }
            NodeKind::Instance(instance) => {
                if let Some(child) = self.project.compositions.get(&instance.comp) {
                    // The live instance bound to this node, if it plays this composition.
                    let handle = frame
                        .place
                        .handle
                        .and_then(|h| self.world.child(h, id))
                        .filter(|&h| self.world.get(h).is_some_and(|i| i.comp == instance.comp));
                    let top = frame.place.top.or(Some(id));
                    let inherited = frame.place.reading;
                    let (inputs, reading) = match instance.time {
                        TimeMode::Free { animation } => {
                            self.free_layers(child, handle, animation.or(child.default_animation), inherited)
                        }
                        TimeMode::Synced { animation, offset, repeat } => (
                            child
                                .animations
                                .get(&animation)
                                .map(|anim| LayerInput {
                                    anim,
                                    clock: frame.dominant_local + time_offset.unwrap_or(offset),
                                    repeat,
                                    weight: 1.0,
                                })
                                .into_iter()
                                .collect(),
                            handle.and_then(|h| self.world.get(h)).map_or(inherited, |i| i.time),
                        ),
                    };
                    let place = Place { handle, top, reading };
                    self.composition(child, inputs, place, &here, frame.depth + 1);
                }
            }
        }
        for &child in &node.children {
            self.node(frame, child, &here);
        }
    }
}

/// `T(position) · R(rotation) · Skew(x, y) · S(scale) · T(-pivot)`, where
/// the skew matrix is `[[1, tan x], [tan y, 1]]`. Angles are degrees;
/// positive rotation is clockwise on screen (y is down).
pub fn local_matrix(t: &Transform) -> Affine2 {
    let (tx, ty) = (t.skew.x.to_radians().tan(), t.skew.y.to_radians().tan());
    let skew = Mat2::from_cols(Vec2::new(1.0, ty), Vec2::new(tx, 1.0));
    Affine2::from_translation(t.position)
        * Affine2::from_angle(t.rotation.to_radians())
        * Affine2::from_mat2(skew)
        * Affine2::from_scale(t.scale)
        * Affine2::from_translation(-t.pivot)
}

/// Applies `child` first, then `parent`: `(c·mc + ac)·mp + ap`.
pub fn compose(child: &ColorTransform, parent: &ColorTransform) -> ColorTransform {
    ColorTransform {
        multiply: std::array::from_fn(|i| child.multiply[i] * parent.multiply[i]),
        add: std::array::from_fn(|i| child.add[i] * parent.multiply[i] + parent.add[i]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::EasePreset;
    use crate::node::Node;
    use crate::sample::{self, ids::*};
    use crate::test_util::run_until;

    const EPS: f32 = 1e-3;

    fn s(n: i64, d: i64) -> Time {
        Time::from_ratio(n, d)
    }

    fn close(a: Vec2, b: Vec2) -> bool {
        (a - b).length() < EPS
    }

    /// World position of an item's local origin.
    fn origin(item: &DrawItem) -> Vec2 {
        item.transform.transform_point2(Vec2::ZERO)
    }

    fn item<'a, 'p>(scene: &'a Scene<'p>, top: NodeId, node: NodeId) -> &'a DrawItem<'p> {
        scene.items.iter().find(|i| i.top == top && i.node == node).expect("item not in scene")
    }

    /// The sample's world, and the live free ball in it.
    fn world_and_free_ball(p: &Project) -> (World, Handle) {
        let world = World::load(p, p.home());
        let ball = world.child(world.root().unwrap(), FREE_BALL).unwrap();
        (world, ball)
    }

    #[test]
    fn rotation_is_around_the_pivot() {
        let t = Transform {
            position: Vec2::new(100.0, 100.0),
            rotation: 90.0,
            pivot: Vec2::new(10.0, 0.0),
            ..Transform::default()
        };
        let m = local_matrix(&t);
        assert!(
            close(m.transform_point2(Vec2::new(10.0, 0.0)), Vec2::new(100.0, 100.0)),
            "pivot lands on position"
        );
        // 90° clockwise with y down: +x maps to +y.
        assert!(close(m.transform_point2(Vec2::new(20.0, 0.0)), Vec2::new(100.0, 110.0)));
    }

    #[test]
    fn scale_and_skew_follow_the_documented_matrix() {
        let t = Transform { scale: Vec2::new(2.0, 3.0), skew: Vec2::new(45.0, 0.0), ..Transform::default() };
        let m = local_matrix(&t);
        // Scale first: (1, 1) → (2, 3); then skew x by tan 45° · y: x = 2 + 3.
        assert!(close(m.transform_point2(Vec2::new(1.0, 1.0)), Vec2::new(5.0, 3.0)));
    }

    #[test]
    fn color_transforms_compose_child_first() {
        let child = ColorTransform { multiply: [0.5; 4], add: [0.1, 0.0, 0.0, 0.0] };
        let parent = ColorTransform { multiply: [2.0; 4], add: [0.0, 0.2, 0.0, 0.0] };
        let c = compose(&child, &parent);
        // (x·0.5 + 0.1)·2 + (0, 0.2) for x = 1 → (1.2, 1.2, …)
        assert_eq!(c.multiply[0], 1.0);
        assert!((1.0 * c.multiply[0] + c.add[0] - 1.2).abs() < EPS);
        assert!((1.0 * c.multiply[1] + c.add[1] - 1.2).abs() < EPS);
    }

    #[test]
    fn parents_compose_and_invisible_subtrees_are_skipped() {
        let mut p = sample::bounce();
        let ball = p.compositions.get_mut(&BALL).unwrap();
        let root = ball.nodes.get_mut(&BALL_ROOT).unwrap();
        root.rest.opacity = 0.5;
        root.rest.transform.position = Vec2::new(10.0, 0.0);
        let scene = evaluate(&p, &World::default(), s(1, 2));
        let body = item(&scene, FREE_BALL, BALL_BODY);
        assert!(close(origin(body), Vec2::new(410.0, 300.0)), "{:?}", origin(body));
        assert_eq!(body.opacity, 0.5);

        p.compositions.get_mut(&BALL).unwrap().nodes.get_mut(&BALL_ROOT).unwrap().rest.visible = false;
        let scene = evaluate(&p, &World::default(), s(1, 2));
        assert!(scene.items.iter().all(|i| i.node != BALL_BODY), "invisible ball subtree must be skipped");
    }

    #[test]
    fn sample_bounces_over_time() {
        let p = sample::bounce();
        let state = World::default();
        let at = |t: Time| evaluate(&p, &state, t);

        // Painter's order follows the stage's children: ground, eyes, free ball, synced ball.
        let scene = at(Time::ZERO);
        let order: Vec<_> = scene.items.iter().map(|i| (i.top, i.node)).collect();
        assert_eq!(
            order,
            vec![(GROUND, GROUND), (EYES, BLINKER_EYE), (FREE_BALL, BALL_BODY), (SYNCED_BALL, BALL_BODY)]
        );

        // Free ball: bounce keys Y from -180 (t = 0) to 0 (t = 0.5 s), on a rest y of 300.
        assert!(close(origin(item(&scene, FREE_BALL, BALL_BODY)), Vec2::new(400.0, 120.0)));
        let half = at(s(1, 2));
        assert!(close(origin(item(&half, FREE_BALL, BALL_BODY)), Vec2::new(400.0, 300.0)));

        // Synced ball at 0.5 s: stage-local 0.5 s plus the 0.25 s offset = 0.75 s into
        // bounce, halfway up (ease-out) from 0 to -180. X follows the stage's main track.
        let y = 300.0 - 180.0 * ease::ease(crate::animation::Ease::Preset(EasePreset::EaseOut), 0.5);
        let x = 120.0 + 140.0 * ease::ease(crate::animation::Ease::Preset(EasePreset::EaseInOut), 0.125);
        assert!(close(origin(item(&half, SYNCED_BALL, BALL_BODY)), Vec2::new(x, y)));
    }

    #[test]
    fn flipbook_follows_hold_keys() {
        let p = sample::bounce();
        let drawing_at = |t: Time| {
            let scene = evaluate(&p, &World::default(), t);
            let DrawContent::Shape(shape) = item(&scene, EYES, BLINKER_EYE).content else { panic!() };
            let NodeKind::Flipbook(drawings) = &p.compositions[&BLINKER].nodes[&BLINKER_EYE].kind else {
                panic!()
            };
            drawings.iter().position(|d| std::ptr::eq(&d.shape, shape)).unwrap()
        };
        assert_eq!(drawing_at(Time::ZERO), 0);
        assert_eq!(drawing_at(s(155, 100)), 1);
        assert_eq!(drawing_at(s(16, 10)), 2);
        assert_eq!(drawing_at(s(17, 10)), 1);
        assert_eq!(drawing_at(s(19, 10)), 0);
    }

    #[test]
    fn mixers_shift_free_instances() {
        let p = sample::bounce();
        let (mut state, ball) = world_and_free_ball(&p);
        run_until(&mut state, s(1, 4));
        state.play(ball, BALL_BOUNCE);
        run_until(&mut state, s(3, 4));
        let scene = evaluate(&p, &state, s(3, 4));
        assert!(close(origin(item(&scene, FREE_BALL, BALL_BODY)), Vec2::new(400.0, 300.0)));
        // The synced ball ignores mixers: it follows its parent.
        let synced = evaluate(&p, &World::default(), s(3, 4));
        assert_eq!(
            drawn_item(item(&scene, SYNCED_BALL, BALL_BODY)),
            drawn_item(item(&synced, SYNCED_BALL, BALL_BODY))
        );
    }

    /// An item without the live instance it was drawn in: what it looks like.
    fn drawn_item<'p>(item: &DrawItem<'p>) -> DrawItem<'p> {
        DrawItem { instance: None, ..item.clone() }
    }

    fn drawn<'p>(scene: &Scene<'p>) -> Scene<'p> {
        Scene {
            items: scene.items.iter().map(drawn_item).collect(),
            nodes: scene.nodes.clone(),
            lighting: scene.lighting,
            lights: scene.lights.iter().map(|l| scene::LightItem { instance: None, ..*l }).collect(),
        }
    }

    #[test]
    fn empty_root_only_and_loaded_worlds_draw_alike() {
        let p = sample::bounce();
        let mut loaded = World::load(&p, p.home());
        for t in [Time::ZERO, s(7, 24), s(11, 10), s(3, 1)] {
            let want = evaluate(&p, &World::default(), t);
            run_until(&mut loaded, t);
            // Live instances play on their own time, not on `now`.
            assert_eq!(drawn(&evaluate(&p, &loaded, Time::from_secs(99))), want, "{t:?}");
            let root_only = World::with_root(STAGE, None, t);
            assert_eq!(drawn(&evaluate(&p, &root_only, Time::from_secs(99))), want, "{t:?}");
        }
        // The loaded world names the instances each item was drawn in.
        let scene = evaluate(&p, &World::load(&p, p.home()), Time::ZERO);
        let root = loaded.root().unwrap();
        for item in &scene.items {
            let want = if item.top == item.node { root } else { loaded.child(root, item.top).unwrap() };
            assert_eq!(item.instance, Some(want), "{:?}", item.node);
        }
    }

    #[test]
    fn a_world_of_another_composition_plays_defaults() {
        let p = sample::bounce();
        let (mut world, ball) = world_and_free_ball(&p);
        world.play(world.root().unwrap(), crate::id::AnimId::from_raw(1));
        world.play(ball, BALL_SQUASH);
        // Showing the ball composition: the world's root is the stage, so it doesn't apply.
        assert_eq!(
            evaluate_from(&p, &world, BALL, s(1, 2)),
            evaluate_from(&p, &World::default(), BALL, s(1, 2))
        );
    }

    #[test]
    fn instances_added_after_loading_play_their_defaults() {
        let mut p = sample::bounce();
        let (mut world, ball) = world_and_free_ball(&p);
        world.play(ball, BALL_SQUASH);
        let extra = NodeId::from_raw(0x5747_1999);
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        let free = stage.nodes[&FREE_BALL].clone();
        stage.nodes.insert(extra, free);
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(extra);

        let at = s(1, 10);
        run_until(&mut world, at);
        let scene = evaluate(&p, &world, at);
        let added = item(&scene, extra, BALL_BODY);
        assert_eq!(added.instance, None, "nothing bound to it");
        let unbound = evaluate(&p, &World::default(), at);
        assert_eq!(drawn_item(added), drawn_item(item(&unbound, extra, BALL_BODY)));
        assert_ne!(
            item(&scene, FREE_BALL, BALL_BODY).transform,
            added.transform,
            "the bound one plays squash"
        );
    }

    #[test]
    fn instances_draw_at_their_own_time() {
        let p = crate::test_util::clocked_sample();
        let mut world = World::load(&p, p.home());
        run_until(&mut world, s(2, 1));
        let scene = evaluate(&p, &world, s(2, 1));
        // The free ball is on `plants`: a quarter of real time.
        let quarter = evaluate(&p, &World::default(), s(1, 2));
        assert_eq!(
            drawn_item(item(&scene, FREE_BALL, BALL_BODY)),
            drawn_item(item(&quarter, FREE_BALL, BALL_BODY))
        );
        let real = evaluate(&p, &World::default(), s(2, 1));
        assert_ne!(
            drawn_item(item(&scene, FREE_BALL, BALL_BODY)),
            drawn_item(item(&real, FREE_BALL, BALL_BODY))
        );
        for (top, node) in [(GROUND, GROUND), (SYNCED_BALL, BALL_BODY), (EYES, BLINKER_EYE)] {
            assert_eq!(drawn_item(item(&scene, top, node)), drawn_item(item(&real, top, node)), "{top:?}");
        }
    }

    #[test]
    fn unbound_free_children_play_on_their_parents_reading() {
        // A root at 1 s with nothing under it bound: the free ball reads 1 s
        // too, whatever `now` says.
        let p = sample::bounce();
        let scene = evaluate(&p, &World::with_root(STAGE, None, s(1, 1)), s(5, 1));
        let want = evaluate(&p, &World::default(), s(1, 1));
        assert_eq!(drawn(&scene), want);
    }

    #[test]
    fn overrides_beat_animation_and_rest() {
        let p = sample::bounce();
        let (mut world, ball) = world_and_free_ball(&p);
        let root = world.root().unwrap();
        run_until(&mut world, s(1, 4));
        let animated = origin(item(&evaluate(&p, &world, Time::ZERO), FREE_BALL, BALL_BODY));

        // The bounce keys the body's Y; an override replaces it, X stays animated (rest 0).
        assert!(world.set_node(&p, ball, BALL_BODY, Property::Y, Value::Number(-50.0)));
        // And the ball's placement moves, over its rest value.
        assert!(world.set(&p, ball, Property::X, Value::Number(100.0)));
        let scene = evaluate(&p, &world, Time::ZERO);
        assert!(close(origin(item(&scene, FREE_BALL, BALL_BODY)), Vec2::new(100.0, 250.0)));
        let synced = origin(item(&scene, SYNCED_BALL, BALL_BODY));
        assert!(synced.x != 100.0, "other instances of the ball are untouched");
        assert!(scene.nodes[&FREE_BALL].props.transform.position.x == 100.0, "node states see it");

        // Cleared, the animation shows again.
        world.clear_node(ball, BALL_BODY, Property::Y);
        world.clear(ball, Property::X);
        assert!(world.get(root).unwrap().overrides.is_empty());
        assert!(close(origin(item(&evaluate(&p, &world, Time::ZERO), FREE_BALL, BALL_BODY)), animated));
    }

    #[test]
    fn a_hidden_override_skips_the_subtree() {
        let p = sample::bounce();
        let (mut world, ball) = world_and_free_ball(&p);
        world.set(&p, ball, Property::Visible, Value::Bool(false));
        let scene = evaluate(&p, &world, Time::ZERO);
        assert!(!scene.items.iter().any(|i| i.top == FREE_BALL));
    }

    #[test]
    fn the_camera_moves_everything_drawn_and_every_light() {
        let p = sample::lit();
        let mut world = World::start(&p);
        let still = evaluate(&p, &world, Time::ZERO);
        assert!(!still.lights.is_empty(), "the lit sample has lights");
        world.set_camera(Vec2::new(10.0, -4.0));
        let moved = evaluate(&p, &world, Time::ZERO);
        assert_eq!(moved.items.len(), still.items.len());
        for (a, b) in still.items.iter().zip(&moved.items) {
            assert!(close(b.transform.translation, a.transform.translation - Vec2::new(10.0, -4.0)));
            assert_eq!(b.transform.matrix2, a.transform.matrix2);
        }
        for (a, b) in still.lights.iter().zip(&moved.lights) {
            assert!(close(b.position, a.position - Vec2::new(10.0, -4.0)));
            assert_eq!((b.radius, b.height), (a.radius, a.height), "moving doesn't scale it");
        }
    }

    #[test]
    fn deterministic() {
        let p = sample::bounce();
        let state = World::default();
        for t in [Time::ZERO, s(7, 24), s(3, 1), s(-1, 2)] {
            assert_eq!(evaluate(&p, &state, t), evaluate(&p, &state, t));
        }
    }

    #[test]
    fn evaluate_from_any_composition() {
        let p = sample::bounce();
        let scene = evaluate_from(&p, &World::default(), BALL, Time::ZERO);
        assert_eq!(scene.items.len(), 1);
        assert!(close(origin(&scene.items[0]), Vec2::new(0.0, -180.0)));
        assert!(evaluate_from(&p, &World::default(), CompId::from_raw(1), Time::ZERO).items.is_empty());
    }

    #[test]
    fn lights_ride_their_nodes_and_take_their_opacity_and_tint() {
        const LAMP: NodeId = NodeId::from_raw(0xba11_1100);
        let mut p = sample::bounce();
        let ball = p.compositions.get_mut(&BALL).unwrap();
        let light = crate::Light::new(crate::Color::WHITE, 4.0, 30.0, 12.0);
        ball.nodes.insert(LAMP, Node::new("lamp", NodeKind::Light(light)));
        ball.nodes.get_mut(&BALL_BODY).unwrap().children.push(LAMP);
        let root = ball.nodes.get_mut(&BALL_ROOT).unwrap();
        root.rest.opacity = 0.5;
        root.rest.color.multiply = [1.0, 0.5, 0.25, 1.0];

        let scene = evaluate(&p, &World::default(), s(1, 2));
        assert_eq!(scene.lights.len(), 2, "one in each ball");
        for top in [FREE_BALL, SYNCED_BALL] {
            let lamp = scene.lights.iter().find(|l| l.top == top).unwrap();
            let body = item(&scene, top, BALL_BODY);
            assert_eq!(lamp.node, LAMP);
            assert!(close(lamp.position, origin(body)), "at its node's origin");
            let scale = body.transform.matrix2.determinant().abs().sqrt();
            assert!((lamp.radius - 30.0 * scale).abs() < EPS, "scaled with its node");
            assert!((lamp.height - 12.0 * scale).abs() < EPS);
            assert_eq!(lamp.intensity, 2.0, "dimmed by opacity");
            assert_eq!((lamp.color.r, lamp.color.g, lamp.color.b), (1.0, 0.5, 0.25), "tinted");
        }
        // No draw items: a light isn't drawn or picked.
        assert!(scene.items.iter().all(|i| i.node != LAMP));

        p.compositions.get_mut(&BALL).unwrap().nodes.get_mut(&BALL_ROOT).unwrap().rest.visible = false;
        assert!(evaluate(&p, &World::default(), s(1, 2)).lights.is_empty(), "hidden with its subtree");
    }

    #[test]
    fn masks_are_skipped_for_now() {
        let mut p = sample::bounce();
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        stage
            .nodes
            .insert(NodeId::from_raw(1), Node::new("mask", NodeKind::Mask).with_children(vec![GROUND]));
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.retain(|&n| n != GROUND);
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.insert(0, NodeId::from_raw(1));
        let scene = evaluate(&p, &World::default(), Time::ZERO);
        assert!(scene.items.iter().all(|i| i.node != GROUND));
    }

    /// Samples one track of `anim` directly, for hand-computed expectations.
    fn raw(
        p: &Project,
        comp: CompId,
        anim: crate::id::AnimId,
        node: NodeId,
        prop: Property,
        local: Time,
    ) -> f32 {
        let a = &p.compositions[&comp].animations[&anim];
        match track::sample_track(a.track(node, prop).unwrap(), clock::local_time(a, local, Repeat::Natural))
        {
            Some(Value::Number(v)) => v,
            other => panic!("{other:?}"),
        }
    }

    fn body_y_and_scale_x(scene: &Scene) -> (f32, f32) {
        let body = item(scene, FREE_BALL, BALL_BODY);
        let origin = body.transform.transform_point2(Vec2::ZERO);
        let x_axis = body.transform.transform_vector2(Vec2::X);
        (origin.y, x_axis.length())
    }

    #[test]
    fn explicit_full_weight_layer_matches_the_implicit_default() {
        let p = sample::bounce();
        let (mut state, ball) = world_and_free_ball(&p);
        state.play(ball, BALL_BOUNCE);
        for t in [Time::ZERO, s(1, 3), s(5, 4)] {
            run_until(&mut state, t);
            assert_eq!(drawn(&evaluate(&p, &state, t)), drawn(&evaluate(&p, &World::default(), t)));
        }
    }

    #[test]
    fn crossfade_blends_each_animation_at_its_own_time() {
        let p = sample::bounce();
        let (mut state, ball) = world_and_free_ball(&p);
        let (start, dur) = (s(1, 1), s(1, 5));
        run_until(&mut state, start);
        state.crossfade(&p, ball, BALL_SQUASH, dur);

        // Midpoint: bounce (started at 0) is 1.1 s in, squash (started at 1 s) is 0.1 s in,
        // each at weight 0.5. Bounce doesn't key ScaleX, so its half falls back to rest (1).
        let mid = start + s(1, 10);
        let bounce_y = raw(&p, BALL, BALL_BOUNCE, BALL_BODY, Property::Y, mid);
        let squash_sx = raw(&p, BALL, BALL_SQUASH, BALL_BODY, Property::ScaleX, mid - start);
        let mut at_mid = state.clone();
        run_until(&mut at_mid, mid);
        let (y, sx) = body_y_and_scale_x(&evaluate(&p, &at_mid, mid));
        // Squash doesn't key Y either: its half of Y falls back to rest (0).
        assert!((y - (300.0 + 0.5 * bounce_y)).abs() < EPS, "y {y}");
        assert!((sx - (0.5 * 1.0 + 0.5 * squash_sx)).abs() < EPS, "scale x {sx}");

        // After the fade, it's squash alone (and squash holds its end once finished).
        let after = start + s(1, 2);
        run_until(&mut state, after);
        let (y, sx) = body_y_and_scale_x(&evaluate(&p, &state, after));
        let alone_sx = raw(&p, BALL, BALL_SQUASH, BALL_BODY, Property::ScaleX, after - start);
        assert!((y - 300.0).abs() < EPS && (sx - alone_sx).abs() < EPS, "y {y}, sx {sx}");

        // The synced ball follows its parent, not the free ball's mixer.
        let plain = evaluate(&p, &World::default(), mid);
        assert_eq!(
            drawn_item(item(&evaluate(&p, &at_mid, mid), SYNCED_BALL, BALL_BODY)),
            drawn_item(item(&plain, SYNCED_BALL, BALL_BODY))
        );
        assert_eq!(evaluate(&p, &at_mid, mid), evaluate(&p, &at_mid, mid));
    }

    #[test]
    fn synced_children_follow_the_dominant_layer() {
        let mut p = sample::bounce();
        // Give the stage a second, 1 s animation, and crossfade the root to it.
        let second = crate::id::AnimId::from_raw(0x5747_2001);
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        stage
            .animations
            .insert(second, Animation::new("second", Time::from_secs(1), crate::animation::LoopMode::Loop));
        let mut state = World::load(&p, p.home());
        run_until(&mut state, s(1, 1));
        state.crossfade(&p, state.root().unwrap(), second, s(1, 5));

        let mut eyes_drawing = |t: Time| {
            run_until(&mut state, t);
            let scene = evaluate(&p, &state, t);
            let DrawContent::Shape(shape) = item(&scene, EYES, BLINKER_EYE).content else { panic!() };
            let NodeKind::Flipbook(d) = &p.compositions[&BLINKER].nodes[&BLINKER_EYE].kind else { panic!() };
            d.iter().position(|d| std::ptr::eq(&d.shape, shape)).unwrap()
        };
        // At 1.05 s "main" still dominates (local 1.05 s → drawing 0)...
        assert_eq!(eyes_drawing(s(105, 100)), 0);
        // ...at 1.55 s "second" dominates: it started at 1 s, so the blinker sees 0.55 s → drawing 0,
        // whereas following "main" would have shown drawing 1.
        assert_eq!(eyes_drawing(s(155, 100)), 0);
        assert_eq!(evaluate(&p, &World::default(), s(155, 100)).items.len(), 4);
    }

    #[test]
    fn node_states_cover_the_compositions_own_nodes() {
        let project = sample::bounce();
        let scene = evaluate(&project, &World::default(), Time::from_secs(2));
        let stage = &project.compositions[&STAGE];
        // Every node of the stage composition, groups included; none from
        // inside the instances.
        assert_eq!(
            scene.nodes.keys().copied().collect::<Vec<_>>(),
            stage.nodes.keys().copied().collect::<Vec<_>>()
        );
        assert!(!scene.nodes.contains_key(&BALL_BODY));
        // The synced ball's X is keyed 120 → 260 over 4 s, eased in and out:
        // half-way at 2 s.
        let synced = scene.nodes[&SYNCED_BALL];
        assert!((synced.props.transform.position.x - 190.0).abs() < 1e-3, "{:?}", synced.props);
        // World = parent world × local.
        let root = scene.nodes[&STAGE_ROOT].world;
        assert_eq!(synced.world, root * local_matrix(&synced.props.transform));
    }

    #[test]
    fn node_states_compose_through_groups() {
        let mut project = sample::bounce();
        let comp = project.compositions.get_mut(&STAGE).unwrap();
        comp.nodes.get_mut(&STAGE_ROOT).unwrap().rest.transform.scale = Vec2::splat(2.0);
        let scene = evaluate(&project, &World::default(), Time::ZERO);
        let ground = scene.nodes[&GROUND];
        assert_eq!(ground.world.matrix2, Mat2::from_diagonal(Vec2::splat(2.0)), "scaled by its group");
        assert_eq!(ground.props, project.compositions[&STAGE].nodes[&GROUND].rest, "its own props unscaled");
    }
}
