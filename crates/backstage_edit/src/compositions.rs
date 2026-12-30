//! Edits to compositions themselves, made in the Library: adding, naming,
//! placing, and removing them. Their nodes are edited in [`crate::edit`] and
//! [`crate::arrange`], and their animations in [`crate::animations`].

use crate::arrange::{copy_name, shows};
use crate::command::{Command, CompositionUser, composition_user};
use crate::edit::{At, add_on_top};
use backstage_core::eval::local_matrix;
use backstage_core::id::{CompId, NodeId};
use backstage_core::project::{Composition, Project};
use backstage_core::{Instance, NodeKind, TimeMode};
use glam::Vec2;
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompositionError {
    /// It's that way already, or isn't there.
    #[error("nothing would change")]
    Unchanged,
    #[error("A composition needs a name")]
    NoName,
    #[error("There's already a composition named {0}")]
    NameTaken(String),
    #[error("{name} can't be deleted: the scene {scene} shows it")]
    InScene { name: String, scene: String },
    #[error("{name} can't be deleted: {node} in {comp} shows it")]
    Placed { name: String, node: String, comp: String },
    #[error("{0} can't go inside itself")]
    InsideItself(String),
    #[error("Everything here has no size at the playhead")]
    Flat,
}

/// Adds an empty composition `id`, whose root is `root`. It's named
/// "Composition", or "Composition 2", … if that's taken.
pub fn add_composition(project: &Project, id: CompId, root: NodeId) -> Command {
    Command::AddComposition(Box::new(new_composition(project, id, root)))
}

/// An empty composition with the first free name.
pub(crate) fn new_composition(project: &Project, id: CompId, root: NodeId) -> Composition {
    Composition::new(id, copy_name(&names(project, None), "Composition"), root)
}

/// Names `comp`. Game code may tell instances apart by their composition's
/// name, so two can't share one.
pub fn rename_composition(project: &Project, comp: CompId, name: &str) -> Result<Command, CompositionError> {
    let renamed = project.compositions.get(&comp).ok_or(CompositionError::Unchanged)?;
    let name = name.trim();
    if name == renamed.name {
        return Err(CompositionError::Unchanged);
    }
    if name.is_empty() {
        return Err(CompositionError::NoName);
    }
    if names(project, Some(comp)).contains(name) {
        return Err(CompositionError::NameTaken(name.to_owned()));
    }
    Ok(Command::RenameComposition { comp, name: name.to_owned() })
}

/// Removes `comp`, unless a scene or an instance shows it.
pub fn remove_composition(project: &Project, comp: CompId) -> Result<Command, CompositionError> {
    let removed = project.compositions.get(&comp).ok_or(CompositionError::Unchanged)?;
    let name = removed.name.clone();
    match composition_user(project, comp) {
        None => Ok(Command::RemoveComposition(comp)),
        Some(CompositionUser::Scene(scene)) => {
            Err(CompositionError::InScene { name, scene: project.director.states[&scene].name.clone() })
        }
        Some(CompositionUser::Node(by, node)) => {
            let by = &project.compositions[&by];
            Err(CompositionError::Placed { name, node: by.nodes[&node].name.clone(), comp: by.name.clone() })
        }
    }
}

/// Where the editor's stage shows `comp`'s origin, if it moves it: a
/// composition that no scene shows has it at the stage's centre.
pub fn shown_origin(project: &Project, comp: CompId) -> Option<Vec2> {
    let s = &project.settings;
    let scene = project.director.states.values().any(|s| s.comp == comp);
    (!scene).then(|| Vec2::new(s.stage_width as f32, s.stage_height as f32) / 2.0)
}

/// Places an instance of `placed` on top of composition `comp`, as new node
/// `id`, named after it and playing its default animation. `to` is where its
/// origin goes, in `comp`'s space as playhead `at` shows it.
pub fn place_composition(
    project: &Project,
    comp: CompId,
    at: &At,
    placed: CompId,
    id: NodeId,
    to: Vec2,
) -> Result<Command, CompositionError> {
    use CompositionError::{Flat, InsideItself, Unchanged};
    let name = &project.compositions.get(&placed).ok_or(Unchanged)?.name;
    let into = project.compositions.get(&comp).ok_or(Unchanged)?;
    if shows(project, placed, comp) {
        return Err(InsideItself(name.clone()));
    }
    // The root can have a transform of its own.
    let root = local_matrix(&at.props(into, into.root).ok_or(Unchanged)?.transform);
    let to = root.inverse().transform_point2(to);
    if !to.is_finite() {
        return Err(Flat);
    }
    let kind = NodeKind::Instance(Instance::new(placed, TimeMode::Free { animation: None }));
    add_on_top(project, comp, id, name, to, kind).ok_or(Unchanged)
}

/// The compositions' names, but for `except`'s.
fn names(project: &Project, except: Option<CompId>) -> HashSet<String> {
    project.compositions.values().filter(|c| Some(c.id) != except).map(|c| c.name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::Time;
    use backstage_core::sample::{self, ids::*};

    const NEW: CompId = CompId::from_raw(0xc1);
    const NEXT: CompId = CompId::from_raw(0xc2);
    const ROOT: NodeId = NodeId::from_raw(0xc10);

    #[test]
    fn a_scenes_composition_is_shown_where_the_stage_has_it() {
        let p = sample::scenes();
        assert_eq!(p.home(), TITLE);
        assert_eq!((shown_origin(&p, TITLE), shown_origin(&p, STAGE)), (None, None));
        assert_eq!(shown_origin(&p, BALL), Some(Vec2::new(275.0, 200.0)), "at the stage's centre");
    }

    fn done(project: &Project, command: Command) -> Project {
        let mut p = project.clone();
        let inverse = command.apply(&mut p).unwrap();
        p.validate().unwrap();
        let mut back = p.clone();
        inverse.apply(&mut back).unwrap();
        assert_eq!(back, *project, "undone exactly");
        p
    }

    #[test]
    fn a_new_composition_is_empty_and_has_a_name_of_its_own() {
        let p = sample::bounce();
        let one = done(&p, add_composition(&p, NEW, ROOT));
        assert_eq!(one.compositions[&NEW], Composition::new(NEW, "Composition", ROOT));
        let two = done(&one, add_composition(&one, NEXT, ROOT));
        assert_eq!(two.compositions[&NEXT].name, "Composition 2");
    }

    #[test]
    fn a_name_is_trimmed_and_nobody_elses() {
        let p = sample::bounce();
        let renamed = done(&p, rename_composition(&p, BALL, "  Orb ").unwrap());
        assert_eq!(renamed.compositions[&BALL].name, "Orb");
        let refused = |comp, name: &str| rename_composition(&p, comp, name).unwrap_err();
        assert_eq!(refused(BALL, " Ball "), CompositionError::Unchanged);
        assert_eq!(refused(NEW, "Orb"), CompositionError::Unchanged, "gone");
        assert_eq!(refused(BALL, "  "), CompositionError::NoName);
        assert_eq!(refused(BALL, "Stage "), CompositionError::NameTaken("Stage".into()));
    }

    #[test]
    fn a_placed_composition_goes_on_top_where_it_was_put() {
        const HERE: Vec2 = Vec2::new(120.0, 80.0);
        let at = At { anim: None, clock: Time::ZERO };
        let p = sample::bounce();
        let placed = done(&p, place_composition(&p, STAGE, &at, BALL, ROOT, HERE).unwrap());
        let stage = &placed.compositions[&STAGE];
        assert_eq!(stage.nodes[&STAGE_ROOT].children.last(), Some(&ROOT));
        let node = &stage.nodes[&ROOT];
        assert_eq!((node.name.as_str(), node.rest.transform.position), ("Ball", HERE));
        let ball = Instance::new(BALL, TimeMode::Free { animation: None });
        assert_eq!(node.kind, NodeKind::Instance(ball));

        // In a scaled root, it still lands where it was put.
        let mut scaled = p.clone();
        let root = scaled.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&STAGE_ROOT).unwrap();
        root.rest.transform.scale = Vec2::splat(2.0);
        let placed = done(&scaled, place_composition(&scaled, STAGE, &at, BALL, ROOT, HERE).unwrap());
        assert_eq!(placed.compositions[&STAGE].nodes[&ROOT].rest.transform.position, HERE / 2.0);
        let root = scaled.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&STAGE_ROOT).unwrap();
        root.rest.transform.scale = Vec2::ZERO;
        let flat = place_composition(&scaled, STAGE, &at, BALL, ROOT, HERE);
        assert_eq!(flat, Err(CompositionError::Flat));
    }

    #[test]
    fn a_composition_is_never_placed_inside_itself() {
        let p = sample::bounce();
        let at = At { anim: None, clock: Time::ZERO };
        let into = |comp, placed| place_composition(&p, comp, &at, placed, ROOT, Vec2::ZERO);
        assert_eq!(into(BALL, BALL), Err(CompositionError::InsideItself("Ball".into())));
        assert_eq!(into(BALL, STAGE), Err(CompositionError::InsideItself("Stage".into())), "it shows Ball");
        assert!(into(BALL, BLINKER).is_ok());
    }

    #[test]
    fn only_an_unused_composition_is_removed() {
        let p = sample::bounce();
        let added = done(&p, add_composition(&p, NEW, ROOT));
        assert_eq!(done(&added, remove_composition(&added, NEW).unwrap()), p);
        let refused = |comp| remove_composition(&p, comp).unwrap_err().to_string();
        assert_eq!(refused(BLINKER), "Blinker can't be deleted: eyes in Stage shows it");
        assert_eq!(refused(STAGE), "Stage can't be deleted: the scene Stage shows it");
        assert_eq!(remove_composition(&p, NEW), Err(CompositionError::Unchanged));
    }
}
