//! Which composition the editor is editing, as a breadcrumb path from a
//! scene's: `[Stage, Ball]` means Ball, entered from the stage. Editor session
//! state, not part of the document.

use backstage_core::{CompId, Project};

/// The path for editing `comp`, entered from the end of `path`. Entering a
/// composition already on the path goes back to it instead, so recursive
/// entries can't grow the path forever.
pub fn enter(path: &[CompId], comp: CompId) -> Vec<CompId> {
    match path.iter().position(|&c| c == comp) {
        Some(i) => path[..=i].to_vec(),
        None => path.iter().copied().chain([comp]).collect(),
    }
}

/// The path cut back to `depth + 1` entries (0 is the root).
pub fn go_to(path: &[CompId], depth: usize) -> Vec<CompId> {
    path[..(depth + 1).min(path.len())].to_vec()
}

/// The path for editing `comp` from the Library: straight from the scene
/// `path` starts at, or on its own if it's a scene's itself.
pub fn open(path: &[CompId], comp: CompId, project: &Project) -> Vec<CompId> {
    if is_scenes(comp, project) { vec![comp] } else { enter(&path[..path.len().min(1)], comp) }
}

/// `path`, starting at a scene's composition (the start scene's, if it
/// started at no scene's) and cut back before the first one that no longer
/// exists.
pub fn prune(path: &[CompId], project: &Project) -> Vec<CompId> {
    let there = path.iter().copied().take_while(|c| project.compositions.contains_key(c));
    if path.first().is_some_and(|&c| is_scenes(c, project) && project.compositions.contains_key(&c)) {
        return there.collect();
    }
    there.fold(vec![project.home()], |out, comp| enter(&out, comp))
}

/// The path once the scene in Properties, which showed `was`, shows `now`:
/// what it shows, if it's the one that was open. While another scene shows
/// `was`, that one may be.
pub fn reshown(path: &[CompId], was: CompId, now: CompId, project: &Project) -> Option<Vec<CompId>> {
    (was != now && path.first() == Some(&was) && !is_scenes(was, project)).then(|| vec![now])
}

/// Whether a scene shows `comp`.
fn is_scenes(comp: CompId, project: &Project) -> bool {
    project.director.states.values().any(|s| s.comp == comp)
}

/// The crumbs' labels: each composition's name.
pub fn crumbs(path: &[CompId], project: &Project) -> Vec<String> {
    path.iter()
        .map(|c| project.compositions.get(c).map_or_else(|| "?".to_owned(), |c| c.name.clone()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};

    #[test]
    fn entering_goes_deeper_and_crumbs_go_back() {
        let root = vec![STAGE];
        let ball = enter(&root, BALL);
        assert_eq!(ball, [STAGE, BALL]);
        let deeper = enter(&ball, BLINKER);
        assert_eq!(deeper, [STAGE, BALL, BLINKER]);
        assert_eq!(go_to(&deeper, 0), [STAGE]);
        assert_eq!(go_to(&deeper, 1), [STAGE, BALL]);
        assert_eq!(go_to(&deeper, 9), deeper);
        assert_eq!(enter(&deeper, BALL), [STAGE, BALL], "already on the path: back to it");
        assert_eq!(enter(&deeper, STAGE), [STAGE]);
    }

    #[test]
    fn pruning_keeps_the_root_and_drops_missing_compositions() {
        let mut project = sample::bounce();
        let path = vec![STAGE, BALL, BLINKER];
        assert_eq!(prune(&path, &project), path);
        project.compositions.remove(&BALL);
        assert_eq!(prune(&path, &project), [STAGE], "everything after a missing one goes");
        assert_eq!(prune(&[], &project), [STAGE]);
    }

    #[test]
    fn a_path_starts_at_the_scene_it_was_opened_from() {
        let mut project = sample::scenes();
        assert_eq!(project.home(), TITLE);
        assert_eq!(open(&[TITLE, BALL], STAGE, &project), [STAGE], "a scene of its own");
        assert_eq!(open(&[STAGE, BALL], BLINKER, &project), [STAGE, BLINKER]);
        // Another start scene doesn't take the editor there.
        let path = [TITLE, BALL];
        project.director.start = PLAY_SCENE;
        assert_eq!(prune(&path, &project), path);
        // Its scene removed, it's one of the others.
        project.director.states.remove(&TITLE_SCENE);
        assert_eq!(prune(&path, &project), [STAGE, TITLE, BALL]);
        assert_eq!(prune(&[TITLE], &project), [STAGE, TITLE]);
        project.compositions.remove(&TITLE);
        assert_eq!(prune(&path, &project), [STAGE]);
    }

    #[test]
    fn an_open_scene_stays_open_when_it_shows_something_else() {
        let mut project = sample::scenes();
        assert_eq!(reshown(&[TITLE], TITLE, BALL, &project), None, "another scene still shows it");
        project.director.states.get_mut(&TITLE_SCENE).unwrap().comp = BALL;
        assert_eq!(reshown(&[TITLE], TITLE, BALL, &project), Some(vec![BALL]));
        assert_eq!(reshown(&[TITLE, BLINKER], TITLE, BALL, &project), Some(vec![BALL]));
        assert_eq!(reshown(&[TITLE], TITLE, TITLE, &project), None);
        assert_eq!(reshown(&[STAGE], TITLE, BALL, &project), None, "another scene is open");
    }

    #[test]
    fn crumbs_are_composition_names() {
        let project = sample::bounce();
        assert_eq!(crumbs(&[STAGE, BALL], &project), ["Stage", "Ball"]);
    }
}
