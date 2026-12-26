//! Edits to a composition's animations themselves, made in the timeline's
//! animation menu: adding, copying, naming, timing, and removing them, and
//! choosing the default. Their keys are edited in [`crate::keys`].

use crate::arrange::copy_name;
use crate::command::{Command, animation_user};
use backstage_core::animation::{Animation, LoopMode};
use backstage_core::id::{AnimId, CompId};
use backstage_core::project::{Composition, Project};
use backstage_core::time::{FLICKS_PER_SECOND, Time};
use std::collections::HashSet;

/// The shortest an animation without keys can be made.
pub const MIN_DURATION: Time = Time::from_flicks(FLICKS_PER_SECOND / 100);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AnimationError {
    /// It's that way already, or isn't there.
    #[error("nothing would change")]
    Unchanged,
    #[error("An animation needs a name")]
    NoName,
    #[error("There's already an animation named {0}")]
    NameTaken(String),
    #[error("{name} can't be deleted: {node} in {comp} plays it")]
    InUse { name: String, node: String, comp: String },
}

/// How long an animation is and how it plays: what `SetAnimationTiming` sets.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub duration: Time,
    pub looping: LoopMode,
    pub step: Option<Time>,
}

impl Timing {
    pub fn of(animation: &Animation) -> Self {
        Self { duration: animation.duration, looping: animation.looping, step: animation.step }
    }
}

/// The shortest `animation` can be made: its last key or marker has to fit.
pub fn shortest_duration(animation: &Animation) -> Time {
    let keys = animation.tracks.iter().flat_map(|t| &t.keys).map(|k| k.at);
    let markers = animation.markers.iter().map(|m| m.at);
    keys.chain(markers).fold(MIN_DURATION, Time::max)
}

/// Adds an empty animation `id` to `comp`: 1 s, played once. It isn't made
/// the default, which would start it on every instance that names none.
pub fn add_animation(project: &Project, comp: CompId, id: AnimId) -> Result<Command, AnimationError> {
    let c = composition(project, comp)?;
    let name = copy_name(&names(c, None), "animation");
    let animation = Animation::new(name, Time::from_secs(1), LoopMode::Once);
    Ok(Command::AddAnimation { comp, id, animation: Box::new(animation) })
}

/// Adds a copy of `anim` as `id`, keys and markers included.
pub fn duplicate_animation(
    project: &Project,
    comp: CompId,
    anim: AnimId,
    id: AnimId,
) -> Result<Command, AnimationError> {
    let (c, original) = animation(project, comp, anim)?;
    let name = copy_name(&names(c, None), &original.name);
    Ok(Command::AddAnimation { comp, id, animation: Box::new(Animation { name, ..original.clone() }) })
}

/// Names `anim`. Games look animations up by name, so two can't share one.
pub fn rename_animation(
    project: &Project,
    comp: CompId,
    anim: AnimId,
    name: &str,
) -> Result<Command, AnimationError> {
    let (c, renamed) = animation(project, comp, anim)?;
    let name = name.trim();
    if name == renamed.name {
        return Err(AnimationError::Unchanged);
    }
    if name.is_empty() {
        return Err(AnimationError::NoName);
    }
    if names(c, Some(anim)).contains(name) {
        return Err(AnimationError::NameTaken(name.to_owned()));
    }
    Ok(Command::RenameAnimation { comp, anim, name: name.to_owned() })
}

/// Times `anim`. A new duration is no shorter than [`shortest_duration`]; one
/// that isn't changed stays, however short.
pub fn time_animation(
    project: &Project,
    comp: CompId,
    anim: AnimId,
    timing: Timing,
) -> Result<Command, AnimationError> {
    let (_, timed) = animation(project, comp, anim)?;
    let duration = if timing.duration == timed.duration {
        timed.duration
    } else {
        timing.duration.max(shortest_duration(timed))
    };
    if (Timing { duration, ..timing }) == Timing::of(timed) {
        return Err(AnimationError::Unchanged);
    }
    let Timing { looping, step, .. } = timing;
    Ok(Command::SetAnimationTiming { comp, anim, duration, looping, step })
}

/// Makes `anim` play on instances that name no animation, or with `None`
/// has them stand still.
pub fn set_default_animation(
    project: &Project,
    comp: CompId,
    anim: Option<AnimId>,
) -> Result<Command, AnimationError> {
    let c = composition(project, comp)?;
    if c.default_animation == anim || anim.is_some_and(|a| !c.animations.contains_key(&a)) {
        return Err(AnimationError::Unchanged);
    }
    Ok(Command::SetDefaultAnimation { comp, anim })
}

/// Removes `anim` unless an instance names it. If it's the default, there's
/// none afterwards.
pub fn remove_animation(project: &Project, comp: CompId, anim: AnimId) -> Result<Command, AnimationError> {
    let (c, removed) = animation(project, comp, anim)?;
    if let Some((by, node)) = animation_user(project, comp, anim) {
        let by = &project.compositions[&by];
        return Err(AnimationError::InUse {
            name: removed.name.clone(),
            node: by.nodes[&node].name.clone(),
            comp: by.name.clone(),
        });
    }
    let mut commands = Vec::new();
    if c.default_animation == Some(anim) {
        commands.push(Command::SetDefaultAnimation { comp, anim: None });
    }
    commands.push(Command::RemoveAnimation { comp, anim });
    Ok(Command::batch(commands))
}

fn composition(project: &Project, comp: CompId) -> Result<&Composition, AnimationError> {
    project.compositions.get(&comp).ok_or(AnimationError::Unchanged)
}

fn animation(
    project: &Project,
    comp: CompId,
    anim: AnimId,
) -> Result<(&Composition, &Animation), AnimationError> {
    let c = composition(project, comp)?;
    Ok((c, c.animations.get(&anim).ok_or(AnimationError::Unchanged)?))
}

/// The names of `c`'s animations, but for `except`.
fn names(c: &Composition, except: Option<AnimId>) -> HashSet<String> {
    c.animations.iter().filter(|(id, _)| Some(**id) != except).map(|(_, a)| a.name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::animation::Marker;
    use backstage_core::sample::{self, ids::*};

    const NEW: AnimId = AnimId::from_raw(0xa1);

    fn done(project: &Project, command: Command) -> Project {
        let mut p = project.clone();
        let inverse = command.apply(&mut p).unwrap();
        let mut back = p.clone();
        inverse.apply(&mut back).unwrap();
        assert_eq!(&back, project, "one entry undoes it all");
        p
    }

    #[test]
    fn new_animations_have_their_own_names_and_dont_play_by_themselves() {
        let mut p = sample::bounce();
        p.compositions.get_mut(&BALL).unwrap().default_animation = None;
        let p = done(&p, add_animation(&p, BALL, NEW).unwrap());
        let ball = &p.compositions[&BALL];
        assert_eq!((&*ball.animations[&NEW].name, ball.default_animation), ("animation", None));
        let second = AnimId::from_raw(0xa2);
        let p = done(&p, add_animation(&p, BALL, second).unwrap());
        assert_eq!(p.compositions[&BALL].animations[&second].name, "animation 2");
    }

    #[test]
    fn a_duplicate_has_everything_but_the_name() {
        let p = sample::bounce();
        let p = done(&p, duplicate_animation(&p, BALL, BALL_BOUNCE, NEW).unwrap());
        let ball = &p.compositions[&BALL];
        let original = &ball.animations[&BALL_BOUNCE];
        let expected = Animation { name: format!("{} 2", original.name), ..original.clone() };
        assert_eq!(ball.animations[&NEW], expected);
        assert_eq!(ball.default_animation, Some(BALL_BOUNCE));
    }

    #[test]
    fn names_are_trimmed_and_unique() {
        let p = sample::bounce();
        let rename = |name: &str| rename_animation(&p, BALL, BALL_BOUNCE, name);
        let other = p.compositions[&BALL].animations[&BALL_SQUASH].name.clone();
        assert_eq!(rename(&other), Err(AnimationError::NameTaken(other.clone())));
        assert_eq!(rename("  "), Err(AnimationError::NoName));
        let same = p.compositions[&BALL].animations[&BALL_BOUNCE].name.clone();
        assert_eq!(rename(&format!(" {same} ")), Err(AnimationError::Unchanged));
        let p = done(&p, rename(" hop ").unwrap());
        assert_eq!(p.compositions[&BALL].animations[&BALL_BOUNCE].name, "hop");
    }

    #[test]
    fn an_animation_ends_no_sooner_than_its_last_key_or_marker() {
        let mut p = sample::bounce();
        let animation = p.compositions.get_mut(&BALL).unwrap().animations.get_mut(&BALL_BOUNCE).unwrap();
        animation.duration = Time::from_secs(9);
        let last = animation.tracks.iter().flat_map(|t| &t.keys).map(|k| k.at).max().unwrap();
        let timing = Timing::of(animation);
        let to = |p: &Project, duration| {
            let command = time_animation(p, BALL, BALL_BOUNCE, Timing { duration, ..timing }).unwrap();
            done(p, command).compositions[&BALL].animations[&BALL_BOUNCE].duration
        };
        assert_eq!(to(&p, Time::from_secs(5)), Time::from_secs(5));
        assert_eq!(to(&p, Time::from_flicks(1)), last);
        let marker = Marker { name: "land".into(), at: Time::from_secs(4) };
        let ball = p.compositions.get_mut(&BALL).unwrap();
        ball.animations.get_mut(&BALL_BOUNCE).unwrap().markers.push(marker);
        assert_eq!(to(&p, Time::from_flicks(1)), Time::from_secs(4));

        let p = done(&p, add_animation(&p, BALL, NEW).unwrap());
        let none = Timing { duration: Time::ZERO, looping: LoopMode::Loop, step: None };
        let p = done(&p, time_animation(&p, BALL, NEW, none).unwrap());
        assert_eq!(p.compositions[&BALL].animations[&NEW].duration, MIN_DURATION);
        assert_eq!(time_animation(&p, BALL, NEW, none), Err(AnimationError::Unchanged));
    }

    #[test]
    fn a_very_short_animation_keeps_its_duration_when_only_the_rest_changes() {
        let mut p = sample::bounce();
        let short = Time::from_ratio(1, 120);
        let blip = Animation::new("blip", short, LoopMode::Once);
        p.compositions.get_mut(&BALL).unwrap().animations.insert(NEW, blip);
        let timing = Timing { duration: short, looping: LoopMode::Loop, step: None };
        let p = done(&p, time_animation(&p, BALL, NEW, timing).unwrap());
        assert_eq!(Timing::of(&p.compositions[&BALL].animations[&NEW]), timing);
    }

    #[test]
    fn deleting_the_default_leaves_none_and_one_in_use_stays() {
        let p = sample::bounce();
        let gone = done(&p, remove_animation(&p, STAGE, STAGE_MAIN).unwrap());
        let stage = &gone.compositions[&STAGE];
        assert_eq!((stage.animations.len(), stage.default_animation), (0, None));

        let Err(AnimationError::InUse { node, comp, .. }) = remove_animation(&p, BALL, BALL_BOUNCE) else {
            panic!("the free ball starts with it");
        };
        let stage = &p.compositions[&STAGE];
        assert_eq!((node, comp), (stage.nodes[&FREE_BALL].name.clone(), stage.name.clone()));
        assert!(remove_animation(&p, BALL, BALL_SQUASH).is_ok());
    }

    #[test]
    fn the_default_is_one_of_the_compositions_or_none() {
        let p = sample::bounce();
        let set = |anim| set_default_animation(&p, BALL, anim);
        assert_eq!(set(Some(BALL_BOUNCE)), Err(AnimationError::Unchanged));
        assert_eq!(set(Some(STAGE_MAIN)), Err(AnimationError::Unchanged));
        for anim in [Some(BALL_SQUASH), None] {
            assert_eq!(done(&p, set(anim).unwrap()).compositions[&BALL].default_animation, anim);
        }
    }
}
