//! Level-grid painting and erasing on the stage: previews stamped or
//! erased instances on a cloned document across a drag, then commits the
//! stroke as one undoable batch.

use backstage_core::{CompId, LevelGrid, NodeId, Project, Vec2};
use backstage_edit::{At, Command, level_grid};
use backstage_protocol::{Modifiers, StampBrush};
use backstage_render::pick::Rect;
use backstage_render::{Grid, HOVER, MARQUEE, Overlay};
use std::collections::HashSet;

const ERASE_FILL: [f32; 4] = [0.95, 0.25, 0.25, 0.15];
const ERASE_BORDER: [f32; 4] = [0.95, 0.25, 0.25, 0.65];
const MAX_TRAVERSAL_STEPS: usize = 4096;

/// The level grid as a renderer overlay grid, or `None` when cell sizes are
/// non-positive or non-finite.
pub fn frame_grid(grid: &LevelGrid, origin: Vec2) -> Option<Grid> {
    (grid.cell_w > 0.0 && grid.cell_h > 0.0 && grid.cell_w.is_finite() && grid.cell_h.is_finite()).then_some(
        Grid {
            spacing: Vec2::new(grid.cell_w, grid.cell_h),
            origin: origin + Vec2::new(grid.origin_x, grid.origin_y),
        },
    )
}

/// Hover/drag highlight for the level-grid cell under `pointer_stage`.
pub fn cell_overlay(
    grid: &LevelGrid,
    origin: Vec2,
    pointer_stage: Vec2,
    erase: bool,
) -> Option<[Overlay; 2]> {
    let (col, row) = level_grid::cell_at(grid, pointer_stage - origin)?;
    let (top_left, size) = level_grid::cell_rect(grid, col, row);
    let min = origin + top_left;
    let rect = Rect { min, max: min + size };
    let (fill, border) = if erase { (ERASE_FILL, ERASE_BORDER) } else { (MARQUEE, HOVER) };
    Some([Overlay::Fill { rect, color: fill }, Overlay::Box { rect, color: border, outset: 0.0 }])
}

/// Every grid cell crossed by the segment from `from` to `to`, inclusive of
/// both endpoints, in traversal order. Capped at `MAX_TRAVERSAL_STEPS` so
/// extreme coordinates cannot loop indefinitely.
pub fn cells_along(grid: &LevelGrid, from: Vec2, to: Vec2) -> Vec<(i32, i32)> {
    let (Some(start), Some(end)) = (level_grid::cell_at(grid, from), level_grid::cell_at(grid, to)) else {
        return Vec::new();
    };
    if start == end {
        return vec![start];
    }

    let (mut col, mut row) = start;
    let (end_col, end_row) = end;
    let x0 = (from.x as f64 - grid.origin_x as f64) / grid.cell_w as f64;
    let y0 = (from.y as f64 - grid.origin_y as f64) / grid.cell_h as f64;
    let x1 = (to.x as f64 - grid.origin_x as f64) / grid.cell_w as f64;
    let y1 = (to.y as f64 - grid.origin_y as f64) / grid.cell_h as f64;
    let dx = x1 - x0;
    let dy = y1 - y0;

    let axis = |c: i32, ec: i32, p0: f64, d: f64| -> (i32, f64, f64) {
        if ec > c && d > 0.0 {
            (1, (c as f64 + 1.0 - p0).max(0.0) / d, 1.0 / d)
        } else if ec < c && d < 0.0 {
            (-1, (p0 - c as f64).max(0.0) / -d, 1.0 / -d)
        } else {
            ((ec as i64 - c as i64).signum() as i32, f64::INFINITY, f64::INFINITY)
        }
    };

    let (step_x, mut t_max_x, t_delta_x) = axis(col, end_col, x0, dx);
    let (step_y, mut t_max_y, t_delta_y) = axis(row, end_row, y0, dy);

    let mut cells = vec![(col, row)];
    while (col != end_col || row != end_row) && cells.len() < MAX_TRAVERSAL_STEPS {
        if col != end_col && (row == end_row || t_max_x <= t_max_y) {
            t_max_x += t_delta_x;
            col += step_x;
        } else {
            t_max_y += t_delta_y;
            row += step_y;
        }
        cells.push((col, row));
    }
    cells
}

/// Outcome of visiting one cell or drag segment during a stroke.
pub struct VisitOutcome {
    pub changed: bool,
    pub notice: Option<String>,
}

/// Result of pressing with the Grid tool.
pub enum Start {
    Started(Box<GridPaint>, Option<String>),
    Notice(String),
    None,
}

/// A press-drag-release stroke with the Grid tool, previewed on a cloned
/// document until release commits all commands as one entry.
pub struct GridPaint {
    pub comp: CompId,
    pub at: At,
    pub placed: Option<CompId>,
    pub tags: Vec<String>,
    pub grid: LevelGrid,
    pub erase: bool,
    pub visited: HashSet<(i32, i32)>,
    pub last_point: Option<Vec2>,
    pub commands: Vec<Command>,
    pub preview: Project,
    noticed_error: bool,
}

impl GridPaint {
    /// Starts a grid paint or erase stroke at `pos_in_comp` and immediately
    /// applies the cell under the press.
    pub fn start(
        project: &Project,
        comp: CompId,
        at: At,
        grid: &LevelGrid,
        stamp: &StampBrush,
        modifiers: Modifiers,
        pos_in_comp: Vec2,
    ) -> Start {
        let erase = stamp.erase || modifiers.alt;
        if !erase && stamp.comp.is_none_or(|id| !project.compositions.contains_key(&id)) {
            return Start::Notice("Pick a composition to paint.".into());
        }
        if level_grid::cell_at(grid, pos_in_comp).is_none() {
            return Start::None;
        }
        let mut tags = Vec::new();
        for raw in &stamp.tags {
            let tag = raw.trim();
            if !tag.is_empty() && !tags.iter().any(|existing: &String| existing == tag) {
                tags.push(tag.to_owned());
            }
        }
        let mut paint = Box::new(Self {
            comp,
            at,
            placed: stamp.comp,
            tags,
            grid: grid.clone(),
            erase,
            visited: HashSet::new(),
            last_point: Some(pos_in_comp),
            commands: Vec::new(),
            preview: project.clone(),
            noticed_error: false,
        });
        let outcome = paint.visit(pos_in_comp);
        Start::Started(paint, outcome.notice)
    }

    fn take_error_notice(&mut self, err: impl std::fmt::Display) -> Option<String> {
        (!self.noticed_error).then(|| {
            self.noticed_error = true;
            err.to_string()
        })
    }

    fn visit_cell(&mut self, col: i32, row: i32) -> VisitOutcome {
        if !self.visited.insert((col, row)) {
            return VisitOutcome { changed: false, notice: None };
        }
        if self.erase {
            if let Some(cmd) =
                level_grid::erase_cell(&self.preview, self.comp, &self.at, &self.grid, col, row)
            {
                match cmd.apply(&mut self.preview) {
                    Ok(_) => {
                        self.commands.push(cmd);
                        return VisitOutcome { changed: true, notice: None };
                    }
                    Err(err) => {
                        return VisitOutcome { changed: false, notice: self.take_error_notice(err) };
                    }
                }
            }
            return VisitOutcome { changed: false, notice: None };
        }
        let Some(placed) = self.placed else {
            return VisitOutcome { changed: false, notice: None };
        };
        match level_grid::paint_cell(
            &self.preview,
            self.comp,
            &self.at,
            &self.grid,
            col,
            row,
            placed,
            &self.tags,
            NodeId::new(),
            Some(NodeId::new()),
        ) {
            Ok(Some(cmd)) => match cmd.apply(&mut self.preview) {
                Ok(_) => {
                    self.commands.push(cmd);
                    VisitOutcome { changed: true, notice: None }
                }
                Err(err) => VisitOutcome { changed: false, notice: self.take_error_notice(err) },
            },
            Ok(None) => VisitOutcome { changed: false, notice: None },
            Err(err) => VisitOutcome { changed: false, notice: self.take_error_notice(err) },
        }
    }

    /// Visits all grid cells crossed between `self.last_point` and
    /// `pos_in_comp`, skipping cells already visited in this stroke.
    pub fn visit(&mut self, pos_in_comp: Vec2) -> VisitOutcome {
        if level_grid::cell_at(&self.grid, pos_in_comp).is_none() {
            return VisitOutcome { changed: false, notice: None };
        }
        let from = self.last_point.unwrap_or(pos_in_comp);
        let cells = cells_along(&self.grid, from, pos_in_comp);
        self.last_point = Some(pos_in_comp);

        let mut changed = false;
        let mut notice = None;
        for (col, row) in cells {
            let outcome = self.visit_cell(col, row);
            changed |= outcome.changed;
            if notice.is_none() {
                notice = outcome.notice;
            }
        }
        VisitOutcome { changed, notice }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::Time;
    use backstage_core::sample::{self, ids::*};

    const AT_ZERO: At = At { anim: None, clock: Time::ZERO };

    #[test]
    fn frame_grid_shifts_by_origin_and_rejects_invalid_spacing() {
        let grid = LevelGrid {
            cell_w: 52.0,
            cell_h: 22.0,
            origin_x: 10.0,
            origin_y: 20.0,
            prefix: "brick".into(),
            group: "bricks".into(),
        };
        let origin = Vec2::new(275.0, 200.0);
        assert_eq!(
            frame_grid(&grid, origin),
            Some(Grid { spacing: Vec2::new(52.0, 22.0), origin: Vec2::new(285.0, 220.0) })
        );
        assert_eq!(frame_grid(&LevelGrid { cell_w: 0.0, ..grid.clone() }, origin), None);
        assert_eq!(frame_grid(&LevelGrid { cell_h: -1.0, ..grid }, origin), None);
    }

    #[test]
    fn cell_overlay_aligns_with_origin_and_switches_tint() {
        let grid = LevelGrid {
            cell_w: 52.0,
            cell_h: 22.0,
            origin_x: 10.0,
            origin_y: 20.0,
            prefix: "brick".into(),
            group: "bricks".into(),
        };
        let origin = Vec2::new(100.0, 50.0);
        // Cell (1, 0) in comp space is x: 62..114, y: 20..42; in stage space: 162..214, 70..92.
        let [fill, box_mark] = cell_overlay(&grid, origin, Vec2::new(170.0, 80.0), false).unwrap();
        let expected_rect = Rect { min: Vec2::new(162.0, 70.0), max: Vec2::new(214.0, 92.0) };
        assert_eq!(fill, Overlay::Fill { rect: expected_rect, color: MARQUEE });
        assert_eq!(box_mark, Overlay::Box { rect: expected_rect, color: HOVER, outset: 0.0 });

        let [erase_fill, erase_box] = cell_overlay(&grid, origin, Vec2::new(170.0, 80.0), true).unwrap();
        assert_eq!(erase_fill, Overlay::Fill { rect: expected_rect, color: ERASE_FILL });
        assert_eq!(erase_box, Overlay::Box { rect: expected_rect, color: ERASE_BORDER, outset: 0.0 });
    }

    #[test]
    fn cells_along_covers_horizontal_diagonal_negative_and_bounded_segments() {
        let grid = LevelGrid {
            cell_w: 32.0,
            cell_h: 16.0,
            origin_x: 10.0,
            origin_y: 20.0,
            prefix: "tile".into(),
            group: "".into(),
        };
        let c = |col, row| level_grid::cell_center(&grid, col, row);

        assert_eq!(cells_along(&grid, c(0, 0), c(0, 0)), vec![(0, 0)]);
        assert_eq!(cells_along(&grid, c(0, 0), c(3, 0)), vec![(0, 0), (1, 0), (2, 0), (3, 0)]);
        assert_eq!(cells_along(&grid, c(3, 0), c(0, 0)), vec![(3, 0), (2, 0), (1, 0), (0, 0)]);
        assert_eq!(cells_along(&grid, c(0, 0), c(2, 1)), vec![(0, 0), (1, 0), (1, 1), (2, 1)]);
        assert_eq!(cells_along(&grid, c(-1, -1), c(0, 0)), vec![(-1, -1), (0, -1), (0, 0)]);

        assert!(cells_along(&grid, Vec2::new(f32::NAN, 0.0), c(0, 0)).is_empty());
        assert!(cells_along(&LevelGrid { cell_w: 0.0, ..grid.clone() }, c(0, 0), c(1, 0)).is_empty());

        let bounded = cells_along(&grid, c(0, 0), c(10_000, 0));
        assert_eq!(bounded.len(), MAX_TRAVERSAL_STEPS);
    }

    #[test]
    fn fast_jump_paints_and_erases_intermediate_columns_without_gaps() {
        let mut project = sample::bounce();
        let grid = LevelGrid {
            cell_w: 32.0,
            cell_h: 16.0,
            origin_x: 10.0,
            origin_y: 20.0,
            prefix: "tile".into(),
            group: "tiles".into(),
        };
        let brush = StampBrush { comp: Some(BALL), tags: vec![], erase: false };
        let c0 = level_grid::cell_center(&grid, 0, 0);
        let c3 = level_grid::cell_center(&grid, 3, 0);

        let Start::Started(mut paint, notice) =
            GridPaint::start(&project, STAGE, AT_ZERO, &grid, &brush, Modifiers::default(), c0)
        else {
            panic!("expected Started");
        };
        assert!(notice.is_none());
        let outcome = paint.visit(c3);
        assert!(outcome.changed);
        assert_eq!(paint.commands.len(), 4);

        Command::batch(paint.commands).apply(&mut project).unwrap();
        let stage = &project.compositions[&STAGE];
        let group = level_grid::target_parent(stage, &grid).unwrap();
        for col in 0..=3 {
            assert!(
                level_grid::instance_in_cell(stage, &AT_ZERO, group, &grid, col, 0).is_some(),
                "missing painted cell ({col}, 0)"
            );
        }

        // Fast-jump erase across the same span clears all 4 columns.
        let erase_brush = StampBrush { comp: None, tags: vec![], erase: true };
        let Start::Started(mut erase, notice) =
            GridPaint::start(&project, STAGE, AT_ZERO, &grid, &erase_brush, Modifiers::default(), c3)
        else {
            panic!("expected Started");
        };
        assert!(notice.is_none());
        assert!(erase.visit(c0).changed);
        assert_eq!(erase.commands.len(), 4);
        Command::batch(erase.commands).apply(&mut project).unwrap();
        let stage = &project.compositions[&STAGE];
        for col in 0..=3 {
            assert!(
                level_grid::instance_in_cell(stage, &AT_ZERO, group, &grid, col, 0).is_none(),
                "cell ({col}, 0) was not erased"
            );
        }
    }

    #[test]
    fn start_requires_comp_when_painting_and_reports_inside_itself_once() {
        let project = sample::bounce();
        let grid = LevelGrid::default();

        let missing = GridPaint::start(
            &project,
            STAGE,
            AT_ZERO,
            &grid,
            &StampBrush::default(),
            Modifiers::default(),
            Vec2::new(16.0, 16.0),
        );
        assert!(matches!(missing, Start::Notice(msg) if msg == "Pick a composition to paint."));

        let self_brush = StampBrush { comp: Some(STAGE), tags: vec![], erase: false };
        let Start::Started(mut paint, first_notice) = GridPaint::start(
            &project,
            STAGE,
            AT_ZERO,
            &grid,
            &self_brush,
            Modifiers::default(),
            Vec2::new(16.0, 16.0),
        ) else {
            panic!("expected Started");
        };
        assert!(first_notice.as_deref().is_some_and(|s| s.contains("can't go inside itself")));
        let second = paint.visit(Vec2::new(48.0, 16.0));
        assert!(second.notice.is_none(), "error notice sent only once per stroke");
        assert!(paint.commands.is_empty());
    }

    #[test]
    fn start_normalizes_tags_and_visit_surfaces_apply_errors() {
        let project = sample::bounce();
        let grid = LevelGrid::default();
        let brush = StampBrush {
            comp: Some(BALL),
            tags: vec![
                " solid ".into(),
                "".into(),
                "   ".into(),
                "hazard".into(),
                "solid".into(),
                " hazard ".into(),
            ],
            erase: false,
        };
        let Start::Started(mut paint, notice) = GridPaint::start(
            &project,
            STAGE,
            AT_ZERO,
            &grid,
            &brush,
            Modifiers::default(),
            Vec2::new(16.0, 16.0),
        ) else {
            panic!("expected Started");
        };
        assert!(notice.is_none());
        assert_eq!(paint.tags, vec!["solid", "hazard"]);
        assert_eq!(paint.commands.len(), 1);
        paint.preview.validate().unwrap();

        // If command application fails on preview, visit surfaces a notice instead of ignoring it.
        paint.tags = vec![" bad ".into()];
        let failed = paint.visit(Vec2::new(48.0, 16.0));
        assert!(!failed.changed);
        assert!(failed.notice.is_some());
        assert_eq!(paint.commands.len(), 1);
    }
}
