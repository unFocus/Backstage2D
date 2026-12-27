//! Make Composition (EP-31): the selection becomes a composition.

use super::{ArrangeError, Cost, Regrouped, group_nodes, tops, unlocked};
use crate::command::Command;
use crate::compositions::new_composition;
use crate::edit::{At, new_name};
use backstage_core::animation::{Animation, Property, Track, Value};
use backstage_core::eval::track::sample_track;
use backstage_core::geom::Transform;
use backstage_core::id::{AnimId, CompId, NodeId};
use backstage_core::node::{Instance, Node, NodeFlags, NodeKind, Props, TimeMode};
use backstage_core::project::Project;
use backstage_core::time::Time;
use std::collections::HashSet;

/// New IDs for [`make_composition`].
#[derive(Debug, Clone, Copy)]
pub struct MadeIds {
    pub comp: CompId,
    pub root: NodeId,
    pub animation: AnimId,
    /// The instance that takes the nodes' place.
    pub instance: NodeId,
}

/// Moves `nodes`, except locked ones, into a new composition, with an
/// instance of it where the topmost of them is, as [`group_nodes`] puts a
/// group: at the same cost, and with nothing moving on the stage. The new
/// composition's origin is the middle of them.
///
/// Their keys go with them, in an animation as long as the one they were in,
/// which the instance plays in step with its parent. An instance plays one
/// animation, whatever its parent plays, so that takes a parent with no
/// other: nodes that use its timing are refused if it has several. If the
/// one it has isn't the default, so are nodes it doesn't start at rest.
pub fn make_composition(
    project: &Project,
    comp: CompId,
    at: &At,
    nodes: &[NodeId],
    ids: MadeIds,
) -> Result<Regrouped, ArrangeError> {
    let c = project.compositions.get(&comp).ok_or(ArrangeError::Nothing)?;
    let picked: HashSet<NodeId> = unlocked(c, nodes)?.into_iter().collect();
    // Grouped, they have the places, looks, and keys they need, and what's
    // left is to take the group's contents out.
    let grouped = group_nodes(project, comp, at, nodes, ids.instance)?;
    let mut after = project.clone();
    grouped.command.apply(&mut after).map_err(|_| ArrangeError::Gone)?;
    let after = &after.compositions[&comp];
    let group = &after.nodes[&ids.instance];
    let origin = group.rest.transform.position;

    let mut made = new_composition(project, ids.comp, ids.root);
    let mut stack = group.children.clone();
    while let Some(id) = stack.pop() {
        let node = after.nodes[&id].clone();
        stack.extend(&node.children);
        made.nodes.insert(id, node);
    }
    for id in &group.children {
        made.nodes.get_mut(id).expect("it was just added").rest.transform.position -= origin;
    }
    made.nodes.get_mut(&ids.root).expect("it has a root").children = group.children.clone();

    let keyed = after.animations.values().any(|a| a.tracks.iter().any(|t| made.nodes.contains_key(&t.node)));
    let synced = made
        .nodes
        .values()
        .any(|n| matches!(&n.kind, NodeKind::Instance(i) if matches!(i.time, TimeMode::Synced { .. })));
    let mut time = TimeMode::Free { animation: None };
    if keyed || synced {
        let mut animations = after.animations.values();
        match (animations.next(), animations.next()) {
            // Synced instances of a composition with no animations stand still.
            (None, _) => {}
            (Some(_), Some(_)) => return Err(ArrangeError::SeveralAnimations),
            (Some(a), None) => {
                // While its parent plays nothing, the instance still shows
                // the start of its animation.
                let jumps = |t: &Track| {
                    let rest = at_rest(&after.nodes[&t.node], t.property);
                    made.nodes.contains_key(&t.node)
                        && sample_track(t, Time::ZERO).is_some_and(|start| start != rest)
                };
                if after.default_animation.is_none() && a.tracks.iter().any(jumps) {
                    return Err(ArrangeError::NotDefault);
                }
                let mut animation = Animation { tracks: vec![], markers: vec![], ..a.clone() };
                for track in a.tracks.iter().filter(|t| made.nodes.contains_key(&t.node)) {
                    let mut track = track.clone();
                    let by = match track.property {
                        Property::X if group.children.contains(&track.node) => origin.x,
                        Property::Y if group.children.contains(&track.node) => origin.y,
                        _ => 0.0,
                    };
                    for key in &mut track.keys {
                        if let Value::Number(v) = &mut key.value {
                            *v -= by;
                        }
                    }
                    animation.tracks.push(track);
                }
                made.animations.insert(ids.animation, animation);
                made.default_animation = Some(ids.animation);
                time = TimeMode::Synced {
                    animation: ids.animation,
                    offset: Default::default(),
                    repeat: Default::default(),
                };
            }
        }
    }

    let (&parent, index) = after
        .nodes
        .iter()
        .find_map(|(id, n)| Some((id, n.children.iter().position(|&n| n == ids.instance)?)))
        .expect("the group is in one");
    let transform = Transform { position: origin, ..Transform::default() };
    let mut instance =
        Node::new(new_name(after, &made.name), NodeKind::Instance(Instance::new(ids.comp, time)))
            .with_rest(Props { transform, ..Props::default() });
    // The editor's stage goes by the flags of the composition it shows, not
    // of those inside: what all the nodes have, their instance has instead.
    let all = |has: fn(&NodeFlags) -> bool| group.children.iter().all(|id| has(&made.nodes[id].editor));
    let (hidden, outline) = (all(|f| f.hidden), all(|f| f.outline));
    (instance.editor.hidden, instance.editor.outline) = (hidden, outline);
    for id in &group.children {
        let flags = &mut made.nodes.get_mut(id).expect("it was just added").editor;
        (flags.hidden, flags.outline) = (flags.hidden && !hidden, flags.outline && !outline);
    }
    let shows = |f: &NodeFlags| !hidden && (f.hidden || f.outline && !outline);
    let mut cost = grouped.cost;
    if made.nodes.values().any(|n| shows(&n.editor)) {
        cost = cost.max(Some(Cost::Look));
    }
    let mut commands: Vec<Command> = tops(c, |id| picked.contains(&id))
        .into_iter()
        .map(|place| Command::RemoveNode { comp, node: place.id })
        .collect();
    commands.push(Command::AddComposition(Box::new(made)));
    commands.push(Command::AddNode { comp, parent, index, id: ids.instance, node: Box::new(instance) });
    Ok(Regrouped { command: Command::Batch(commands), nodes: vec![ids.instance], cost })
}

/// `property` of `node` when nothing keys it.
fn at_rest(node: &Node, property: Property) -> Value {
    match (&node.kind, property) {
        (
            NodeKind::Instance(Instance { time: TimeMode::Synced { offset, .. }, .. }),
            Property::TimeOffset,
        ) => Value::Time(*offset),
        _ => node.rest.get(property),
    }
}

#[cfg(test)]
mod tests {
    use super::super::group::tests::{add_track, assert_looks_the_same};
    use super::super::tests::*;
    use super::*;
    use backstage_core::animation::LoopMode;
    use backstage_core::editor;
    use backstage_core::eval::evaluate_from;
    use backstage_core::geom::Vec2;
    use backstage_core::sample::{self, ids::*};

    const IDS: MadeIds = MadeIds {
        comp: CompId::from_raw(0xee01),
        root: NodeId::from_raw(0xee02),
        animation: AnimId::from_raw(0xee03),
        instance: NodeId::from_raw(0xee04),
    };

    fn made(p: &Project, at: &At, nodes: &[NodeId]) -> Project {
        applied(p, &make_composition(p, STAGE, at, nodes, IDS).unwrap().command)
    }

    #[test]
    fn the_selection_becomes_a_composition_that_looks_and_moves_the_same() {
        let p = sample::bounce();
        let edited = made(&p, &at(1), &[SYNCED_BALL, FREE_BALL]);
        assert_eq!(children(&edited, STAGE_ROOT), [GROUND, EYES, IDS.instance]);
        let comp = &edited.compositions[&IDS.comp];
        assert_eq!(comp.nodes[&IDS.root].children, [FREE_BALL, SYNCED_BALL]);
        let instance = node(&edited, STAGE, IDS.instance);
        assert_eq!((comp.name.as_str(), instance.name.as_str()), ("Composition", "Composition"));

        // Its keys came along, in an animation like the one they were in.
        let stage = &p.compositions[&STAGE].animations[&STAGE_MAIN];
        let animation = &comp.animations[&IDS.animation];
        assert_eq!((&animation.name, animation.duration), (&stage.name, stage.duration));
        assert_eq!(animation.looping, stage.looping);
        assert!(animation.track(SYNCED_BALL, Property::X).is_some());
        assert_eq!(track(&edited, SYNCED_BALL, Property::X), None);
        for half in 0..12 {
            assert_looks_the_same(&p, &edited, &At { anim: None, clock: Time::from_ratio(half, 2) });
        }
        // Also there and back, in held poses.
        let mut p = p;
        let c = p.compositions.get_mut(&STAGE).unwrap();
        let main = c.animations.get_mut(&STAGE_MAIN).unwrap();
        (main.looping, main.step) = (LoopMode::PingPong, Some(Time::from_ratio(1, 8)));
        let edited = made(&p, &at(1), &[SYNCED_BALL, FREE_BALL]);
        for i in 0..60 {
            assert_looks_the_same(&p, &edited, &At { anim: None, clock: Time::from_ratio(i, 5) });
        }
    }

    #[test]
    fn a_made_compositions_origin_is_the_middle_of_its_art() {
        let mut p = sample::bounce();
        let c = p.compositions.get_mut(&STAGE).unwrap();
        c.nodes.get_mut(&GROUND).unwrap().rest = Props::at(40.0, 30.0);
        let edited = made(&p, &at(0), &[GROUND]);
        let origin = node(&edited, STAGE, IDS.instance).rest.transform.position;
        assert_ne!(origin, Vec2::ZERO);
        let ground = node(&edited, IDS.comp, GROUND).rest.transform.position;
        assert_eq!(ground + origin, Vec2::new(40.0, 30.0));
        let comp = &edited.compositions[&IDS.comp];
        assert!(comp.animations.is_empty() && comp.default_animation.is_none(), "nothing keys it");
        let NodeKind::Instance(i) = &node(&edited, STAGE, IDS.instance).kind else { panic!() };
        assert_eq!(i.time, TimeMode::Free { animation: None });
        assert_looks_the_same(&p, &edited, &at(0));
        // Its origin again: the middle's at zero.
        let again = MadeIds {
            comp: CompId::from_raw(0xee11),
            root: NodeId::from_raw(0xee12),
            instance: NodeId::from_raw(0xee14),
            ..IDS
        };
        let twice = make_composition(&edited, IDS.comp, &at(0), &[GROUND], again).unwrap();
        let twice = applied(&edited, &twice.command);
        assert_eq!(node(&twice, IDS.comp, again.instance).rest.transform.position, Vec2::ZERO);
        assert_eq!(twice.compositions[&again.comp].name, "Composition 2");
    }

    #[test]
    fn nodes_from_a_turned_group_keep_their_places() {
        let p = grouped();
        for picked in [[FREE_BALL, EYES], [FREE_BALL, GROUP], [EYES, SYNCED_BALL]] {
            let edited = made(&p, &at(1), &picked);
            assert_looks_the_same(&p, &edited, &at(1));
        }
    }

    #[test]
    fn a_second_animation_only_matters_to_what_uses_its_timing() {
        let mut p = sample::bounce();
        let c = p.compositions.get_mut(&STAGE).unwrap();
        c.animations
            .insert(AnimId::from_raw(0xee05), Animation::new("hit", Time::from_secs(4), LoopMode::Once));
        let make = |p: &Project, nodes: &[NodeId]| make_composition(p, STAGE, &at(0), nodes, IDS);
        assert_eq!(make(&p, &[SYNCED_BALL]), Err(ArrangeError::SeveralAnimations));
        applied(&p, &make(&p, &[GROUND, FREE_BALL]).unwrap().command);
        add_track(&mut p, GROUND, Property::X, [Value::Number(0.0), Value::Number(9.0)]);
        assert_eq!(make(&p, &[GROUND]), Err(ArrangeError::SeveralAnimations));
    }

    #[test]
    fn nodes_whose_keys_only_play_when_asked_dont_jump() {
        // New animations aren't the default, so by itself nothing plays.
        let mut p = sample::bounce();
        p.compositions.get_mut(&STAGE).unwrap().default_animation = None;
        let make = |p: &Project| make_composition(p, STAGE, &at(0), &[SYNCED_BALL], IDS);
        let x = node(&p, STAGE, SYNCED_BALL).rest.transform.position.x;
        // Its first key is where it rests, so there's nothing to see.
        assert_eq!(track(&p, SYNCED_BALL, Property::X).unwrap().keys[0].value, Value::Number(x));
        assert_looks_the_same(&p, &applied(&p, &make(&p).unwrap().command), &at(0));
        node_mut(&mut p, SYNCED_BALL).rest.transform.position.x += 50.0;
        assert_eq!(make(&p), Err(ArrangeError::NotDefault));
        p.compositions.get_mut(&STAGE).unwrap().default_animation = Some(STAGE_MAIN);
        assert_looks_the_same(&p, &applied(&p, &make(&p).unwrap().command), &at(0));
    }

    #[test]
    fn what_the_editor_hides_stays_hidden_or_the_status_line_says_so() {
        // What the editor's stage draws, and whether as outlines: it goes by
        // the edited composition's own nodes.
        let drawn = |p: &Project| -> Vec<(NodeId, bool)> {
            let flags = editor::effective(&p.compositions[&STAGE]);
            let scene = evaluate_from(p, &at(0).state(STAGE), STAGE, Time::ZERO);
            let shown = scene.items.iter().filter(|i| !flags[&i.top].hidden);
            shown.map(|i| (i.node, flags[&i.top].outline)).collect()
        };
        let mut p = sample::bounce();
        let make = |p: &Project| make_composition(p, STAGE, &at(0), &[GROUND, EYES], IDS).unwrap();
        for id in [GROUND, EYES] {
            node_mut(&mut p, id).editor.outline = true;
        }
        let outlined = make(&p);
        let edited = applied(&p, &outlined.command);
        assert_eq!((drawn(&edited), outlined.cost), (drawn(&p), None));
        assert!(!node(&edited, IDS.comp, GROUND).editor.outline, "its instance is, instead");

        node_mut(&mut p, GROUND).editor.hidden = true;
        let mixed = make(&p);
        assert_eq!(mixed.cost, Some(Cost::Look));
        let edited = applied(&p, &mixed.command);
        assert!(node(&edited, IDS.comp, GROUND).editor.hidden);
        assert!(!node(&edited, STAGE, IDS.instance).editor.hidden);

        node_mut(&mut p, EYES).editor.hidden = true;
        let hidden = make(&p);
        assert_eq!((drawn(&applied(&p, &hidden.command)), hidden.cost), (drawn(&p), None));
    }

    #[test]
    fn an_instance_doesnt_share_a_name_with_a_node_there() {
        let mut p = sample::bounce();
        node_mut(&mut p, GROUND).name = "Composition".into();
        let edited = made(&p, &at(0), &[EYES]);
        assert_eq!(edited.compositions[&IDS.comp].name, "Composition");
        assert_eq!(node(&edited, STAGE, IDS.instance).name, "Composition 2");
    }

    #[test]
    fn locked_nodes_stay_out_of_a_made_composition() {
        let mut p = sample::bounce();
        node_mut(&mut p, GROUND).editor.locked = true;
        let make = |nodes: &[NodeId]| make_composition(&p, STAGE, &at(0), nodes, IDS);
        assert_eq!(make(&[GROUND]), Err(ArrangeError::Locked));
        assert_eq!(make(&[]), Err(ArrangeError::Nothing));
        let edited = applied(&p, &make(&[GROUND, EYES]).unwrap().command);
        assert_eq!(children(&edited, STAGE_ROOT), [GROUND, IDS.instance, FREE_BALL, SYNCED_BALL]);
    }
}
