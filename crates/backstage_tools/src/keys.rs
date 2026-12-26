//! The keys picked on the timeline (EP-28), and what can be done to them from
//! the Edit menu, their right-click menu, and Delete.

use backstage_core::{AnimId, CompId, Composition, Ease, EasePreset, Project, Track};
use backstage_edit::{self as edit, Command, KeyAt, KeysError};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEdit {
    Hold,
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    Delete,
}

pub struct Item {
    pub what: KeyEdit,
    pub label: &'static str,
    pub action: &'static str,
}

const fn item(what: KeyEdit, label: &'static str, action: &'static str) -> Item {
    Item { what, label, action }
}

pub const EASES: [Item; 5] = [
    item(KeyEdit::Hold, "Hold", "win.keys-hold"),
    item(KeyEdit::Linear, "Linear", "win.keys-linear"),
    item(KeyEdit::EaseIn, "Ease In", "win.keys-ease-in"),
    item(KeyEdit::EaseOut, "Ease Out", "win.keys-ease-out"),
    item(KeyEdit::EaseInOut, "Ease In and Out", "win.keys-ease-in-out"),
];

pub const DELETE: Item = item(KeyEdit::Delete, "Delete Keys", "win.keys-delete");

pub fn items() -> impl Iterator<Item = &'static Item> {
    EASES.iter().chain([&DELETE])
}

/// The keys picked, all of one animation. Editor state, as the selected nodes
/// are: never saved or undone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PickedKeys {
    anim: Option<AnimId>,
    keys: BTreeSet<KeyAt>,
}

impl PickedKeys {
    pub fn new(anim: AnimId, keys: BTreeSet<KeyAt>) -> Self {
        Self { anim: Some(anim), keys }
    }

    pub fn keys(&self) -> &BTreeSet<KeyAt> {
        &self.keys
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Drops those that `shown`, the animation now shown, doesn't have.
    pub fn retain(&mut self, comp: Option<&Composition>, shown: Option<AnimId>) {
        let animation = comp.zip(self.anim.filter(|a| Some(*a) == shown));
        let Some(animation) = animation.and_then(|(c, a)| c.animations.get(&a)) else {
            return self.clear();
        };
        self.keys.retain(|k| {
            animation.track(k.node, k.property).is_some_and(|t| t.keys.iter().any(|key| key.at == k.at))
        });
    }

    /// The tracks of their animation.
    pub fn tracks<'a>(&self, project: &'a Project) -> Option<&'a [Track]> {
        let anim = self.anim?;
        project.compositions.values().find_map(|c| c.animations.get(&anim)).map(|a| &a.tracks[..])
    }

    /// After an undo or redo of an animation that had the tracks `before`: if
    /// it changed them, a pick's time may be another key's now.
    pub fn stepped(&mut self, before: &[Track], project: &Project) {
        if self.tracks(project) != Some(before) {
            self.clear();
        }
    }

    /// The command that does `what` to them.
    pub fn command(&self, project: &Project, comp: CompId, what: KeyEdit) -> Result<Command, KeysError> {
        let anim = self.anim.ok_or(KeysError::Unchanged)?;
        let ease = match what {
            KeyEdit::Delete => return edit::remove_keys(project, comp, anim, &self.keys),
            KeyEdit::Hold => Ease::Hold,
            KeyEdit::Linear => Ease::Linear,
            KeyEdit::EaseIn => Ease::Preset(EasePreset::EaseIn),
            KeyEdit::EaseOut => Ease::Preset(EasePreset::EaseOut),
            KeyEdit::EaseInOut => Ease::Preset(EasePreset::EaseInOut),
        };
        edit::ease_keys(project, comp, anim, &self.keys, ease)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::Property;
    use backstage_core::sample::{self, ids::*};

    /// The ball's Y keys, all picked.
    fn picked(project: &Project) -> PickedKeys {
        let track = project.compositions[&BALL].animations[&BALL_BOUNCE].track(BALL_BODY, Property::Y);
        let keys = track.unwrap().keys.iter().map(|k| KeyAt::of(track.unwrap(), k.at)).collect();
        PickedKeys::new(BALL_BOUNCE, keys)
    }

    #[test]
    fn picked_keys_go_with_their_key_or_animation() {
        let mut project = sample::bounce();
        let all = picked(&project);
        let mut kept = all.clone();
        kept.retain(project.compositions.get(&BALL), Some(BALL_BOUNCE));
        assert_eq!(kept, all);
        kept.retain(project.compositions.get(&BALL), Some(BALL_SQUASH));
        assert!(kept.is_empty(), "another animation is shown");

        let first = *all.keys().first().unwrap();
        let one = PickedKeys::new(BALL_BOUNCE, BTreeSet::from([first]));
        one.command(&project, BALL, KeyEdit::Delete).unwrap().apply(&mut project).unwrap();
        let mut kept = all.clone();
        kept.retain(project.compositions.get(&BALL), Some(BALL_BOUNCE));
        assert_eq!(kept.keys().len(), all.keys().len() - 1);
        assert!(!kept.keys().contains(&first));
    }

    #[test]
    fn every_edit_is_listed_once_and_does_something() {
        let project = sample::bounce();
        let actions: BTreeSet<_> = items().map(|i| i.action).collect();
        assert_eq!(actions.len(), 6);
        assert!(actions.iter().all(|a| a.starts_with("win.")));
        for item in items() {
            // The bounce's keys have eases of their own, not all the same.
            assert!(picked(&project).command(&project, BALL, item.what).is_ok(), "{}", item.label);
        }
        let none = PickedKeys::default();
        assert_eq!(none.command(&project, BALL, KeyEdit::Hold), Err(KeysError::Unchanged));
    }

    #[test]
    fn undoing_a_move_picks_no_other_key_in_its_place() {
        let mut project = sample::bounce();
        let all = picked(&project);
        let first = *all.keys().first().unwrap();
        let second = *all.keys().iter().nth(1).unwrap();
        let one = BTreeSet::from([first]);
        // Onto the second key, which it replaces.
        let (command, moved) =
            edit::move_keys(&project, BALL, BALL_BOUNCE, &one, second.at - first.at).unwrap();
        let undo = command.apply(&mut project).unwrap();
        let mut keys = PickedKeys::new(BALL_BOUNCE, moved);
        let before = keys.tracks(&project).unwrap().to_vec();
        keys.stepped(&before, &project);
        assert!(!keys.is_empty(), "undoing something else keeps them");
        undo.apply(&mut project).unwrap();
        keys.stepped(&before, &project);
        assert!(keys.is_empty(), "the key there now was never picked");
    }
}
