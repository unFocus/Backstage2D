//! The Edit menu's Cut, Copy, Paste, Duplicate, Select All, stacking,
//! Group, Ungroup, and Make Composition commands (EP-26, EP-27, EP-31): their names and keys, and the editor's clipboard. What
//! they do to the document is in `backstage_edit`.

use crate::app::primary_accel;
use backstage_core::{AnimId, CompId, NodeId, Vec2};
use backstage_edit::{Clip, Cost, MadeIds, Restack};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrange {
    Cut,
    Copy,
    Paste,
    Duplicate,
    SelectAll,
    Restack(Restack),
    Group,
    Ungroup,
    MakeComposition,
}

/// A command as the Edit menu lists it.
pub struct Item {
    pub what: Arrange,
    pub label: &'static str,
    /// Its window action, with the `win.` prefix.
    pub action: &'static str,
    /// Its key, held with Ctrl (⌘ on macOS) unless `plain`, and with Shift
    /// too if `shift`.
    pub key: &'static str,
    pub plain: bool,
    pub shift: bool,
    /// What the key is called with Shift held, where Shift changes it.
    pub shifted: Option<&'static str>,
    /// What it does instead in a focused text field.
    pub in_text: Option<&'static str>,
}

const fn item(what: Arrange, label: &'static str, action: &'static str, key: &'static str) -> Item {
    Item { what, label, action, key, plain: false, shift: false, shifted: None, in_text: None }
}

impl Item {
    /// `key`, one of its own, with what's held.
    pub fn accel(&self, key: &str) -> String {
        if self.plain { key.to_owned() } else { primary_accel(self.shift, key) }
    }

    const fn plain(self) -> Self {
        Self { plain: true, ..self }
    }

    const fn in_text(self, action: &'static str) -> Self {
        Self { in_text: Some(action), ..self }
    }

    const fn with_shift(self, shifted: &'static str) -> Self {
        Self { shift: true, shifted: Some(shifted), ..self }
    }
}

/// The menu's sections.
pub const CLIPBOARD: [Item; 5] = [
    item(Arrange::Cut, "Cut", "win.cut", "x").in_text("clipboard.cut"),
    item(Arrange::Copy, "Copy", "win.copy", "c").in_text("clipboard.copy"),
    item(Arrange::Paste, "Paste", "win.paste", "v").in_text("clipboard.paste"),
    item(Arrange::Duplicate, "Duplicate", "win.duplicate", "d"),
    item(Arrange::SelectAll, "Select All", "win.select-all", "a").in_text("selection.select-all"),
];
pub const STACKING: [Item; 4] = [
    item(Arrange::Restack(Restack::ToFront), "Bring to Front", "win.bring-to-front", "bracketright")
        .with_shift("braceright"),
    item(Arrange::Restack(Restack::Forward), "Bring Forward", "win.bring-forward", "bracketright"),
    item(Arrange::Restack(Restack::Backward), "Send Backward", "win.send-backward", "bracketleft"),
    item(Arrange::Restack(Restack::ToBack), "Send to Back", "win.send-to-back", "bracketleft")
        .with_shift("braceleft"),
];

pub const GROUPING: [Item; 3] = [
    item(Arrange::Group, "Group", "win.group", "g"),
    item(Arrange::Ungroup, "Ungroup", "win.ungroup", "g").with_shift("G"),
    item(Arrange::MakeComposition, "Make Composition", "win.make-composition", "F8").plain(),
];

pub fn items() -> impl Iterator<Item = &'static Item> {
    CLIPBOARD.iter().chain(&STACKING).chain(&GROUPING)
}

pub fn made_ids() -> MadeIds {
    MadeIds { comp: CompId::new(), root: NodeId::new(), animation: AnimId::new(), instance: NodeId::new() }
}

/// How far each copy is from the last, in stage units along both axes.
pub const STEP: Vec2 = Vec2::splat(10.0);

/// What was last cut or copied. It's the editor's own, not the system's, and
/// lasts as long as its project is open: nodes name materials, assets, and
/// compositions another project doesn't have.
#[derive(Debug, Default)]
pub struct Clipboard {
    clip: Option<Clip>,
    /// Steps the next paste is moved by, so copies don't hide each other.
    steps: u16,
}

impl Clipboard {
    pub fn copied(&mut self, clip: Clip) {
        *self = Self { clip: Some(clip), steps: 1 };
    }

    /// The first paste goes back where they were cut from: nothing's there.
    pub fn cut(&mut self, clip: Clip) {
        *self = Self { clip: Some(clip), steps: 0 };
    }

    /// What to paste, and how far from where it was.
    pub fn next(&self) -> Option<(&Clip, Vec2)> {
        Some((self.clip.as_ref()?, STEP * f32::from(self.steps)))
    }

    /// Whether nothing was pasted since a cut, so the next paste undoes it.
    pub fn back_in_place(&self) -> bool {
        self.clip.is_some() && self.steps == 0
    }

    pub fn pasted(&mut self) {
        self.steps = self.steps.saturating_add(1);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn is_empty(&self) -> bool {
        self.clip.is_none()
    }
}

pub fn restacked(how: Restack) -> &'static str {
    match how {
        Restack::Forward => "Brought forward",
        Restack::Backward => "Sent backward",
        Restack::ToFront => "Brought to the front",
        Restack::ToBack => "Sent to the back",
    }
}

/// `verb` ("Ungrouped"), and what it cost.
pub fn regrouped(verb: &str, cost: Option<Cost>) -> String {
    match cost {
        None => verb.to_owned(),
        Some(Cost::Look) => format!("{verb}: some look different in there"),
        Some(Cost::Motion) => format!("{verb}: some animation is gone"),
        Some(Cost::Group) => format!("{verb}: its animation is gone"),
    }
}

/// `verb` ("Copied"), and how many if several.
pub fn said(verb: &str, count: usize) -> String {
    if count == 1 { verb.to_owned() } else { format!("{verb} {count} items") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::Time;
    use backstage_core::sample::{self, ids::*};
    use backstage_edit::{At, copy_nodes};
    use std::collections::BTreeSet;

    fn clip(node: NodeId) -> Clip {
        copy_nodes(&sample::bounce(), STAGE, &At { anim: None, clock: Time::ZERO }, &[node]).unwrap()
    }

    #[test]
    fn each_paste_is_a_step_further_and_a_cut_goes_back_in_place() {
        let mut clipboard = Clipboard::default();
        assert!(clipboard.is_empty() && clipboard.next().is_none());
        let pastes = |clipboard: &mut Clipboard| {
            [(); 3].map(|()| {
                let offset = clipboard.next().unwrap().1;
                clipboard.pasted();
                offset.x
            })
        };
        clipboard.copied(clip(EYES));
        assert_eq!(pastes(&mut clipboard), [10.0, 20.0, 30.0]);
        assert!(!clipboard.back_in_place());
        clipboard.cut(clip(GROUND));
        assert!(clipboard.back_in_place());
        assert_eq!(pastes(&mut clipboard), [0.0, 10.0, 20.0]);
        assert!(!clipboard.back_in_place());
        assert_eq!(clipboard.next().unwrap().0, &clip(GROUND));
        clipboard.clear();
        assert!(clipboard.is_empty());
    }

    #[test]
    fn every_command_has_its_own_action_and_key() {
        let actions: BTreeSet<_> = items().map(|i| i.action).collect();
        let keys: BTreeSet<_> = items().map(|i| (i.key, i.shift)).collect();
        assert_eq!((actions.len(), keys.len()), (12, 12));
        assert!(actions.iter().all(|a| a.starts_with("win.")));
    }
}
