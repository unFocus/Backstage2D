//! Dragging the outliner's rows (EP-45): where a drop goes, from the row the
//! pointer is over. Pure, so it's tested without GTK; `layers.rs` has the
//! widgets.

use crate::tree::TreeRow;
use backstage_core::NodeId;
use backstage_edit::Spot;

/// How far each level of the tree is indented.
pub const INDENT: f64 = 14.0;
/// What's left of the first level.
pub const MARGIN: f64 = 4.0;
/// Width of the expander slot at the start of each row.
pub const EXPANDER_W: f64 = 20.0;
/// Where the first level's names start.
pub const NAMES: f64 = MARGIN + EXPANDER_W;

/// Where the pointer is: over row `row` (`None`: below them all), this far
/// down it (0 to 1), and this far across the list.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Over {
    pub row: Option<usize>,
    pub down: f64,
    pub x: f64,
}

/// What shows where a drop would go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    /// This row lights up.
    Row(usize),
    /// A line over this row, or under the last one, indented this deep.
    Line { over: usize, depth: usize },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    pub spot: Spot,
    pub mark: Mark,
}

/// Where a drop `over` the rows goes: onto a group's row, into it; else
/// between the two nearest rows. Under the last row of a group, `over.x`
/// picks the group or what it's in, by where their names start. `None` if it would put one of `dragged`
/// inside itself.
pub fn target(rows: &[TreeRow], dragged: &[NodeId], over: Over) -> Option<Target> {
    let gap = match over.row {
        None => rows.len(),
        Some(i) => {
            let row = rows.get(i)?;
            let edge = if row.group { 0.25 } else { 0.5 };
            if over.down < edge {
                i
            } else if row.group && (row.property.is_some() || over.down <= 1.0 - edge) {
                let i = rows.iter().position(|r| r.node == row.node)?;
                let inside = around(rows, i).any(|n| dragged.contains(&n));
                return (!inside).then_some(Target { spot: Spot::Front(row.node), mark: Mark::Row(i) });
            } else {
                i + 1
            }
        }
    };
    // Never between a node and the rows of its properties.
    let gap = gap + rows[gap..].iter().take_while(|r| r.property.is_some()).count();
    let depth_of = |i: usize| rows[i].depth;
    let above = (0..gap).rev().find(|&i| rows[i].property.is_none());
    let least = rows.get(gap).map_or(0, |r| r.depth);
    // The first row of an open group is deeper than the group's own.
    let most = above.map_or(0, depth_of).max(least);
    // Below everything is the end of everything.
    let depth = match over.row {
        None => 0,
        Some(_) => (((over.x - NAMES) / INDENT + 0.5).max(0.0) as usize).clamp(least, most),
    };

    let mark = Mark::Line { over: gap, depth };
    let (spot, group) = match rows.get(gap) {
        Some(row) if row.depth == depth => (Spot::InFrontOf(row.node), around(rows, gap).nth(1)),
        // The end of a group.
        _ => {
            let group = (0..gap).rev().find(|&i| depth_of(i) < depth).map(|i| rows[i].node);
            (Spot::Back(group), group)
        }
    };
    let group = group.and_then(|g| rows.iter().position(|r| r.node == g));
    let inside = group.is_some_and(|g| around(rows, g).any(|n| dragged.contains(&n)));
    (!inside).then_some(Target { spot, mark })
}

/// The node of row `i` and the groups it's in, outwards.
fn around(rows: &[TreeRow], i: usize) -> impl Iterator<Item = NodeId> {
    let mut depth = rows[i].depth + 1;
    rows[..=i].iter().rev().filter_map(move |r| {
        let holds = r.property.is_none() && r.depth < depth;
        if holds {
            depth = r.depth;
        }
        holds.then_some(r.node)
    })
}

/// How far to scroll a list `height` tall with the pointer at `y`, each time
/// it's asked: faster nearer its top or bottom edge, and not at all between.
pub fn scroll_by(y: f64, height: f64) -> f64 {
    const EDGE: f64 = 24.0;
    const MOST: f64 = 12.0;
    let edge = EDGE.min(height / 3.0);
    let (up, down) = (edge - y, y - (height - edge));
    if up > 0.0 {
        -(up / edge).min(1.0) * MOST
    } else if down > 0.0 {
        (down / edge).min(1.0) * MOST
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::{
        tests::{GROUP, grouped},
        visible_rows,
    };
    use backstage_core::sample::ids::*;
    use backstage_core::{Key, Node, NodeKind, Project, Property, Time, Track, Value};

    const INNER: NodeId = NodeId::from_raw(0x5747_199a);

    /// synced ball, free ball, scenery (open, with a row of keys): eyes,
    /// inner (open): ground.
    fn project() -> Project {
        let mut project = grouped();
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.insert(INNER, Node::new("inner", NodeKind::Group).with_children(vec![GROUND]));
        stage.nodes.get_mut(&GROUP).unwrap().children = vec![INNER, EYES];
        let tracks = &mut stage.animations.get_mut(&STAGE_MAIN).unwrap().tracks;
        let key = Key::new(Time::ZERO, Value::Number(0.0), Default::default());
        tracks.push(Track { node: GROUP, property: Property::Y, keys: vec![key] });
        project.validate().unwrap();
        project
    }

    fn rows(open: &[NodeId]) -> Vec<TreeRow> {
        let project = project();
        let stage = &project.compositions[&STAGE];
        visible_rows(stage, stage.animations.get(&STAGE_MAIN), &open.iter().copied().collect())
    }

    fn at(rows: &[TreeRow], row: usize, down: f64, depth: usize) -> Option<Target> {
        let x = NAMES + INDENT * depth as f64;
        target(rows, &[SYNCED_BALL], Over { row: Some(row), down, x })
    }

    fn line(spot: Spot, over: usize, depth: usize) -> Option<Target> {
        Some(Target { spot, mark: Mark::Line { over, depth } })
    }

    #[test]
    fn a_drop_between_rows_goes_in_front_of_the_lower_one() {
        let rows = rows(&[GROUP, INNER]);
        let nodes: Vec<_> = rows.iter().map(|r| r.node).collect();
        assert_eq!(nodes, [SYNCED_BALL, FREE_BALL, GROUP, GROUP, EYES, INNER, GROUND]);
        assert_eq!(at(&rows, 0, 0.1, 0), line(Spot::InFrontOf(SYNCED_BALL), 0, 0));
        assert_eq!(at(&rows, 0, 0.9, 0), line(Spot::InFrontOf(FREE_BALL), 1, 0));
        assert_eq!(at(&rows, 1, 0.1, 0), line(Spot::InFrontOf(FREE_BALL), 1, 0));
        assert_eq!(at(&rows, 1, 0.9, 5), line(Spot::InFrontOf(GROUP), 2, 0), "only one level there");
        assert_eq!(at(&rows, 2, 0.1, 0), line(Spot::InFrontOf(GROUP), 2, 0), "a group's top edge");
        assert_eq!(at(&rows, 4, 0.9, 0), line(Spot::InFrontOf(INNER), 5, 1));
        assert_eq!(at(&rows, 5, 0.9, 0), line(Spot::InFrontOf(GROUND), 6, 2), "an open group's first");
    }

    #[test]
    fn a_drop_on_a_group_goes_in_it_at_the_front() {
        let open = rows(&[GROUP, INNER]);
        let into = Some(Target { spot: Spot::Front(GROUP), mark: Mark::Row(2) });
        assert_eq!(at(&open, 2, 0.5, 0), into);
        assert_eq!(at(&open, 3, 0.9, 0), into, "on its keys' row");
        assert_eq!(at(&open, 2, 0.9, 0), line(Spot::InFrontOf(EYES), 4, 1), "past the rows of its keys");
        let closed = rows(&[]);
        assert_eq!(at(&closed, 2, 0.5, 0), into);
        assert_eq!(at(&closed, 2, 0.9, 0), line(Spot::Back(None), 3, 0), "under it");
    }

    #[test]
    fn under_a_groups_last_row_the_pointer_picks_how_deep() {
        let rows = rows(&[GROUP, INNER]);
        assert_eq!(at(&rows, 6, 0.9, 2), line(Spot::Back(Some(INNER)), 7, 2));
        assert_eq!(at(&rows, 6, 0.9, 1), line(Spot::Back(Some(GROUP)), 7, 1));
        assert_eq!(at(&rows, 6, 0.9, 0), line(Spot::Back(None), 7, 0));
        assert_eq!(at(&rows, 6, 0.9, 9), line(Spot::Back(Some(INNER)), 7, 2));
        let below = target(&rows, &[EYES], Over { row: None, down: 0.0, x: 200.0 });
        assert_eq!(below, line(Spot::Back(None), 7, 0));
        assert_eq!(target(&[], &[EYES], Over { row: None, down: 0.0, x: 0.0 }), line(Spot::Back(None), 0, 0));
    }

    #[test]
    fn nothing_goes_inside_itself() {
        let rows = rows(&[GROUP, INNER]);
        let drop = |dragged, row, down, depth: usize| {
            let x = NAMES + INDENT * depth as f64;
            target(&rows, &[dragged], Over { row: Some(row), down, x }).map(|t| t.spot)
        };
        assert_eq!(drop(GROUP, 2, 0.5, 0), None, "itself");
        assert_eq!(drop(GROUP, 5, 0.5, 0), None, "a group in it");
        assert_eq!(drop(GROUP, 4, 0.1, 0), None, "between rows in it");
        assert_eq!(drop(GROUP, 6, 0.9, 1), None, "at its end");
        assert_eq!(drop(GROUP, 6, 0.9, 0), Some(Spot::Back(None)), "under it");
        assert_eq!(drop(INNER, 5, 0.1, 0), Some(Spot::InFrontOf(INNER)), "where it is");
        assert_eq!(drop(EYES, 5, 0.5, 0), Some(Spot::Front(INNER)));
    }

    #[test]
    fn the_list_scrolls_near_its_edges() {
        assert_eq!(scroll_by(100.0, 200.0), 0.0);
        assert!(scroll_by(5.0, 200.0) < scroll_by(20.0, 200.0) && scroll_by(20.0, 200.0) < 0.0);
        assert!(scroll_by(195.0, 200.0) > scroll_by(180.0, 200.0) && scroll_by(180.0, 200.0) > 0.0);
        assert_eq!(scroll_by(15.0, 30.0), 0.0, "a very short one still has a middle");
    }
}
