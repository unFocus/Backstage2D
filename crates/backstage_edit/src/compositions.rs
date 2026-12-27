//! Edits to compositions themselves, made in the Library: adding, naming, and
//! removing them. Their nodes are edited in [`crate::edit`] and
//! [`crate::arrange`], and their animations in [`crate::animations`].

use crate::arrange::copy_name;
use crate::command::{Command, CompositionUser, composition_user};
use backstage_core::id::{CompId, NodeId};
use backstage_core::project::{Composition, Project};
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
}

/// Adds an empty composition `id`, whose root is `root`. It's named
/// "Composition", or "Composition 2", … if that's taken.
pub fn add_composition(project: &Project, id: CompId, root: NodeId) -> Command {
    let name = copy_name(&names(project, None), "Composition");
    Command::AddComposition(Box::new(Composition::new(id, name, root)))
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

/// The compositions' names, but for `except`'s.
fn names(project: &Project, except: Option<CompId>) -> HashSet<String> {
    project.compositions.values().filter(|c| Some(c.id) != except).map(|c| c.name.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};

    const NEW: CompId = CompId::from_raw(0xc1);
    const NEXT: CompId = CompId::from_raw(0xc2);
    const ROOT: NodeId = NodeId::from_raw(0xc10);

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
