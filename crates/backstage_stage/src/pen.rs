//! The Pen tool (DE-2): a path drawn point by point over many presses,
//! shown on a copy of the document until it's finished and committed as one
//! entry (ADR 0006). Pure: the stage draws the marks and commits.
//!
//! The path is stage state (ADR 0005): not in the document until finished,
//! and lost with the stage.

use crate::draw::Sketch;
use crate::points::{GRAB_SLOP, Target, edge_marks};
use backstage_core::{CompId, Project, Shape, Vec2};
use backstage_edit::outline::PointId;
use backstage_edit::{self as edit, DrawPaint, Figure, PenPoint, pen_path};
use backstage_protocol::{Modifiers, PenState};
use backstage_render::{Overlay, POINT_HALF, PointMark, SELECTION};
use glam::Affine2;

/// A path being drawn. It has a point from its first press on.
pub struct Pen {
    pub sketch: Sketch,
    /// In stage coordinates.
    points: Vec<PenPoint>,
    /// Where the composition's origin is drawn: the grid goes through it.
    pub origin: Vec2,
    /// Stage coordinates to the root's own, where the path goes.
    pub into_root: Affine2,
    press: Option<Press>,
}

/// The button held down with the pen.
struct Press {
    on: On,
    /// Where it went down, in stage coordinates.
    from: Vec2,
    /// The pointer has moved far enough to pull a handle.
    live: bool,
    /// The points before it, for a cancel.
    before: Vec<PenPoint>,
}

/// What a press is on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum On {
    /// Nothing yet: a new point goes there.
    New,
    /// The first point: closes the path. A drag bends the closing edge.
    First,
    /// The last point: a click takes its handle to the next edge away, and
    /// a drag pulls a new one.
    Last,
}

/// Where the pointer is, and how the next point is placed.
#[derive(Debug, Clone, Copy)]
pub struct Aim {
    /// In stage coordinates.
    pub at: Vec2,
    pub modifiers: Modifiers,
    /// The grid to land on (0: none).
    pub spacing: f32,
    /// Stage units per logical pixel.
    pub per_pixel: f32,
}

/// Points this near, in stage units, are in the same place: Shift's 45°
/// steps don't land exactly on the grid.
const SAME: f32 = 1e-3;

/// `to`, or with `even` the nearest place at a multiple of 45° from `from`.
fn steered(from: Vec2, to: Vec2, even: bool) -> Vec2 {
    Figure::Line.stretch(from, to, even, false).1
}

impl Pen {
    pub fn new(comp: CompId, origin: Vec2, into_root: Affine2) -> Self {
        Self { sketch: Sketch::new(comp), points: Vec::new(), origin, into_root, press: None }
    }

    pub fn state(&self) -> PenState {
        PenState { points: self.points.len() as u32, drawable: self.points.len() > 1 }
    }

    /// Whether a press held is closing the path.
    pub fn closing(&self) -> bool {
        self.press.as_ref().is_some_and(|p| p.on == On::First)
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// What a press at `aim` would be on. The nearer of two points in
    /// reach; the first, if they're as near. With neither in reach, a point
    /// the grid would put on one of them is on it too: a second point there
    /// would only look like it closed the path.
    pub fn on(&self, aim: &Aim) -> On {
        let reach = (POINT_HALF + GRAB_SLOP) * aim.per_pixel;
        let first = self.points.first().filter(|_| self.points.len() > 1);
        let last = self.points.last();
        let far = |p: Option<&PenPoint>| p.map(|p| p.at.distance(aim.at)).filter(|d| *d <= reach);
        match (far(first), far(last)) {
            (Some(first), Some(last)) if last < first => On::Last,
            (Some(_), _) => On::First,
            (None, Some(_)) => On::Last,
            (None, None) => {
                let to = self.place(aim);
                let there = |p: Option<&PenPoint>| p.is_some_and(|p| p.at.abs_diff_eq(to, SAME));
                match (there(last), there(first)) {
                    (true, _) => On::Last,
                    (_, true) => On::First,
                    _ => On::New,
                }
            }
        }
    }

    /// Where a new point goes: on the grid, and with Shift at a multiple of
    /// 45° from the last.
    fn place(&self, aim: &Aim) -> Vec2 {
        let to = edit::snap(aim.at - self.origin, aim.spacing) + self.origin;
        self.points.last().map_or(to, |last| steered(last.at, to, aim.modifiers.shift))
    }

    /// The button went down.
    pub fn press(&mut self, aim: &Aim) {
        let before = self.points.clone();
        let on = self.on(aim);
        if on == On::New {
            self.points.push(PenPoint { at: self.place(aim), ..Default::default() });
        }
        if on == On::Last
            && let Some(last) = self.points.last_mut()
        {
            last.after = Vec2::ZERO;
        }
        self.press = Some(Press { on, from: aim.at, live: false, before });
    }

    /// The pointer moved with the button down: pulls the point's handles.
    pub fn drag(&mut self, aim: &Aim, threshold: f32) {
        let Some(press) = &mut self.press else { return };
        press.live |= press.from.distance(aim.at) >= threshold * aim.per_pixel;
        if !press.live {
            return;
        }
        let point = if press.on == On::First { self.points.first_mut() } else { self.points.last_mut() };
        let Some(point) = point else { return };
        let handle = steered(point.at, aim.at, aim.modifiers.shift) - point.at;
        match press.on {
            On::First => point.before = -handle,
            On::Last => point.after = handle,
            On::New => {
                point.after = handle;
                // With Alt the other handle stays as it is.
                if !aim.modifiers.alt {
                    point.before = -handle;
                }
            }
        }
    }

    /// The button came up: whether that closes the path.
    pub fn release(&mut self) -> bool {
        self.press.take().is_some_and(|press| press.on == On::First)
    }

    /// Drops the press held, if any, and what it did.
    pub fn cancel_press(&mut self) -> bool {
        let press = self.press.take();
        let held = press.is_some();
        if let Some(press) = press {
            self.points = press.before;
        }
        held
    }

    pub fn remove_last(&mut self) {
        self.points.pop();
    }

    /// Shows the path so far in `document`: closed, once `closed` or while
    /// a press closes it. Whether this started the preview.
    pub fn show(&mut self, document: &Project, paint: &DrawPaint, closed: bool) -> bool {
        let closed = closed || self.closing();
        let Sketch { comp, id, .. } = self.sketch;
        let command = edit::draw_path(document, comp, id, &self.points, closed, self.into_root, paint);
        self.sketch.show(document, command)
    }

    /// The path, its points, the handles being pulled, and the edge a press
    /// at `aim` (where the pointer is) would add. `view` maps the stage to
    /// the screen; `px` is screen pixels per logical one.
    pub fn marks(&self, aim: Option<&Aim>, view: Affine2, px: f32) -> Vec<Overlay> {
        let (Some(first), Some(last)) = (self.points.first(), self.points.last()) else {
            return Vec::new();
        };
        let mut marks = Vec::new();
        let on = match &self.press {
            Some(press) => press.on,
            None => aim.map_or(On::New, |aim| self.on(aim)),
        };
        if let Some(aim) = aim.filter(|_| self.press.is_none()) {
            let next = match on {
                On::New => Some(PenPoint { at: self.place(aim), ..Default::default() }),
                On::First => Some(*first),
                On::Last => None,
            };
            if let Some(next) = next {
                let line = last.after == Vec2::ZERO && next.before == Vec2::ZERO;
                marks.extend(edge_marks(last.edge(&next), line, view, px));
            }
        }
        // The point being worked on is the filled one: the first, when a
        // press would close the path.
        let closing = on == On::First;
        let (index, active) = if closing { (0, first) } else { (self.points.len() - 1, last) };
        for handle in [active.before, active.after].into_iter().filter(|h| *h != Vec2::ZERO) {
            let to = active.at + handle;
            marks.push(Overlay::Segment { from: active.at, to, color: SELECTION });
            marks.push(Overlay::Point { at: to, kind: PointMark::Handle });
        }
        let path = pen_path(&self.points, closing && self.press.is_some());
        let target = Target {
            comp: self.sketch.comp,
            node: self.sketch.id,
            shape: Shape::single(path, None, None),
            world: Affine2::IDENTITY,
        };
        marks.extend(target.marks(&[PointId { path: 0, contour: 0, point: index }], view, px));
        marks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::ids;

    fn aim(x: f32, y: f32) -> Aim {
        Aim { at: Vec2::new(x, y), modifiers: Modifiers::default(), spacing: 0.0, per_pixel: 1.0 }
    }

    fn shift(aim: Aim) -> Aim {
        Aim { modifiers: Modifiers { shift: true, ..aim.modifiers }, ..aim }
    }

    fn alt(aim: Aim) -> Aim {
        Aim { modifiers: Modifiers { alt: true, ..aim.modifiers }, ..aim }
    }

    fn click(pen: &mut Pen, at: Aim) -> bool {
        pen.press(&at);
        pen.release()
    }

    /// A pen that clicked at each of `at`.
    fn pen(at: &[(f32, f32)]) -> Pen {
        let mut pen = Pen::new(ids::STAGE, Vec2::ZERO, Affine2::IDENTITY);
        for &(x, y) in at {
            assert!(!click(&mut pen, aim(x, y)));
        }
        pen
    }

    #[test]
    fn a_drag_pulls_both_handles_and_alt_only_the_next_edges() {
        let mut pen = pen(&[(0.0, 0.0)]);
        pen.press(&aim(50.0, 0.0));
        pen.drag(&aim(51.0, 1.0), 3.0);
        assert_eq!(pen.points[1], PenPoint { at: Vec2::new(50.0, 0.0), ..Default::default() }, "a click");
        pen.drag(&aim(60.0, 20.0), 3.0);
        let (at, h) = (Vec2::new(50.0, 0.0), Vec2::new(10.0, 20.0));
        assert_eq!(pen.points[1], PenPoint { at, before: -h, after: h });
        pen.drag(&alt(aim(50.0, 30.0)), 3.0);
        assert_eq!(pen.points[1], PenPoint { at, before: -h, after: Vec2::new(0.0, 30.0) });
        pen.drag(&shift(aim(80.0, 4.0)), 3.0);
        assert_eq!(pen.points[1].after, Vec2::new(30.0, 0.0), "flat");
        assert!(!pen.release());
    }

    #[test]
    fn pressing_the_last_point_takes_its_next_handle_and_the_first_closes() {
        let mut pen = pen(&[(0.0, 0.0), (50.0, 0.0)]);
        pen.points[1] = PenPoint { before: Vec2::X, after: Vec2::Y, ..pen.points[1] };
        assert!(!click(&mut pen, aim(52.0, 1.0)));
        assert_eq!((pen.points[1].before, pen.points[1].after), (Vec2::X, Vec2::ZERO));
        assert_eq!(pen.points.len(), 2);
        pen.press(&aim(1.0, 1.0));
        pen.drag(&aim(0.0, 30.0), 3.0);
        assert_eq!(pen.points[0].before, Vec2::new(0.0, -30.0), "bends the closing edge");
        assert_eq!(pen.points[0].after, Vec2::ZERO, "and leaves the first");
        assert!(pen.release());
    }

    #[test]
    fn a_lone_point_isnt_closed_on() {
        let mut pen = pen(&[(0.0, 0.0)]);
        assert_eq!(pen.on(&aim(0.0, 0.0)), On::Last);
        assert!(!click(&mut pen, aim(0.0, 0.0)));
        assert_eq!(pen.state(), PenState { points: 1, drawable: false });
    }

    #[test]
    fn new_points_land_on_the_grid_and_shift_keeps_to_45_degrees() {
        let mut pen = pen(&[]);
        pen.origin = Vec2::new(3.0, 0.0);
        let on_grid = |x, y| Aim { spacing: 10.0, ..aim(x, y) };
        click(&mut pen, on_grid(12.0, 1.0));
        click(&mut pen, shift(on_grid(52.0, 11.0)));
        click(&mut pen, on_grid(57.0, 4.9));
        let at: Vec<Vec2> = pen.points.iter().map(|p| p.at).collect();
        assert_eq!(at, [Vec2::new(13.0, 0.0), Vec2::new(53.0, 0.0)], "the third is on the second");
    }

    /// Out of the first point's reach but in its grid cell, as zoomed in.
    #[test]
    fn a_press_the_grid_puts_on_the_first_point_closes() {
        let near = |x, y| Aim { spacing: 10.0, per_pixel: 0.25, ..aim(x, y) };
        for origin in [Vec2::ZERO, Vec2::new(0.3, 0.7)] {
            let mut pen = pen(&[]);
            pen.origin = origin;
            for (x, y) in [(40.0, 40.0), (140.0, 40.0), (140.0, 140.0)] {
                click(&mut pen, near(x, y));
            }
            assert_eq!(pen.on(&Aim { spacing: 0.0, ..near(43.0, 43.0) }), On::New, "out of reach");
            assert_eq!(pen.on(&near(43.0, 43.0)), On::First, "for the cursor and the next edge");
            assert_eq!(pen.on(&near(137.0, 137.0)), On::Last);
            assert!(click(&mut pen, near(43.0, 43.0)));
            assert_eq!(pen.points.len(), 3, "and no point on top of it");
        }
    }

    #[test]
    fn cancelling_a_press_puts_the_points_back() {
        let mut pen = pen(&[(0.0, 0.0), (50.0, 0.0)]);
        pen.points[1].after = Vec2::Y;
        let before = pen.points.clone();
        for at in [aim(90.0, 90.0), aim(50.0, 0.0), aim(0.0, 0.0)] {
            pen.press(&at);
            pen.drag(&aim(at.at.x + 30.0, at.at.y), 3.0);
            assert_ne!(pen.points, before);
            assert!(pen.cancel_press());
            assert_eq!(pen.points, before);
            assert!(!pen.release(), "its release does nothing");
        }
        assert!(!pen.cancel_press());
    }

    #[test]
    fn the_next_edge_shows_until_a_press() {
        let segments =
            |marks: Vec<Overlay>| marks.iter().filter(|m| matches!(m, Overlay::Segment { .. })).count();
        let mut pen = pen(&[(0.0, 0.0), (50.0, 0.0)]);
        let marks = |pen: &Pen, aim: Option<Aim>| segments(pen.marks(aim.as_ref(), Affine2::IDENTITY, 1.0));
        assert_eq!(marks(&pen, None), 1);
        assert_eq!(marks(&pen, Some(aim(50.0, 50.0))), 2);
        assert_eq!(marks(&pen, Some(aim(50.0, 0.0))), 1, "over the last point");
        assert_eq!(marks(&pen, Some(aim(0.0, 0.0))), 2, "back to the first");
        pen.press(&aim(50.0, 50.0));
        assert_eq!(marks(&pen, Some(aim(50.0, 50.0))), 2, "now an edge of its own");
    }
}
