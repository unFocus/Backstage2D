//! What an instance plays: which of its composition's animations, and
//! whether on its own clock or in step with its parent.

use crate::command::Command;
use crate::edit::batch;
use backstage_core::Time;
use backstage_core::animation::Property;
use backstage_core::id::{AnimId, ClockId, CompId, NodeId};
use backstage_core::node::{Instance, Node, NodeKind, TimeMode};
use backstage_core::project::Project;

/// A change to what an instance plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayEdit {
    /// Play this animation, or its composition's default (`None`), which
    /// only an instance on its own clock can.
    Animation(Option<AnimId>),
    /// Follow the parent's animation (`true`), or run on its own.
    InStep(bool),
    /// Run on this clock, or on its parent's (`None`).
    Clock(Option<ClockId>),
}

/// The offset a synced instance has when no animation keys it.
pub fn rest_offset(node: &Node) -> Option<Time> {
    match &node.kind {
        NodeKind::Instance(Instance { time: TimeMode::Synced { offset, .. }, .. }) => Some(*offset),
        _ => None,
    }
}

/// Gives synced instance `node` this offset. `None` if it isn't one, or has
/// it already.
pub(crate) fn set_rest_offset(comp: CompId, id: NodeId, node: &Node, to: Time) -> Option<Command> {
    let mut kind = node.kind.clone();
    let NodeKind::Instance(Instance { time: TimeMode::Synced { offset, .. }, .. }) = &mut kind else {
        return None;
    };
    let old = std::mem::replace(offset, to);
    (old != to).then(|| Command::SetNodeKind { comp, node: id, kind: Box::new(kind) })
}

/// Changes what instance `node` of `comp` plays. Going in step it keeps the
/// animation it plays, from the parent's start; on its own again it keeps it
/// too, and loses its offset and that offset's keys. `None` if nothing would
/// change, or there's no such animation.
pub fn play_edit(project: &Project, comp: CompId, node: NodeId, edit: PlayEdit) -> Option<Command> {
    let c = project.compositions.get(&comp)?;
    let NodeKind::Instance(instance) = &c.nodes.get(&node)?.kind else { return None };
    if let PlayEdit::Clock(clock) = edit {
        if clock == instance.clock || clock.is_some_and(|id| !project.clocks.contains_key(&id)) {
            return None;
        }
        let kind = Box::new(NodeKind::Instance(Instance { clock, ..instance.clone() }));
        return Some(Command::SetNodeKind { comp, node, kind });
    }
    let shown = project.compositions.get(&instance.comp)?;
    let time = match (edit, &instance.time) {
        (PlayEdit::Animation(animation), TimeMode::Free { .. }) => TimeMode::Free { animation },
        (PlayEdit::Animation(Some(animation)), &TimeMode::Synced { offset, repeat, .. }) => {
            TimeMode::Synced { animation, offset, repeat }
        }
        (PlayEdit::InStep(true), TimeMode::Free { animation }) => TimeMode::Synced {
            animation: animation.or(shown.default_animation)?,
            offset: Time::ZERO,
            repeat: Default::default(),
        },
        (PlayEdit::InStep(false), TimeMode::Synced { animation, .. }) => {
            TimeMode::Free { animation: Some(*animation) }
        }
        _ => return None,
    };
    let named = match &time {
        TimeMode::Free { animation } => *animation,
        TimeMode::Synced { animation, .. } => Some(*animation),
    };
    if time == instance.time || named.is_some_and(|a| !shown.animations.contains_key(&a)) {
        return None;
    }
    let mut commands = Vec::new();
    if matches!(time, TimeMode::Free { .. }) {
        let property = Property::TimeOffset;
        let keyed = c.animations.iter().filter(|(_, a)| a.track(node, property).is_some());
        commands.extend(keyed.map(|(&anim, _)| Command::RemoveTrack { comp, anim, node, property }));
    }
    let kind = Box::new(NodeKind::Instance(Instance { time, ..instance.clone() }));
    commands.push(Command::SetNodeKind { comp, node, kind });
    batch(commands)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{At, set_values};
    use crate::keys::{key_here, rest_from_here};
    use backstage_core::animation::Value;
    use backstage_core::sample::{self, ids::*};

    fn done(project: &Project, command: Option<Command>) -> Project {
        let mut p = project.clone();
        let inverse = command.unwrap().apply(&mut p).unwrap();
        p.validate().unwrap();
        let mut back = p.clone();
        inverse.apply(&mut back).unwrap();
        assert_eq!(back, *project, "undone exactly");
        p
    }

    fn time(p: &Project, node: NodeId) -> TimeMode {
        let NodeKind::Instance(i) = &p.compositions[&STAGE].nodes[&node].kind else { panic!() };
        i.time.clone()
    }

    fn at(secs: i64) -> At {
        At { anim: None, clock: Time::from_secs(secs) }
    }

    #[test]
    fn an_instance_runs_on_the_clock_it_is_given() {
        let mut p = sample::bounce();
        let play = ClockId::from_raw(1);
        let on = |clock| PlayEdit::Clock(clock);
        assert_eq!(play_edit(&p, STAGE, FREE_BALL, on(Some(play))), None, "no such clock");
        p.clocks.insert(play, backstage_core::project::ClockDef::new("play"));
        let set = done(&p, play_edit(&p, STAGE, FREE_BALL, on(Some(play))));
        let NodeKind::Instance(i) = &set.compositions[&STAGE].nodes[&FREE_BALL].kind else { panic!() };
        assert_eq!((i.clock, &i.time), (Some(play), &time(&p, FREE_BALL)));
        assert_eq!(play_edit(&set, STAGE, FREE_BALL, on(Some(play))), None);
        assert_eq!(done(&set, play_edit(&set, STAGE, FREE_BALL, on(None))), p);
        // What it plays leaves its clock alone.
        let stepped = done(&set, play_edit(&set, STAGE, FREE_BALL, PlayEdit::InStep(true)));
        let NodeKind::Instance(i) = &stepped.compositions[&STAGE].nodes[&FREE_BALL].kind else { panic!() };
        assert_eq!(i.clock, Some(play));
    }

    const OFFSET: Property = Property::TimeOffset;

    #[test]
    fn an_instance_plays_the_animation_chosen_and_keeps_its_timing() {
        let p = sample::bounce();
        let play = |p: &Project, node, edit| play_edit(p, STAGE, node, edit);
        let named = PlayEdit::Animation(Some(BALL_SQUASH));
        let free = done(&p, play(&p, FREE_BALL, named));
        assert_eq!(time(&free, FREE_BALL), TimeMode::Free { animation: Some(BALL_SQUASH) });
        assert_eq!(play(&free, FREE_BALL, named), None, "it does already");
        let back = done(&free, play(&free, FREE_BALL, PlayEdit::Animation(None)));
        assert_eq!(time(&back, FREE_BALL), TimeMode::Free { animation: None });

        let TimeMode::Synced { offset, repeat, .. } = time(&p, SYNCED_BALL) else { panic!() };
        let synced = done(&p, play(&p, SYNCED_BALL, named));
        assert_eq!(time(&synced, SYNCED_BALL), TimeMode::Synced { animation: BALL_SQUASH, offset, repeat });
        assert_eq!(play(&p, SYNCED_BALL, PlayEdit::Animation(None)), None, "in step it names one");

        assert_eq!(play(&p, GROUND, named), None, "not an instance");
        assert_eq!(play(&p, EYES, named), None, "the ball's, not the eyes'");
    }

    #[test]
    fn going_in_step_keeps_the_animation_and_going_free_drops_the_offsets_keys() {
        let mut p = sample::bounce();
        p.compositions.get_mut(&BALL).unwrap().default_animation = Some(BALL_SQUASH);
        let free = p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap();
        free.kind = NodeKind::Instance(Instance::new(BALL, TimeMode::Free { animation: None }));
        let edit = |p: &Project, node, on| play_edit(p, STAGE, node, PlayEdit::InStep(on));
        let synced = done(&p, edit(&p, FREE_BALL, true));
        assert!(matches!(time(&synced, FREE_BALL), TimeMode::Synced { animation: BALL_SQUASH, .. }));
        assert_eq!(edit(&synced, FREE_BALL, true), None);

        let keyed = done(&p, key_here(&p, STAGE, &at(1), SYNCED_BALL, OFFSET, true).ok());
        let own = done(&keyed, edit(&keyed, SYNCED_BALL, false));
        assert!(matches!(time(&own, SYNCED_BALL), TimeMode::Free { animation: Some(_) }));
        assert_eq!(own.compositions[&STAGE].animations, p.compositions[&STAGE].animations);

        p.compositions.get_mut(&BALL).unwrap().default_animation = None;
        assert_eq!(edit(&p, FREE_BALL, true), None, "it plays nothing to keep");
    }

    #[test]
    fn a_time_offset_is_edited_and_keyed_like_any_property() {
        let p = sample::bounce();
        let node = |p: &Project| p.compositions[&STAGE].nodes[&SYNCED_BALL].clone();
        let offset = |p: &Project, secs| at(secs).value(&p.compositions[&STAGE], SYNCED_BALL, OFFSET);
        let was = Value::Time(rest_offset(&node(&p)).unwrap());
        assert_eq!(offset(&p, 1), Some(was));
        let two = Value::Time(Time::from_secs(2));

        // With no keys, the instance's own.
        let set = |p: &Project, v| set_values(p, STAGE, &at(1), SYNCED_BALL, &[(OFFSET, v)]);
        assert_eq!(set(&p, was), None);
        let edited = done(&p, set(&p, two));
        assert_eq!(rest_offset(&node(&edited)), Some(Time::from_secs(2)));
        assert_eq!(edited.compositions[&STAGE].nodes[&SYNCED_BALL].rest, node(&p).rest);

        // With them, the key at the playhead.
        let keyed = done(&p, key_here(&p, STAGE, &at(0), SYNCED_BALL, OFFSET, true).ok());
        assert_eq!(offset(&keyed, 1), Some(was), "keying changes nothing shown");
        let keyed = done(&keyed, set(&keyed, two));
        assert_eq!((offset(&keyed, 0), offset(&keyed, 1)), (Some(was), Some(two)));
        assert_eq!(rest_offset(&node(&keyed)), rest_offset(&node(&p)));
        let rest = done(&keyed, rest_from_here(&keyed, STAGE, &at(1), SYNCED_BALL, OFFSET).ok());
        assert_eq!(rest_offset(&node(&rest)), Some(Time::from_secs(2)));

        assert!(key_here(&p, STAGE, &at(0), FREE_BALL, OFFSET, true).is_err(), "only in step");
        assert_eq!(set_values(&p, STAGE, &at(0), FREE_BALL, &[(OFFSET, two)]), None);
    }
}
