//! The edited composition's node tree as rows, shared by the timeline's
//! outliner and its keys so both always show the same rows. Which nodes are
//! expanded is editor session state, not part of the document.

use backstage_core::{Animation, CompId, Composition, NodeFlags, NodeId, NodeKind, Property, editor};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq)]
pub struct TreeRow {
    pub node: NodeId,
    /// A row for one of the node's keyed properties, under the node's own.
    pub property: Option<Property>,
    pub name: String,
    /// 0 for the root node's children.
    pub depth: usize,
    /// Has children of its own. (An instance's content is another
    /// composition; entering it is a separate step.)
    pub has_children: bool,
    /// Has children or keyed properties to show, so it gets an expander.
    pub expands: bool,
    pub expanded: bool,
    /// Whether it's a group, which nodes can be dropped on.
    pub group: bool,
    /// The node's own hide/lock/outline flags.
    pub flags: NodeFlags,
    /// Those combined with its ancestors' (what actually applies).
    pub effective: NodeFlags,
    /// For an instance, the composition it shows (double-click enters it).
    pub enters: Option<CompId>,
}

/// The rows to show: depth first below the root node, the last child first,
/// so what's in front is at the top. Only expanded nodes are descended into.
/// IDs in `expanded` that aren't in
/// the composition are ignored. An expanded node's properties that `anim`
/// keys come first, a row each.
pub fn visible_rows(
    comp: &Composition,
    anim: Option<&Animation>,
    expanded: &BTreeSet<NodeId>,
) -> Vec<TreeRow> {
    let mut keyed: BTreeMap<NodeId, BTreeSet<Property>> = BTreeMap::new();
    for track in anim.iter().flat_map(|a| &a.tracks) {
        keyed.entry(track.node).or_default().insert(track.property);
    }
    let effective = editor::effective(comp);
    let mut rows = Vec::new();
    let mut stack: Vec<(NodeId, usize)> =
        comp.root_node().map(|root| root.children.iter().map(|&c| (c, 0)).collect()).unwrap_or_default();
    while let Some((id, depth)) = stack.pop() {
        let Some(node) = comp.nodes.get(&id) else { continue };
        let has_children = !node.children.is_empty();
        let expands = has_children || keyed.contains_key(&id);
        let open = expands && expanded.contains(&id);
        let row = TreeRow {
            node: id,
            property: None,
            name: node.name.clone(),
            depth,
            has_children,
            expands,
            expanded: open,
            group: matches!(node.kind, NodeKind::Group),
            flags: node.editor,
            effective: effective.get(&id).copied().unwrap_or_default(),
            enters: match &node.kind {
                NodeKind::Instance(i) => Some(i.comp),
                _ => None,
            },
        };
        let properties = keyed.get(&id).filter(|_| open).into_iter().flatten().map(|&property| TreeRow {
            property: Some(property),
            name: crate::properties::label_of(property).trim_end_matches(" °").to_owned(),
            depth: depth + 1,
            has_children: false,
            expands: false,
            expanded: false,
            enters: None,
            ..row.clone()
        });
        let properties: Vec<TreeRow> = properties.collect();
        rows.push(row);
        rows.extend(properties);
        if open {
            stack.extend(node.children.iter().map(|&c| (c, depth + 1)));
        }
    }
    rows
}

/// Every node with children: what a document starts with expanded. The others
/// start with their keyed properties folded away.
pub fn expandable(comp: &Composition) -> BTreeSet<NodeId> {
    comp.nodes
        .iter()
        .filter(|(id, n)| **id != comp.root && !n.children.is_empty())
        .map(|(id, _)| *id)
        .collect()
}

/// `node` and all its descendants.
pub fn subtree(comp: &Composition, node: NodeId) -> BTreeSet<NodeId> {
    let mut out = BTreeSet::new();
    let mut stack = vec![node];
    while let Some(id) = stack.pop() {
        if out.insert(id)
            && let Some(n) = comp.nodes.get(&id)
        {
            stack.extend(&n.children);
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{Node, NodeKind, Project, Track};

    pub const GROUP: NodeId = NodeId::from_raw(0x5747_1999);

    /// The sample with `ground` and `eyes` moved into a new group `scenery`,
    /// which takes `ground`'s place.
    pub fn grouped() -> Project {
        let mut project = sample::bounce();
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.insert(GROUP, Node::new("scenery", NodeKind::Group).with_children(vec![GROUND, EYES]));
        let root = stage.nodes.get_mut(&STAGE_ROOT).unwrap();
        root.children = vec![GROUP, FREE_BALL, SYNCED_BALL];
        project.validate().unwrap();
        project
    }

    fn summary(rows: &[TreeRow]) -> Vec<(NodeId, usize, bool, bool)> {
        rows.iter().map(|r| (r.node, r.depth, r.has_children, r.expanded)).collect()
    }

    #[test]
    fn the_samples_top_level_nodes_have_no_expanders() {
        let project = sample::bounce();
        let comp = &project.compositions[&STAGE];
        let rows = visible_rows(comp, None, &expandable(comp));
        assert_eq!(
            summary(&rows),
            [
                (SYNCED_BALL, 0, false, false),
                (FREE_BALL, 0, false, false),
                (EYES, 0, false, false),
                (GROUND, 0, false, false)
            ],
            "instances have content, but no children of their own"
        );
        assert_eq!(rows[3].name, "ground");
        assert_eq!(rows[3].enters, None);
        assert_eq!(rows.iter().find(|r| r.node == FREE_BALL).unwrap().enters, Some(BALL));
        assert!(expandable(comp).is_empty());
    }

    #[test]
    fn groups_expand_and_collapse() {
        let project = grouped();
        let comp = &project.compositions[&STAGE];
        assert_eq!(expandable(comp), BTreeSet::from([GROUP]));

        let open = visible_rows(comp, None, &BTreeSet::from([GROUP]));
        assert_eq!(
            summary(&open),
            [
                (SYNCED_BALL, 0, false, false),
                (FREE_BALL, 0, false, false),
                (GROUP, 0, true, true),
                (EYES, 1, false, false),
                (GROUND, 1, false, false)
            ]
        );
        let closed = visible_rows(comp, None, &BTreeSet::new());
        assert_eq!(
            summary(&closed),
            [(SYNCED_BALL, 0, false, false), (FREE_BALL, 0, false, false), (GROUP, 0, true, false)]
        );
        let stale = BTreeSet::from([GROUP, NodeId::from_raw(1), GROUND]);
        assert_eq!(visible_rows(comp, None, &stale), open, "unknown or childless IDs change nothing");
    }

    #[test]
    fn an_expanded_nodes_keyed_properties_have_rows() {
        let mut project = grouped();
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        let animation = stage.animations.get_mut(&STAGE_MAIN).unwrap();
        animation.tracks.push(Track { node: GROUP, property: Property::Opacity, keys: Vec::new() });
        animation.tracks.push(Track { node: GROUP, property: Property::Y, keys: Vec::new() });
        let comp = &project.compositions[&STAGE];
        let rows = |expanded: &[NodeId]| -> Vec<(NodeId, Option<Property>, usize, bool)> {
            visible_rows(comp, comp.animations.get(&STAGE_MAIN), &expanded.iter().copied().collect())
                .iter()
                .map(|r| (r.node, r.property, r.depth, r.expands))
                .collect()
        };
        assert_eq!(
            rows(&[GROUP, SYNCED_BALL, FREE_BALL]),
            [
                (SYNCED_BALL, None, 0, true),
                (SYNCED_BALL, Some(Property::X), 1, false),
                (FREE_BALL, None, 0, false),
                (GROUP, None, 0, true),
                (GROUP, Some(Property::Y), 1, false),
                (GROUP, Some(Property::Opacity), 1, false),
                (EYES, None, 1, false),
                (GROUND, None, 1, false),
            ],
            "a group's come before its children"
        );
        assert_eq!(
            rows(&[]),
            [(SYNCED_BALL, None, 0, true), (FREE_BALL, None, 0, false), (GROUP, None, 0, true)],
            "folded, they can still be opened"
        );
        assert!(!expandable(comp).contains(&SYNCED_BALL), "only what has children starts open");
    }

    #[test]
    fn rows_carry_own_and_inherited_flags() {
        let mut project = grouped();
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.get_mut(&GROUP).unwrap().editor.locked = true;
        let comp = &project.compositions[&STAGE];
        let rows = visible_rows(comp, None, &BTreeSet::from([GROUP]));
        let ground = rows.iter().find(|r| r.node == GROUND).unwrap();
        assert!(!ground.flags.locked && ground.effective.locked, "inherited from the group");
        let ball = rows.iter().find(|r| r.node == FREE_BALL).unwrap();
        assert_eq!(ball.effective, NodeFlags::default());
    }

    #[test]
    fn subtrees_include_the_node_and_its_descendants() {
        let project = grouped();
        let comp = &project.compositions[&STAGE];
        assert_eq!(subtree(comp, GROUP), BTreeSet::from([GROUP, GROUND, EYES]));
        assert_eq!(subtree(comp, FREE_BALL), BTreeSet::from([FREE_BALL]));
    }
}
