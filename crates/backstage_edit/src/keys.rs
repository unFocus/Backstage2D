//! Edits to an animation's keys, made on the timeline and in Properties:
//! adding, moving, easing, and removing them. Keys of locked nodes stay as they are.

use crate::command::Command;
use crate::edit::{At, batch};
use crate::instances::set_rest_offset;
use backstage_core::animation::{Animation, Ease, Key, Property, Track, Value};
use backstage_core::editor;
use backstage_core::id::{AnimId, CompId, NodeId};
use backstage_core::project::{Composition, Project};
use backstage_core::time::Time;
use std::collections::BTreeSet;

/// Names a key: an animation has one at most for a property at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyAt {
    pub node: NodeId,
    pub property: Property,
    pub at: Time,
}

impl KeyAt {
    /// The key `track` has at `at`.
    pub fn of(track: &Track, at: Time) -> Self {
        Self { node: track.node, property: track.property, at }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeysError {
    /// Every one of the keys is a locked node's.
    #[error("their nodes are locked")]
    Locked,
    /// No keys, or they're that way already.
    #[error("there's nothing to change")]
    Unchanged,
}

/// How far keys at `times` can move toward `by` and stay in an animation of
/// this `duration`, all by the same amount.
pub fn limited_move(times: impl IntoIterator<Item = Time>, duration: Time, by: Time) -> Time {
    let (first, last) =
        times.into_iter().fold((duration, Time::ZERO), |(first, last), t| (first.min(t), last.max(t)));
    if first > last {
        return Time::ZERO; // No keys.
    }
    by.clamp(-first, duration - last)
}

/// Moves `keys` of animation `anim` by `by`, or as far as they fit. A key
/// they land on, of the same property, is replaced. Also gives where the
/// keys are then.
pub fn move_keys(
    project: &Project,
    comp: CompId,
    anim: AnimId,
    keys: &BTreeSet<KeyAt>,
    by: Time,
) -> Result<(Command, BTreeSet<KeyAt>), KeysError> {
    let edited = Edited::of(project, comp, anim, keys)?;
    let by = limited_move(edited.keys.iter().map(|k| k.at), edited.animation.duration, by);
    if by == Time::ZERO {
        return Err(KeysError::Unchanged);
    }
    let mut commands = Vec::new();
    for (index, track) in edited.animation.tracks.iter().enumerate() {
        let (moving, staying): (Vec<Key>, Vec<Key>) = track.keys.iter().partition(|k| edited.has(track, k));
        if moving.is_empty() {
            continue;
        }
        let mut moved: Vec<Key> = moving.into_iter().map(|k| Key { at: k.at + by, ..k }).collect();
        let kept: Vec<Key> = staying.into_iter().filter(|k| moved.iter().all(|m| m.at != k.at)).collect();
        moved.extend(kept);
        moved.sort_by_key(|k| k.at);
        // The whole track at once, in its old place: one key at a time could
        // take a track's last key, or replace one that has yet to move.
        let (node, property) = (track.node, track.property);
        commands.push(Command::RemoveTrack { comp, anim, node, property });
        commands.push(Command::InsertTrack {
            comp,
            anim,
            index,
            track: Track { node, property, keys: moved },
        });
    }
    let moved = edited.keys.iter().map(|k| KeyAt { at: k.at + by, ..*k }).collect();
    Ok((batch(commands).ok_or(KeysError::Unchanged)?, moved))
}

/// Removes `keys`. A property left with none has its rest value again.
pub fn remove_keys(
    project: &Project,
    comp: CompId,
    anim: AnimId,
    keys: &BTreeSet<KeyAt>,
) -> Result<Command, KeysError> {
    let edited = Edited::of(project, comp, anim, keys)?;
    let mut commands = Vec::new();
    for track in &edited.animation.tracks {
        let (node, property) = (track.node, track.property);
        if track.keys.iter().all(|k| edited.has(track, k)) {
            commands.push(Command::RemoveTrack { comp, anim, node, property });
        } else {
            commands.extend(track.keys.iter().filter(|k| edited.has(track, k)).map(|k| Command::RemoveKey {
                comp,
                anim,
                node,
                property,
                at: k.at,
            }));
        }
    }
    batch(commands).ok_or(KeysError::Unchanged)
}

/// Gives `keys` this ease, from each to the next. Those of properties that
/// can only jump (visibility, a drawing) are left alone.
pub fn ease_keys(
    project: &Project,
    comp: CompId,
    anim: AnimId,
    keys: &BTreeSet<KeyAt>,
    ease: Ease,
) -> Result<Command, KeysError> {
    let edited = Edited::of(project, comp, anim, keys)?;
    let mut commands = Vec::new();
    for track in edited.animation.tracks.iter().filter(|t| !t.property.is_discrete()) {
        let (node, property) = (track.node, track.property);
        commands.extend(
            track.keys.iter().filter(|k| edited.has(track, k) && k.ease != ease).map(|k| Command::SetKey {
                comp,
                anim,
                node,
                property,
                key: Key { ease, ..*k },
            }),
        );
    }
    batch(commands).ok_or(KeysError::Unchanged)
}

/// Gives `property` of `node` a key at the playhead (`on`), or takes the one
/// there away. A new key has the value the property has there, so nothing
/// moves, and the ease of the key before it, so held and linear stretches
/// stay as they were. The property's first key starts its track; its last one
/// takes the track along, as [`remove_keys`] does.
pub fn key_here(
    project: &Project,
    comp: CompId,
    at: &At,
    node: NodeId,
    property: Property,
    on: bool,
) -> Result<Command, KeysError> {
    let composition = project.compositions.get(&comp).ok_or(KeysError::Unchanged)?;
    let (anim, animation) = at.animation(composition).ok_or(KeysError::Unchanged)?;
    let value = at.value(composition, node, property).ok_or(KeysError::Unchanged)?;
    if !property.applies_to(&composition.nodes[&node].kind) {
        return Err(KeysError::Unchanged);
    }
    let local = at.local(animation);
    let keys = animation.track(node, property).map_or(&[][..], |t| &t.keys);
    if keys.iter().any(|k| k.at == local) == on {
        return Err(KeysError::Unchanged);
    }
    if locked_nodes(composition).contains(&node) {
        return Err(KeysError::Locked);
    }
    if !on {
        return Ok(Command::RemoveKey { comp, anim, node, property, at: local });
    }
    let ease = keys.iter().rfind(|k| k.at < local).map(|k| k.ease).unwrap_or_default();
    let key = Key::new(local, value, ease);
    Ok(Command::SetKey { comp, anim, node, property, key })
}

/// Makes the value a keyed property has at the playhead its rest value, which
/// shows when no animation keys it. The keys stay.
pub fn rest_from_here(
    project: &Project,
    comp: CompId,
    at: &At,
    node: NodeId,
    property: Property,
) -> Result<Command, KeysError> {
    let composition = project.compositions.get(&comp).ok_or(KeysError::Unchanged)?;
    let shown = at.value(composition, node, property).ok_or(KeysError::Unchanged)?;
    let current = &composition.nodes[&node];
    let command = if let Value::Time(offset) = shown {
        set_rest_offset(comp, node, current, offset)
    } else {
        let mut rest = current.rest;
        rest.set(property, shown);
        (rest != current.rest).then_some(Command::SetRest { comp, node, rest })
    };
    let command = command.ok_or(KeysError::Unchanged)?;
    if locked_nodes(composition).contains(&node) {
        return Err(KeysError::Locked);
    }
    Ok(command)
}

/// The nodes of `comp` whose keys can't be changed.
pub fn locked_nodes(comp: &Composition) -> BTreeSet<NodeId> {
    editor::effective(comp).into_iter().filter(|(_, flags)| flags.locked).map(|(id, _)| id).collect()
}

/// An animation and those of some keys that it has and may change.
struct Edited<'a> {
    animation: &'a Animation,
    keys: BTreeSet<KeyAt>,
}

impl<'a> Edited<'a> {
    fn of(
        project: &'a Project,
        comp: CompId,
        anim: AnimId,
        keys: &BTreeSet<KeyAt>,
    ) -> Result<Self, KeysError> {
        let comp = project.compositions.get(&comp).ok_or(KeysError::Unchanged)?;
        let animation = comp.animations.get(&anim).ok_or(KeysError::Unchanged)?;
        let there: BTreeSet<KeyAt> = animation
            .tracks
            .iter()
            .flat_map(|t| t.keys.iter().map(|k| KeyAt::of(t, k.at)))
            .filter(|k| keys.contains(k))
            .collect();
        if there.is_empty() {
            return Err(KeysError::Unchanged);
        }
        let locked = locked_nodes(comp);
        let keys: BTreeSet<KeyAt> = there.into_iter().filter(|k| !locked.contains(&k.node)).collect();
        if keys.is_empty() { Err(KeysError::Locked) } else { Ok(Self { animation, keys }) }
    }

    fn has(&self, track: &Track, key: &Key) -> bool {
        self.keys.contains(&KeyAt::of(track, key.at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::animation::{EasePreset, LoopMode, Value};
    use backstage_core::sample::{self, ids::*};

    const ANIM: AnimId = STAGE_MAIN;

    fn t(tenths: i64) -> Time {
        Time::from_ratio(tenths, 10)
    }

    fn key(node: NodeId, property: Property, tenths: i64) -> KeyAt {
        KeyAt { node, property, at: t(tenths) }
    }

    /// The stage with a 2 s animation of only these tracks. Values are the
    /// keys' original tenths, to tell keys apart once they've moved.
    fn project() -> Project {
        let mut project = sample::bounce();
        let mut animation = Animation::new("main", t(20), LoopMode::Once);
        let numbers = |node, property, at: &[i64]| Track {
            node,
            property,
            keys: at.iter().map(|&a| Key::new(t(a), Value::Number(a as f32), Ease::Linear)).collect(),
        };
        animation.tracks = vec![
            numbers(GROUND, Property::X, &[0, 5, 10]),
            numbers(GROUND, Property::Opacity, &[5]),
            Track {
                node: GROUND,
                property: Property::Visible,
                keys: vec![Key::new(t(5), Value::Bool(true), Ease::Hold)],
            },
            numbers(EYES, Property::Y, &[5, 20]),
        ];
        project.compositions.get_mut(&STAGE).unwrap().animations.insert(ANIM, animation);
        project
    }

    /// Applies `command`, checking that undoing it restores the project.
    fn applied(project: &Project, command: &Command) -> Project {
        let mut edited = project.clone();
        let inverse = command.apply(&mut edited).unwrap();
        let mut undone = edited.clone();
        inverse.apply(&mut undone).unwrap();
        assert_eq!(&undone, project, "the inverse restores it");
        edited
    }

    fn tracks(project: &Project) -> &[Track] {
        &project.compositions[&STAGE].animations[&ANIM].tracks
    }

    /// Track `index`'s keys as (tenths now, tenths originally).
    fn numbers(project: &Project, index: usize) -> Vec<(i64, i64)> {
        let tenth = t(1).flicks();
        tracks(project)[index]
            .keys
            .iter()
            .map(|k| match k.value {
                Value::Number(v) => (k.at.flicks() / tenth, v as i64),
                _ => panic!("{k:?}"),
            })
            .collect()
    }

    fn lock(project: &mut Project, node: NodeId) {
        project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&node).unwrap().editor.locked = true;
    }

    #[test]
    fn keys_move_together_and_tracks_keep_their_order() {
        let project = project();
        // A track's only key among them: the track stays.
        let keys = BTreeSet::from([
            key(GROUND, Property::X, 5),
            key(GROUND, Property::Opacity, 5),
            key(EYES, Property::Y, 5),
        ]);
        let (command, moved) = move_keys(&project, STAGE, ANIM, &keys, t(3)).unwrap();
        let edited = applied(&project, &command);
        assert_eq!(numbers(&edited, 0), [(0, 0), (8, 5), (10, 10)]);
        assert_eq!(numbers(&edited, 1), [(8, 5)]);
        assert_eq!(numbers(&edited, 3), [(8, 5), (20, 20)]);
        assert_eq!(moved, keys.iter().map(|k| KeyAt { at: t(8), ..*k }).collect());
    }

    #[test]
    fn a_key_moves_past_others_and_replaces_one_it_lands_on() {
        let project = project();
        let first = BTreeSet::from([key(GROUND, Property::X, 0)]);
        let moved = |by| applied(&project, &move_keys(&project, STAGE, ANIM, &first, by).unwrap().0);
        assert_eq!(numbers(&moved(t(7)), 0), [(5, 5), (7, 0), (10, 10)]);
        assert_eq!(numbers(&moved(t(5)), 0), [(5, 0), (10, 10)]);
        // One that moves along isn't replaced.
        let two = BTreeSet::from([key(GROUND, Property::X, 0), key(GROUND, Property::X, 5)]);
        let edited = applied(&project, &move_keys(&project, STAGE, ANIM, &two, t(5)).unwrap().0);
        assert_eq!(numbers(&edited, 0), [(5, 0), (10, 5)]);
    }

    #[test]
    fn moves_stop_at_the_animations_ends() {
        let project = project();
        let keys = BTreeSet::from([key(GROUND, Property::X, 5), key(GROUND, Property::X, 10)]);
        let moved = |by| applied(&project, &move_keys(&project, STAGE, ANIM, &keys, by).unwrap().0);
        assert_eq!(numbers(&moved(t(-90)), 0), [(0, 5), (5, 10)], "as far as the first can go");
        assert_eq!(numbers(&moved(t(90)), 0), [(0, 0), (15, 5), (20, 10)]);
        let last = BTreeSet::from([key(EYES, Property::Y, 20)]);
        assert_eq!(move_keys(&project, STAGE, ANIM, &last, t(1)).unwrap_err(), KeysError::Unchanged);
        assert_eq!(limited_move([], t(20), t(3)), Time::ZERO);
    }

    #[test]
    fn removing_a_propertys_last_key_removes_its_track() {
        let project = project();
        let keys = BTreeSet::from([
            key(GROUND, Property::X, 5),
            key(GROUND, Property::Opacity, 5),
            key(EYES, Property::Y, 5),
            key(EYES, Property::Y, 20),
        ]);
        let edited = applied(&project, &remove_keys(&project, STAGE, ANIM, &keys).unwrap());
        assert_eq!(numbers(&edited, 0), [(0, 0), (10, 10)]);
        assert_eq!(
            tracks(&edited).iter().map(|t| t.property).collect::<Vec<_>>(),
            [Property::X, Property::Visible]
        );
        let gone = BTreeSet::from([key(EYES, Property::Y, 7)]);
        assert_eq!(remove_keys(&project, STAGE, ANIM, &gone).unwrap_err(), KeysError::Unchanged);
    }

    #[test]
    fn easing_changes_only_the_ease_and_skips_what_can_only_jump() {
        let project = project();
        let ease = Ease::Preset(EasePreset::EaseIn);
        let keys = BTreeSet::from([key(GROUND, Property::X, 5), key(GROUND, Property::Visible, 5)]);
        let edited = applied(&project, &ease_keys(&project, STAGE, ANIM, &keys, ease).unwrap());
        assert_eq!(numbers(&edited, 0), numbers(&project, 0));
        let eases: Vec<Ease> = tracks(&edited)[0].keys.iter().map(|k| k.ease).collect();
        assert_eq!(eases, [Ease::Linear, ease, Ease::Linear]);
        assert_eq!(tracks(&edited)[2], tracks(&project)[2]);
        assert_eq!(ease_keys(&edited, STAGE, ANIM, &keys, ease).unwrap_err(), KeysError::Unchanged);
    }

    fn here(tenths: i64) -> At {
        At { anim: Some(ANIM), clock: t(tenths) }
    }

    #[test]
    fn a_first_key_holds_the_rest_value_and_the_last_takes_the_track() {
        let project = project();
        let rest = project.compositions[&STAGE].nodes[&GROUND].rest;
        for property in [Property::Rotation, Property::ColorMultiply, Property::ColorAdd, Property::Blend] {
            let command = key_here(&project, STAGE, &here(7), GROUND, property, true).unwrap();
            let keyed = applied(&project, &command);
            let track = tracks(&keyed).last().unwrap();
            assert_eq!((track.node, track.property), (GROUND, property));
            assert_eq!(track.keys, [Key::new(t(7), rest.get(property), Ease::default())]);
            let command = key_here(&keyed, STAGE, &here(7), GROUND, property, false).unwrap();
            assert_eq!(applied(&keyed, &command), project);
        }
    }

    #[test]
    fn a_key_added_between_others_changes_nothing_shown() {
        let mut project = project();
        let animation = project.compositions.get_mut(&STAGE).unwrap().animations.get_mut(&ANIM).unwrap();
        animation.tracks[0].keys[1].ease = Ease::Hold;
        for tenths in [2, 7] {
            let command = key_here(&project, STAGE, &here(tenths), GROUND, Property::X, true).unwrap();
            let edited = applied(&project, &command);
            for at in (0..=20).map(here) {
                let x =
                    |p: &Project| match at.props(&p.compositions[&STAGE], GROUND).unwrap().get(Property::X) {
                        Value::Number(x) => x,
                        other => panic!("{other:?}"),
                    };
                assert!((x(&edited) - x(&project)).abs() < 1e-3, "{at:?}");
            }
        }
    }

    #[test]
    fn a_key_goes_only_where_it_can_change_something() {
        let mut project = project();
        let try_at = |p: &Project, at, node, property, on| key_here(p, STAGE, &at, node, property, on);
        let unchanged = Err(KeysError::Unchanged);
        assert_eq!(try_at(&project, here(5), GROUND, Property::X, true), unchanged, "it has one");
        assert_eq!(try_at(&project, here(6), GROUND, Property::X, false), unchanged, "it has none");
        assert_eq!(try_at(&project, here(6), GROUND, Property::Drawing, true), unchanged, "no flipbook");
        let gone = At { anim: Some(AnimId::from_raw(1)), clock: t(5) };
        assert_eq!(try_at(&project, gone, GROUND, Property::X, true), unchanged, "no animation");
        lock(&mut project, GROUND);
        assert_eq!(try_at(&project, here(6), GROUND, Property::X, true), Err(KeysError::Locked));
        assert_eq!(rest_from_here(&project, STAGE, &here(6), GROUND, Property::X), Err(KeysError::Locked));
    }

    #[test]
    fn the_value_here_becomes_the_rest_value_and_the_keys_stay() {
        let project = project();
        let command = rest_from_here(&project, STAGE, &here(10), GROUND, Property::X).unwrap();
        let edited = applied(&project, &command);
        assert_eq!(edited.compositions[&STAGE].nodes[&GROUND].rest.get(Property::X), Value::Number(10.0));
        assert_eq!(tracks(&edited), tracks(&project));
        let again = rest_from_here(&edited, STAGE, &here(10), GROUND, Property::X);
        assert_eq!(again, Err(KeysError::Unchanged));
    }

    #[test]
    fn locked_nodes_keep_their_keys() {
        let mut project = project();
        lock(&mut project, EYES);
        let eyes = BTreeSet::from([key(EYES, Property::Y, 5)]);
        let locked = Err(KeysError::Locked);
        assert_eq!(move_keys(&project, STAGE, ANIM, &eyes, t(1)).map(|_| ()), locked);
        assert_eq!(remove_keys(&project, STAGE, ANIM, &eyes).map(|_| ()), locked);
        assert_eq!(ease_keys(&project, STAGE, ANIM, &eyes, Ease::Hold).map(|_| ()), locked);
        // With others, those move, and it doesn't hold them back: it's at 20.
        let keys = BTreeSet::from([key(EYES, Property::Y, 20), key(GROUND, Property::X, 10)]);
        let (command, moved) = move_keys(&project, STAGE, ANIM, &keys, t(2)).unwrap();
        let edited = applied(&project, &command);
        assert_eq!(numbers(&edited, 3), numbers(&project, 3));
        assert_eq!(moved, BTreeSet::from([key(GROUND, Property::X, 12)]));
        // By a lock on what it's in, too.
        lock(&mut project, STAGE_ROOT);
        let ground = BTreeSet::from([key(GROUND, Property::X, 5)]);
        assert_eq!(remove_keys(&project, STAGE, ANIM, &ground).map(|_| ()), locked);
    }
}
