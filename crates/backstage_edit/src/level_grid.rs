//! Pure level-grid stamping and erasing helpers.
//!
//! Used by the stage's Grid tool and the editor's level-layout overlays so
//! cell coordinates, names, grouping, and commands agree everywhere.

use crate::arrange::shows;
use crate::command::Command;
use crate::compositions::CompositionError;
use crate::edit::{At, batch, remove_nodes};
use backstage_core::animation::Property;
use backstage_core::editor;
use backstage_core::eval::local_matrix;
use backstage_core::geom::Vec2;
use backstage_core::id::{CompId, NodeId};
use backstage_core::node::{Instance, Node, NodeKind, Props, TimeMode};
use backstage_core::project::{Composition, LevelGrid, Project};
use glam::Affine2;

/// Splits a comma-separated tag list, trims whitespace, drops empty entries,
/// and deduplicates while preserving first-seen order.
pub fn normalize_tags(raw: &str) -> Vec<String> {
    let mut out = Vec::new();
    for part in raw.split(',') {
        let tag = part.trim();
        if !tag.is_empty() && !out.iter().any(|existing: &String| existing == tag) {
            out.push(tag.to_owned());
        }
    }
    out
}

/// Grid cell `(col, row)` containing stage position `pos`, or `None` if the
/// grid or position has non-finite values, a non-positive cell size, or
/// coordinates outside `i32` range.
pub fn cell_at(grid: &LevelGrid, pos: Vec2) -> Option<(i32, i32)> {
    if !pos.x.is_finite()
        || !pos.y.is_finite()
        || !grid.origin_x.is_finite()
        || !grid.origin_y.is_finite()
        || !grid.cell_w.is_finite()
        || !grid.cell_h.is_finite()
        || grid.cell_w <= 0.0
        || grid.cell_h <= 0.0
    {
        return None;
    }
    let col = ((pos.x - grid.origin_x) / grid.cell_w).floor();
    let row = ((pos.y - grid.origin_y) / grid.cell_h).floor();
    let fits = |q: f32| q.is_finite() && q >= i32::MIN as f32 && q <= i32::MAX as f32;
    (fits(col) && fits(row)).then_some((col as i32, row as i32))
}

/// Center of cell `(col, row)` in composition/stage coordinates.
pub fn cell_center(grid: &LevelGrid, col: i32, row: i32) -> Vec2 {
    Vec2::new(
        grid.origin_x + (col as f32 + 0.5) * grid.cell_w,
        grid.origin_y + (row as f32 + 0.5) * grid.cell_h,
    )
}

/// `(top_left, size)` of cell `(col, row)` in composition/stage coordinates.
pub fn cell_rect(grid: &LevelGrid, col: i32, row: i32) -> (Vec2, Vec2) {
    (
        Vec2::new(grid.origin_x + col as f32 * grid.cell_w, grid.origin_y + row as f32 * grid.cell_h),
        Vec2::new(grid.cell_w, grid.cell_h),
    )
}

/// Deterministic node name for a stamped instance at `(row, col)`.
pub fn cell_name(grid: &LevelGrid, comp_name: &str, row: i32, col: i32) -> String {
    let prefix = grid.prefix.trim();
    let stem = if prefix.is_empty() { comp_name } else { prefix };
    format!("{stem} {row}-{col}")
}

/// Target parent node in `comp` for stamped grid instances: `comp.root` when
/// `grid.group` is blank, or an existing `Group` child of `comp.root` named
/// `grid.group.trim()`. Returns `None` if a named group needs to be created.
pub fn target_parent(comp: &Composition, grid: &LevelGrid) -> Option<NodeId> {
    let group = grid.group.trim();
    if group.is_empty() {
        return Some(comp.root);
    }
    let root = comp.nodes.get(&comp.root)?;
    root.children.iter().copied().find(|id| {
        comp.nodes.get(id).is_some_and(|node| node.name == group && matches!(node.kind, NodeKind::Group))
    })
}

/// Composition-space transform of `parent` (`comp.root` or a direct child
/// group) at playhead `at`.
pub fn parent_to_comp(comp: &Composition, at: &At, parent: Option<NodeId>) -> Option<Affine2> {
    let root_mat = local_matrix(&at.props(comp, comp.root)?.transform);
    let group_mat = match parent {
        Some(id) if id != comp.root => local_matrix(&at.props(comp, id)?.transform),
        _ => Affine2::IDENTITY,
    };
    Some(root_mat * group_mat)
}

/// Whether `name` is one [`cell_name`] gives, whatever the prefix and cell, or
/// a copy's of one (`"tile 2-1 2"`).
fn is_cell_name(name: &str) -> bool {
    let cell = |name: &str| {
        let Some((stem, cell)) = name.rsplit_once(' ') else { return false };
        // The row's own minus sign isn't the separator.
        let split = cell.char_indices().skip(1).find(|&(_, c)| c == '-').map(|(at, _)| at);
        !stem.is_empty()
            && split
                .is_some_and(|at| cell[..at].parse::<i32>().is_ok() && cell[at + 1..].parse::<i32>().is_ok())
    };
    cell(name) || name.rsplit_once(' ').is_some_and(|(of, copy)| copy.parse::<u32>().is_ok() && cell(of))
}

/// The tiles among `parent`'s direct children whose evaluated position at `at`
/// lands in cell `(col, row)` of `grid` in composition space, with their
/// indices, in order. A named group is the tiles' own, so there every instance
/// is one. The root also holds the background, the ball, and the like, so
/// there only those named as the painter names them are.
pub fn tiles_in_cell(
    comp: &Composition,
    at: &At,
    parent: NodeId,
    grid: &LevelGrid,
    col: i32,
    row: i32,
) -> Vec<(usize, NodeId)> {
    let Some(to_comp) = parent_to_comp(comp, at, Some(parent)).filter(|m| m.inverse().is_finite()) else {
        return Vec::new();
    };
    let Some(parent_node) = comp.nodes.get(&parent) else { return Vec::new() };
    let in_cell = |id: NodeId| {
        let node = comp.nodes.get(&id)?;
        if !matches!(node.kind, NodeKind::Instance(_)) || (parent == comp.root && !is_cell_name(&node.name)) {
            return None;
        }
        let position = to_comp.transform_point2(at.props(comp, id)?.transform.position);
        (cell_at(grid, position) == Some((col, row))).then_some(())
    };
    let children = parent_node.children.iter().copied().enumerate();
    children.filter(|&(_, id)| in_cell(id).is_some()).collect()
}

/// The first of [`tiles_in_cell`].
pub fn instance_in_cell(
    comp: &Composition,
    at: &At,
    parent: NodeId,
    grid: &LevelGrid,
    col: i32,
    row: i32,
) -> Option<(usize, NodeId)> {
    tiles_in_cell(comp, at, parent, grid, col, row).into_iter().next()
}

/// What makes `id`, a tile of the composition being painted, the one a stamp
/// would leave at `center` (in its parent's space), keeping all else about it:
/// its animation, transform, playback, and flags. One whose position is
/// animated stays where it is.
fn retouch(
    into: &Composition,
    comp: CompId,
    id: NodeId,
    name: &str,
    tags: &[String],
    center: Vec2,
) -> Vec<Command> {
    /// Far less than shows, and more than rounding moves a tile.
    const CENTERED: f32 = 1e-3;
    let node = &into.nodes[&id];
    let mut commands = Vec::new();
    if node.name != name {
        commands.push(Command::RenameNode { comp, node: id, name: name.to_owned() });
    }
    if node.tags != tags {
        commands.push(Command::SetNodeTags { comp, node: id, tags: tags.to_vec() });
    }
    let moves = into.animations.values().flat_map(|a| &a.tracks);
    let moves = moves.filter(|t| t.node == id).any(|t| matches!(t.property, Property::X | Property::Y));
    let off = (node.rest.transform.position - center).abs().max_element();
    if !moves && off > CENTERED * center.abs().max_element().max(1.0) {
        let mut rest = node.rest;
        rest.transform.position = center;
        commands.push(Command::SetRest { comp, node: id, rest });
    }
    commands
}

/// Builds a command to stamp an instance of `placed` into cell `(col, row)` of
/// `comp` at playhead `at`. One of the same composition already there is kept,
/// and takes the brush's tags, name, and place; any other tiles in the cell go.
/// Returns `Ok(None)` if that changes nothing, or if the target parent, root
/// (when auto-creating a group), or a tile in the cell is effectively locked.
#[allow(clippy::too_many_arguments)]
pub fn paint_cell(
    project: &Project,
    comp: CompId,
    at: &At,
    grid: &LevelGrid,
    col: i32,
    row: i32,
    placed: CompId,
    tags: &[String],
    node_id: NodeId,
    group_id: Option<NodeId>,
) -> Result<Option<Command>, CompositionError> {
    use CompositionError::{Flat, InsideItself, Unchanged};

    let placed_comp = project.compositions.get(&placed).ok_or(Unchanged)?;
    let into = project.compositions.get(&comp).ok_or(Unchanged)?;
    if shows(project, placed, comp) {
        return Err(InsideItself(placed_comp.name.clone()));
    }
    if into.nodes.contains_key(&node_id) {
        return Err(Unchanged);
    }

    let existing_parent = target_parent(into, grid);
    let flags = editor::effective(into);
    if flags.get(&existing_parent.unwrap_or(into.root)).is_some_and(|f| f.locked) {
        return Ok(None);
    }

    let to_comp = parent_to_comp(into, at, existing_parent).ok_or(Unchanged)?;
    let inv = to_comp.inverse();
    let local_center = inv.transform_point2(cell_center(grid, col, row));
    if !inv.is_finite() || !local_center.is_finite() {
        return Err(Flat);
    }
    let expected_name = cell_name(grid, &placed_comp.name, row, col);

    let mut commands = Vec::new();
    let parent = match existing_parent {
        Some(parent) => parent,
        None => {
            let gid = group_id.ok_or(Unchanged)?;
            if gid == node_id || into.nodes.contains_key(&gid) {
                return Err(Unchanged);
            }
            let root_len = into.nodes.get(&into.root).ok_or(Unchanged)?.children.len();
            commands.push(Command::AddNode {
                comp,
                parent: into.root,
                index: root_len,
                id: gid,
                node: Box::new(Node::new(grid.group.trim(), NodeKind::Group)),
            });
            gid
        }
    };

    let insert_index = if existing_parent.is_some() {
        let tiles = tiles_in_cell(into, at, parent, grid, col, row);
        if tiles.iter().any(|(_, id)| flags.get(id).is_some_and(|f| f.locked)) {
            return Ok(None);
        }
        let same = |id: &NodeId| matches!(&into.nodes[id].kind, NodeKind::Instance(i) if i.comp == placed);
        let kept = tiles.iter().map(|&(_, id)| id).find(same);
        let gone = tiles.iter().filter(|&&(_, id)| Some(id) != kept);
        commands.extend(gone.map(|&(_, node)| Command::RemoveNode { comp, node }));
        if let Some(kept) = kept {
            commands.extend(retouch(into, comp, kept, &expected_name, tags, local_center));
            return Ok(batch(commands));
        }
        // The first one's place: those removed after it don't shift it.
        match tiles.first() {
            Some(&(index, _)) => index,
            None => into.nodes.get(&parent).ok_or(Unchanged)?.children.len(),
        }
    } else {
        0
    };

    let mut node = Node::new(
        expected_name,
        NodeKind::Instance(Instance::new(placed, TimeMode::Free { animation: None })),
    );
    node.rest = Props::at(local_center.x, local_center.y);
    node.tags = tags.to_vec();
    commands.push(Command::AddNode { comp, parent, index: insert_index, id: node_id, node: Box::new(node) });

    Ok(batch(commands))
}

/// Builds a command to remove every unlocked tile in cell `(col, row)` of `comp` at
/// playhead `at`, or `None` if there is none, the named group does not exist,
/// or the target parent is effectively locked.
pub fn erase_cell(
    project: &Project,
    comp: CompId,
    at: &At,
    grid: &LevelGrid,
    col: i32,
    row: i32,
) -> Option<Command> {
    let into = project.compositions.get(&comp)?;
    let parent = target_parent(into, grid)?;
    let flags = editor::effective(into);
    if flags.get(&parent).is_some_and(|f| f.locked) {
        return None;
    }
    let tiles: Vec<_> =
        tiles_in_cell(into, at, parent, grid, col, row).into_iter().map(|(_, id)| id).collect();
    remove_nodes(project, comp, &tiles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, Entry};
    use backstage_core::animation::{Animation, Ease, Key, LoopMode, Track, Value};
    use backstage_core::id::AnimId;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::time::Time;

    const TILE_NODE: NodeId = NodeId::from_raw(0x00dd_0001);
    const TILE_NODE_2: NodeId = NodeId::from_raw(0x00dd_0002);
    const GROUP_NODE: NodeId = NodeId::from_raw(0x00dd_0100);
    const AT_ZERO: At = At { anim: None, clock: Time::ZERO };

    fn grid_with(prefix: &str, group: &str) -> LevelGrid {
        LevelGrid {
            cell_w: 32.0,
            cell_h: 16.0,
            origin_x: 10.0,
            origin_y: 20.0,
            prefix: prefix.into(),
            group: group.into(),
        }
    }

    #[test]
    fn normalize_tags_trims_drops_empty_and_deduplicates_in_order() {
        assert_eq!(normalize_tags(""), Vec::<String>::new());
        assert_eq!(normalize_tags("  , , \t "), Vec::<String>::new());
        assert_eq!(
            normalize_tags(" solid , enemy, solid ,  hazard, enemy , "),
            vec!["solid", "enemy", "hazard"]
        );
    }

    #[test]
    fn cell_math_handles_origins_negatives_and_invalid_sizes() {
        let g = grid_with("tile", "");
        assert_eq!(cell_at(&g, Vec2::new(10.0, 20.0)), Some((0, 0)));
        assert_eq!(cell_at(&g, Vec2::new(41.9, 35.9)), Some((0, 0)));
        assert_eq!(cell_at(&g, Vec2::new(42.0, 36.0)), Some((1, 1)));
        assert_eq!(cell_at(&g, Vec2::new(9.9, 19.9)), Some((-1, -1)));

        assert_eq!(cell_center(&g, 0, 0), Vec2::new(26.0, 28.0));
        assert_eq!(cell_center(&g, -1, 2), Vec2::new(-6.0, 60.0));
        assert_eq!(cell_rect(&g, 1, 2), (Vec2::new(42.0, 52.0), Vec2::new(32.0, 16.0)));

        let zero_w = LevelGrid { cell_w: 0.0, ..g.clone() };
        let neg_h = LevelGrid { cell_h: -16.0, ..g.clone() };
        assert_eq!(cell_at(&zero_w, Vec2::ZERO), None);
        assert_eq!(cell_at(&neg_h, Vec2::ZERO), None);

        assert_eq!(cell_name(&grid_with(" brick ", ""), "Ball", 3, -2), "brick 3--2");
        assert_eq!(cell_name(&grid_with("  ", ""), "Ball", 3, 2), "Ball 3-2");
    }

    #[test]
    fn cell_at_rejects_non_finite_and_out_of_range_coordinates() {
        let g = grid_with("tile", "");
        for bad_pos in [
            Vec2::new(f32::NAN, 0.0),
            Vec2::new(0.0, f32::NAN),
            Vec2::new(f32::INFINITY, 0.0),
            Vec2::new(0.0, f32::NEG_INFINITY),
            Vec2::new(1e20, 0.0),
            Vec2::new(0.0, -1e20),
        ] {
            assert_eq!(cell_at(&g, bad_pos), None, "pos {bad_pos:?}");
        }
        for bad_grid in [
            LevelGrid { cell_w: f32::NAN, ..g.clone() },
            LevelGrid { cell_h: f32::INFINITY, ..g.clone() },
            LevelGrid { origin_x: f32::NAN, ..g.clone() },
            LevelGrid { origin_y: f32::NEG_INFINITY, ..g.clone() },
            LevelGrid { origin_x: -f32::MAX, ..g.clone() },
        ] {
            assert_eq!(cell_at(&bad_grid, Vec2::new(f32::MAX, 0.0)), None);
        }
    }

    #[test]
    fn target_parent_and_instance_in_cell_respect_groups_and_cell_bounds() {
        let mut p = sample::bounce();
        let g_no_group = grid_with("tile", "  ");
        assert_eq!(target_parent(&p.compositions[&STAGE], &g_no_group), Some(STAGE_ROOT));

        let g_named = grid_with("tile", " Tiles ");
        assert_eq!(target_parent(&p.compositions[&STAGE], &g_named), None);

        // A non-group child with the same name doesn't match target_parent.
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.insert(TILE_NODE, Node::new("Tiles", NodeKind::Mask));
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(TILE_NODE);
        assert_eq!(target_parent(stage, &g_named), None);

        // A Group child with that name does match.
        stage.nodes.insert(GROUP_NODE, Node::new("Tiles", NodeKind::Group));
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(GROUP_NODE);
        assert_eq!(target_parent(stage, &g_named), Some(GROUP_NODE));

        // Occupancy matches by composition-space cell bounds [10..42) x [20..36).
        let mut inst =
            Node::new("t", NodeKind::Instance(Instance::new(BALL, TimeMode::Free { animation: None })));
        inst.rest = Props::at(10.5, 35.5);
        stage.nodes.insert(TILE_NODE_2, inst);
        stage.nodes.get_mut(&GROUP_NODE).unwrap().children.push(TILE_NODE_2);

        assert_eq!(instance_in_cell(stage, &AT_ZERO, GROUP_NODE, &g_named, 0, 0), Some((0, TILE_NODE_2)));
        assert_eq!(instance_in_cell(stage, &AT_ZERO, GROUP_NODE, &g_named, 1, 0), None);
        assert_eq!(instance_in_cell(stage, &AT_ZERO, GROUP_NODE, &g_named, 0, 1), None);
    }

    #[test]
    fn paint_replace_noop_and_erase_work_with_document_undo_redo() {
        let p = sample::bounce();
        let grid = grid_with("tile", "");
        let tags = vec!["solid".to_owned(), "floor".to_owned()];

        let mut doc = Document::new(p.clone());
        let cmd = paint_cell(doc.project(), STAGE, &AT_ZERO, &grid, 1, 2, BALL, &tags, TILE_NODE, None)
            .unwrap()
            .unwrap();
        assert!(matches!(cmd, Command::AddNode { .. }));
        doc.apply(&Entry::Do(cmd)).unwrap();

        let placed = &doc.project().compositions[&STAGE].nodes[&TILE_NODE];
        assert_eq!(placed.name, "tile 2-1");
        assert_eq!(placed.tags, tags);
        assert_eq!(placed.rest.transform.position, cell_center(&grid, 1, 2));

        // Identical paint is a no-op.
        let noop =
            paint_cell(doc.project(), STAGE, &AT_ZERO, &grid, 1, 2, BALL, &tags, TILE_NODE_2, None).unwrap();
        assert_eq!(noop, None);

        // Changing tags or comp replaces at the same child index.
        let idx_before = doc.project().compositions[&STAGE].nodes[&STAGE_ROOT]
            .children
            .iter()
            .position(|&id| id == TILE_NODE)
            .unwrap();
        let new_tags = vec!["hazard".to_owned()];
        let replace_cmd =
            paint_cell(doc.project(), STAGE, &AT_ZERO, &grid, 1, 2, BLINKER, &new_tags, TILE_NODE_2, None)
                .unwrap()
                .unwrap();
        assert!(matches!(replace_cmd, Command::Batch(_)));
        doc.apply(&Entry::Do(replace_cmd)).unwrap();

        let stage = &doc.project().compositions[&STAGE];
        assert!(!stage.nodes.contains_key(&TILE_NODE));
        assert_eq!(stage.nodes[&STAGE_ROOT].children[idx_before], TILE_NODE_2);
        let replaced = &stage.nodes[&TILE_NODE_2];
        assert_eq!(replaced.tags, new_tags);
        assert_eq!(
            replaced.kind,
            NodeKind::Instance(Instance::new(BLINKER, TimeMode::Free { animation: None }))
        );

        // Erase removes it.
        let erase_cmd = erase_cell(doc.project(), STAGE, &AT_ZERO, &grid, 1, 2).unwrap();
        doc.apply(&Entry::Do(erase_cmd)).unwrap();
        assert!(!doc.project().compositions[&STAGE].nodes.contains_key(&TILE_NODE_2));
        assert_eq!(erase_cell(doc.project(), STAGE, &AT_ZERO, &grid, 1, 2), None);

        // Undo everything back to original, then redo back to erased.
        doc.apply(&Entry::Undo).unwrap();
        assert!(doc.project().compositions[&STAGE].nodes.contains_key(&TILE_NODE_2));
        doc.apply(&Entry::Undo).unwrap();
        assert!(doc.project().compositions[&STAGE].nodes.contains_key(&TILE_NODE));
        doc.apply(&Entry::Undo).unwrap();
        assert_eq!(doc.project(), &p);

        doc.apply(&Entry::Redo).unwrap();
        doc.apply(&Entry::Redo).unwrap();
        doc.apply(&Entry::Redo).unwrap();
        assert!(!doc.project().compositions[&STAGE].nodes.contains_key(&TILE_NODE_2));
    }

    #[test]
    fn paint_auto_creates_named_group_and_handles_missing_group_id() {
        let mut p = sample::bounce();
        let grid = grid_with("", "Level");

        // Missing group_id returns an error when group needs creation.
        assert_eq!(
            paint_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0, BALL, &[], TILE_NODE, None),
            Err(CompositionError::Unchanged)
        );

        let cmd = paint_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0, BALL, &[], TILE_NODE, Some(GROUP_NODE))
            .unwrap()
            .unwrap();
        cmd.apply(&mut p).unwrap();
        p.validate().unwrap();

        let stage = &p.compositions[&STAGE];
        let group = &stage.nodes[&GROUP_NODE];
        assert_eq!(group.name, "Level");
        assert_eq!(group.kind, NodeKind::Group);
        assert_eq!(group.children, vec![TILE_NODE]);
        assert_eq!(stage.nodes[&TILE_NODE].name, "Ball 0-0");

        // Subsequent paint in the same group reuses it without needing group_id.
        let cmd2 =
            paint_cell(&p, STAGE, &AT_ZERO, &grid, 1, 0, BALL, &[], TILE_NODE_2, None).unwrap().unwrap();
        assert!(matches!(cmd2, Command::AddNode { parent, .. } if parent == GROUP_NODE));
        cmd2.apply(&mut p).unwrap();
        assert_eq!(p.compositions[&STAGE].nodes[&GROUP_NODE].children, vec![TILE_NODE, TILE_NODE_2]);
    }

    #[test]
    fn paint_refuses_recursion_and_inverts_parent_transforms() {
        let mut p = sample::bounce();
        let grid = grid_with("tile", "Level");

        assert_eq!(
            paint_cell(&p, BALL, &AT_ZERO, &grid, 0, 0, BALL, &[], TILE_NODE, Some(GROUP_NODE)),
            Err(CompositionError::InsideItself("Ball".into()))
        );
        assert_eq!(
            paint_cell(&p, BALL, &AT_ZERO, &grid, 0, 0, STAGE, &[], TILE_NODE, Some(GROUP_NODE)),
            Err(CompositionError::InsideItself("Stage".into()))
        );

        // Transformed root + transformed group are inverted into parent-local coords.
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().rest.transform.scale = Vec2::splat(2.0);
        let mut grp = Node::new("Level", NodeKind::Group);
        grp.rest = Props::at(5.0, 10.0);
        stage.nodes.insert(GROUP_NODE, grp);
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(GROUP_NODE);

        let cmd = paint_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0, BALL, &[], TILE_NODE, None).unwrap().unwrap();
        cmd.apply(&mut p).unwrap();
        // cell_center(0, 0) = (26, 28); root scale 2 -> (13, 14); group offset (5, 10) -> (8, 4).
        let pos = p.compositions[&STAGE].nodes[&TILE_NODE].rest.transform.position;
        assert!((pos - Vec2::new(8.0, 4.0)).length() < 1e-4, "got {pos:?}");
        assert!(erase_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0).is_some());

        // Singular parent transform returns Flat.
        p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&STAGE_ROOT).unwrap().rest.transform.scale =
            Vec2::ZERO;
        assert_eq!(
            paint_cell(&p, STAGE, &AT_ZERO, &grid, 1, 0, BALL, &[], TILE_NODE_2, None),
            Err(CompositionError::Flat)
        );
        assert_eq!(erase_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0), None);
    }

    #[test]
    fn large_parent_scale_does_not_collide_adjacent_cells() {
        let mut p = sample::bounce();
        let grid = grid_with("tile", "Level");
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        let mut grp = Node::new("Level", NodeKind::Group);
        grp.rest.transform.scale = Vec2::splat(128.0);
        stage.nodes.insert(GROUP_NODE, grp);
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(GROUP_NODE);

        // In parent-local space, adjacent 32px cells are only 0.25 units apart.
        // Painting (0, 0) then (1, 0) must keep both instances rather than replacing (0, 0).
        let cmd0 = paint_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0, BALL, &[], TILE_NODE, None).unwrap().unwrap();
        cmd0.apply(&mut p).unwrap();
        let cmd1 =
            paint_cell(&p, STAGE, &AT_ZERO, &grid, 1, 0, BLINKER, &[], TILE_NODE_2, None).unwrap().unwrap();
        cmd1.apply(&mut p).unwrap();

        let stage = &p.compositions[&STAGE];
        assert!(stage.nodes.contains_key(&TILE_NODE));
        assert!(stage.nodes.contains_key(&TILE_NODE_2));
        assert_eq!(instance_in_cell(stage, &AT_ZERO, GROUP_NODE, &grid, 0, 0), Some((0, TILE_NODE)));
        assert_eq!(instance_in_cell(stage, &AT_ZERO, GROUP_NODE, &grid, 1, 0), Some((1, TILE_NODE_2)));
    }

    #[test]
    fn animated_parent_group_places_and_erases_at_playhead() {
        let mut p = sample::bounce();
        let grid = grid_with("tile", "Level");
        let anim_id = AnimId::from_raw(0x00aa_0001);
        let at_half = At { anim: Some(anim_id), clock: Time::from_secs_f64(0.5) };

        let stage = p.compositions.get_mut(&STAGE).unwrap();
        let mut grp = Node::new("Level", NodeKind::Group);
        grp.rest = Props::at(0.0, 0.0);
        stage.nodes.insert(GROUP_NODE, grp);
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(GROUP_NODE);

        let mut anim = Animation::new("Slide", Time::from_secs_f64(1.0), LoopMode::Once);
        anim.tracks.push(Track {
            node: GROUP_NODE,
            property: Property::X,
            keys: vec![
                Key { at: Time::ZERO, value: Value::Number(0.0), ease: Ease::Linear },
                Key { at: Time::from_secs_f64(0.5), value: Value::Number(100.0), ease: Ease::Linear },
            ],
        });
        stage.animations.insert(anim_id, anim);

        // Paint cell (0, 0) (center (26, 28)) when the group is keyed at X = 100.
        let cmd = paint_cell(&p, STAGE, &at_half, &grid, 0, 0, BALL, &[], TILE_NODE, None).unwrap().unwrap();
        cmd.apply(&mut p).unwrap();

        let stage = &p.compositions[&STAGE];
        let local_pos = stage.nodes[&TILE_NODE].rest.transform.position;
        assert!((local_pos - Vec2::new(-74.0, 28.0)).length() < 1e-4, "got {local_pos:?}");

        let comp_pos = parent_to_comp(stage, &at_half, Some(GROUP_NODE)).unwrap().transform_point2(local_pos);
        assert!((comp_pos - cell_center(&grid, 0, 0)).length() < 1e-4, "got {comp_pos:?}");
        assert_eq!(instance_in_cell(stage, &at_half, GROUP_NODE, &grid, 0, 0), Some((0, TILE_NODE)));

        // Erasing at the same playhead removes it.
        let erase = erase_cell(&p, STAGE, &at_half, &grid, 0, 0).unwrap();
        erase.apply(&mut p).unwrap();
        assert!(!p.compositions[&STAGE].nodes.contains_key(&TILE_NODE));
    }

    #[test]
    fn locked_root_groups_and_instances_are_not_modified() {
        let grid = grid_with("tile", "Level");

        // 1. Locked root prevents auto-creating group or painting directly under root.
        let mut p_root = sample::bounce();
        p_root.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&STAGE_ROOT).unwrap().editor.locked = true;
        assert_eq!(
            paint_cell(&p_root, STAGE, &AT_ZERO, &grid, 0, 0, BALL, &[], TILE_NODE, Some(GROUP_NODE)),
            Ok(None)
        );
        let grid_root = grid_with("tile", "");
        assert_eq!(
            paint_cell(&p_root, STAGE, &AT_ZERO, &grid_root, 0, 0, BALL, &[], TILE_NODE, None),
            Ok(None)
        );
        assert_eq!(erase_cell(&p_root, STAGE, &AT_ZERO, &grid_root, 0, 0), None);

        // 2. Locked group prevents painting into or erasing from the group (including inherited root lock).
        let mut p_group = sample::bounce();
        let stage = p_group.compositions.get_mut(&STAGE).unwrap();
        let mut grp = Node::new("Level", NodeKind::Group);
        grp.editor.locked = true;
        let mut inst = Node::new(
            "tile 0-0",
            NodeKind::Instance(Instance::new(BALL, TimeMode::Free { animation: None })),
        );
        inst.rest = Props::at(26.0, 28.0);
        grp.children.push(TILE_NODE);
        stage.nodes.insert(TILE_NODE, inst);
        stage.nodes.insert(GROUP_NODE, grp);
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().children.push(GROUP_NODE);

        assert_eq!(
            paint_cell(&p_group, STAGE, &AT_ZERO, &grid, 1, 0, BALL, &[], TILE_NODE_2, None),
            Ok(None)
        );
        assert_eq!(
            paint_cell(&p_group, STAGE, &AT_ZERO, &grid, 0, 0, BLINKER, &[], TILE_NODE_2, None),
            Ok(None)
        );
        assert_eq!(erase_cell(&p_group, STAGE, &AT_ZERO, &grid, 0, 0), None);

        // 3. Unlocked group with a locked instance prevents replacing or erasing that instance,
        //    while unlocked cells in the same group still work.
        p_group.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUP_NODE).unwrap().editor.locked =
            false;
        p_group.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&TILE_NODE).unwrap().editor.locked = true;

        assert_eq!(
            paint_cell(&p_group, STAGE, &AT_ZERO, &grid, 0, 0, BLINKER, &[], TILE_NODE_2, None),
            Ok(None)
        );
        assert_eq!(erase_cell(&p_group, STAGE, &AT_ZERO, &grid, 0, 0), None);
        assert!(
            paint_cell(&p_group, STAGE, &AT_ZERO, &grid, 1, 0, BALL, &[], TILE_NODE_2, None)
                .unwrap()
                .is_some()
        );
    }

    fn instance(name: &str, comp: CompId, at: Vec2) -> Node {
        let mut node =
            Node::new(name, NodeKind::Instance(Instance::new(comp, TimeMode::Free { animation: None })));
        node.rest = Props::at(at.x, at.y);
        node
    }

    fn add(p: &mut Project, parent: NodeId, id: NodeId, node: Node) {
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.insert(id, node);
        stage.nodes.get_mut(&parent).unwrap().children.push(id);
    }

    #[test]
    fn painted_names_are_told_from_others() {
        for name in ["tile 0-0", "a b 12-3", "brick 3--2", "brick -3--2", "tile 0-0 2"] {
            assert!(is_cell_name(name), "{name}");
        }
        for name in
            ["", "Ball", "Ball 2", "0-0", " 0-0", "tile 0-", "tile -3", "tile a-1", "pop-up", "HUD é-1"]
        {
            assert!(!is_cell_name(name), "{name}");
        }
    }

    #[test]
    fn only_tiles_are_replaced_or_erased_at_the_root() {
        let mut p = sample::bounce();
        let grid = grid_with("tile", "");
        add(&mut p, STAGE_ROOT, GROUP_NODE, instance("Background", BLINKER, Vec2::new(10.0, 20.0)));

        assert_eq!(erase_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0), None);
        let cmd = paint_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0, BALL, &[], TILE_NODE, None).unwrap().unwrap();
        cmd.apply(&mut p).unwrap();
        let children = &p.compositions[&STAGE].nodes[&STAGE_ROOT].children;
        assert!(children.ends_with(&[GROUP_NODE, TILE_NODE]), "on top of it: {children:?}");

        // A tile painted with another prefix is still one.
        let renamed = grid_with("brick", "");
        erase_cell(&p, STAGE, &AT_ZERO, &renamed, 0, 0).unwrap().apply(&mut p).unwrap();
        let stage = &p.compositions[&STAGE];
        assert!(stage.nodes.contains_key(&GROUP_NODE) && !stage.nodes.contains_key(&TILE_NODE));
    }

    #[test]
    fn painting_the_same_composition_keeps_the_tile_and_its_animation() {
        let mut p = sample::bounce();
        let grid = grid_with("tile", "");
        let center = cell_center(&grid, 0, 0);
        let mut tile = instance("tile 0-0", BALL, center);
        tile.rest.transform.scale = Vec2::splat(2.0);
        add(&mut p, STAGE_ROOT, TILE_NODE, tile);
        let anim = AnimId::from_raw(0x00aa_0001);
        let mut fade = Animation::new("Fade", Time::from_secs(1), LoopMode::Once);
        fade.tracks.push(Track {
            node: TILE_NODE,
            property: Property::Opacity,
            keys: vec![Key { at: Time::ZERO, value: Value::Number(0.5), ease: Ease::Linear }],
        });
        p.compositions.get_mut(&STAGE).unwrap().animations.insert(anim, fade);

        let before = p.clone();
        let brick = grid_with("brick", "");
        let tags = ["bonus".to_owned()];
        let cmd =
            paint_cell(&p, STAGE, &AT_ZERO, &brick, 0, 0, BALL, &tags, TILE_NODE_2, None).unwrap().unwrap();
        let inverse = cmd.apply(&mut p).unwrap();
        let stage = &p.compositions[&STAGE];
        let tile = &stage.nodes[&TILE_NODE];
        assert_eq!((tile.name.as_str(), &tile.tags[..]), ("brick 0-0", &tags[..]));
        assert_eq!(tile.rest, before.compositions[&STAGE].nodes[&TILE_NODE].rest);
        assert_eq!(stage.animations, before.compositions[&STAGE].animations);
        inverse.apply(&mut p).unwrap();
        assert_eq!(p, before);

        // Off centre, it's moved there, unless its position is animated.
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.get_mut(&TILE_NODE).unwrap().rest.transform.position = center + Vec2::splat(4.0);
        let paint =
            |p: &Project| paint_cell(p, STAGE, &AT_ZERO, &grid, 0, 0, BALL, &[], TILE_NODE_2, None).unwrap();
        assert!(
            matches!(paint(&p), Some(Command::SetRest { rest, .. }) if rest.transform.position == center)
        );
        let stage = p.compositions.get_mut(&STAGE).unwrap();
        stage.animations.get_mut(&anim).unwrap().tracks[0].property = Property::X;
        stage.animations.get_mut(&anim).unwrap().tracks[0].keys[0].value = Value::Number(center.x);
        assert_eq!(paint(&p), None);
    }

    #[test]
    fn a_bigger_cell_is_erased_or_painted_over_whole() {
        let mut p = sample::bounce();
        let grid = grid_with("tile", "Level");
        add(&mut p, STAGE_ROOT, GROUP_NODE, Node::new("Level", NodeKind::Group));
        let ids: Vec<_> = (1..=5).map(|n| NodeId::from_raw(0x00dd_0200 + n)).collect();
        // The first is in the next cell; the rest share cell (0, 0).
        for (n, &id) in ids.iter().enumerate() {
            let x = if n == 0 { 50.0 } else { 12.0 + n as f32 * 5.0 };
            add(&mut p, GROUP_NODE, id, instance("tile 0-0", BALL, Vec2::new(x, 24.0)));
        }
        let children = |p: &Project| p.compositions[&STAGE].nodes[&GROUP_NODE].children.clone();

        let mut erased = p.clone();
        erase_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0).unwrap().apply(&mut erased).unwrap();
        assert_eq!(children(&erased), ids[..1]);

        let paint = |placed| {
            let mut p = p.clone();
            let cmd = paint_cell(&p, STAGE, &AT_ZERO, &grid, 0, 0, placed, &[], TILE_NODE, None);
            cmd.unwrap().unwrap().apply(&mut p).unwrap();
            p
        };
        let other = paint(BLINKER);
        assert_eq!(children(&other), [ids[0], TILE_NODE]);
        let same = paint(BALL);
        assert_eq!(children(&same), ids[..2]);
        let position = same.compositions[&STAGE].nodes[&ids[1]].rest.transform.position;
        assert_eq!(position, cell_center(&grid, 0, 0));
    }
}
