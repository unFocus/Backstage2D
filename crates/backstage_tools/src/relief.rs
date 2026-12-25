//! A shape's relief layers in the Properties panel (ADR 0011, DE-23): the
//! list, and the edits that add, change, reorder, and remove them.
//!
//! Relief is part of a shape's art, so every edit is a `SetNodeKind` with
//! the whole shape, which undoes exactly. The model and the edits are plain
//! data, tested without GTK; [`crate::properties`] shows them.

use backstage_core::{CompId, NodeId, NodeKind, PathCmd, Project, ReliefLayer, Shape, StyledPath, Vec2};
use backstage_edit::{Command, Entry, outline};

/// A relief layer's kind, in the order the kind dropdown lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReliefKind {
    Solid,
    Over,
    Soft,
    Line,
}

impl ReliefKind {
    /// The kinds a layer with an outline can switch between, as the kind
    /// dropdown lists them. A line has points, not an outline.
    pub const OUTLINED: [ReliefKind; 3] = [ReliefKind::Solid, ReliefKind::Over, ReliefKind::Soft];

    pub fn of(layer: &ReliefLayer) -> Self {
        match layer {
            ReliefLayer::Solid { .. } => ReliefKind::Solid,
            ReliefLayer::Over { .. } => ReliefKind::Over,
            ReliefLayer::Soft { .. } => ReliefKind::Soft,
            ReliefLayer::Line { .. } => ReliefKind::Line,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ReliefKind::Solid => "Solid",
            ReliefKind::Over => "Over",
            ReliefKind::Soft => "Soft",
            ReliefKind::Line => "Line",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            ReliefKind::Solid => {
                "A new surface at its level, covering what's beneath (an arm in front of a torso)"
            }
            ReliefKind::Over => {
                "Adds to what's beneath, keeping its form (a strap on a torso; negative lift dents)"
            }
            ReliefKind::Soft => "A soft swell with no rim at its edge (a cheek, a pillowed pane)",
            ReliefKind::Line => "A soft raised line, or a groove if its amount is negative",
        }
    }
}

/// One of a layer's numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Measure {
    Level,
    Lift,
    Dome,
    Width,
    Amount,
}

impl Measure {
    pub const ALL: [Measure; 5] =
        [Measure::Level, Measure::Lift, Measure::Dome, Measure::Width, Measure::Amount];

    pub fn label(self) -> &'static str {
        match self {
            Measure::Level => "Level",
            Measure::Lift => "Lift",
            Measure::Dome => "Dome",
            Measure::Width => "Width",
            Measure::Amount => "Amount",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Measure::Level => "The height its surface starts at, in the shape's units",
            Measure::Lift => "How far it rises (negative: sinks) from its edge to its top",
            Measure::Dome => "How far in from its edge it reaches its top (0: a flat top with a hard rim)",
            Measure::Width => "How far in from its edge it reaches its full lift",
            Measure::Amount => "How high the line rises (negative: a groove)",
        }
    }

    /// The spin button's range, step, and decimals. The range is an
    /// editing aid: Properties widens it to show a value outside.
    pub fn range(self) -> (f64, f64) {
        match self {
            Measure::Level => (-500.0, 500.0),
            Measure::Lift | Measure::Amount => (-200.0, 200.0),
            Measure::Dome | Measure::Width => (0.0, 500.0),
        }
    }

    /// A layer's value of this measure, if its kind has it.
    pub fn get(self, layer: &ReliefLayer) -> Option<f32> {
        match (self, layer) {
            (Measure::Level, ReliefLayer::Solid { level, .. }) => Some(*level),
            (
                Measure::Lift,
                ReliefLayer::Solid { lift, .. }
                | ReliefLayer::Over { lift, .. }
                | ReliefLayer::Soft { lift, .. },
            ) => Some(*lift),
            (Measure::Dome, ReliefLayer::Solid { dome, .. } | ReliefLayer::Over { dome, .. }) => Some(*dome),
            (Measure::Width, ReliefLayer::Soft { width, .. } | ReliefLayer::Line { width, .. }) => {
                Some(*width)
            }
            (Measure::Amount, ReliefLayer::Line { amount, .. }) => Some(*amount),
            _ => None,
        }
    }

    fn slot(self, layer: &mut ReliefLayer) -> Option<&mut f32> {
        match (self, layer) {
            (Measure::Level, ReliefLayer::Solid { level, .. }) => Some(level),
            (
                Measure::Lift,
                ReliefLayer::Solid { lift, .. }
                | ReliefLayer::Over { lift, .. }
                | ReliefLayer::Soft { lift, .. },
            ) => Some(lift),
            (Measure::Dome, ReliefLayer::Solid { dome, .. } | ReliefLayer::Over { dome, .. }) => Some(dome),
            (Measure::Width, ReliefLayer::Soft { width, .. } | ReliefLayer::Line { width, .. }) => {
                Some(width)
            }
            (Measure::Amount, ReliefLayer::Line { amount, .. }) => Some(amount),
            _ => None,
        }
    }
}

/// One layer as Properties lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct LayerView {
    pub kind: ReliefKind,
    /// "1 · Soft · path 1", "3 · Line · 2 points", …
    pub label: String,
    /// The measures its kind has, in [`Measure::ALL`]'s order.
    pub measures: Vec<(Measure, f32)>,
}

/// A shape's relief, as Properties shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct ReliefSlot {
    /// In the order they apply: each over the ones before it.
    pub layers: Vec<LayerView>,
    /// How many paths the shape has, for "Soft swell from path N" in the Add menu.
    pub paths: usize,
    /// The paths with a stroke, for "Groove from path N".
    pub stroked: Vec<usize>,
    /// Whether the edited composition is drawn lit; unlit, relief doesn't show.
    pub lit: bool,
}

impl ReliefSlot {
    /// For shapes with at least one path (an empty one has no outline to
    /// start a layer from).
    pub fn build(project: &Project, comp: CompId, kind: &NodeKind) -> Option<Self> {
        let NodeKind::Shape(shape) = kind else { return None };
        if shape.paths.is_empty() {
            return None;
        }
        let layers =
            shape.relief.iter().enumerate().map(|(i, layer)| LayerView::build(shape, i, layer)).collect();
        let stroked = (0..shape.paths.len()).filter(|&i| shape.paths[i].stroke.is_some()).collect();
        let lit = project.lighting_for(None, comp).is_some();
        Some(ReliefSlot { layers, paths: shape.paths.len(), stroked, lit })
    }
}

impl LayerView {
    fn build(shape: &Shape, index: usize, layer: &ReliefLayer) -> Self {
        let kind = ReliefKind::of(layer);
        let source = match layer {
            ReliefLayer::Solid { path, .. }
            | ReliefLayer::Over { path, .. }
            | ReliefLayer::Soft { path, .. } => match shape.paths.iter().position(|p| p.path == *path) {
                Some(i) => format!("path {}", i + 1),
                None => "own outline".to_owned(),
            },
            ReliefLayer::Line { points, .. } => {
                let along =
                    |p: &StyledPath| outline::lines(&p.path).iter().any(|l| outline::same_line(points, l));
                match (shape.paths.iter().position(along), points.len()) {
                    (Some(i), _) => format!("path {}", i + 1),
                    (None, 1) => "1 point".to_owned(),
                    (None, n) => format!("{n} points"),
                }
            }
        };
        LayerView {
            kind,
            label: format!("{} · {} · {}", index + 1, kind.name(), source),
            measures: Measure::ALL.into_iter().filter_map(|m| Some((m, m.get(layer)?))).collect(),
        }
    }
}

/// A change to a shape's relief, as Properties asks for it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ReliefEdit {
    /// A new layer on top, from path `path`'s outline; or for a line, one
    /// along each of its contours, carving its stroke as a groove.
    Add {
        path: usize,
        kind: ReliefKind,
    },
    Set {
        index: usize,
        measure: Measure,
        value: f32,
    },
    /// Switches between the outlined kinds, keeping the outline and lift.
    Kind {
        index: usize,
        kind: ReliefKind,
    },
    /// Applies the layer one step earlier (under the one before it) or later.
    Move {
        index: usize,
        earlier: bool,
    },
    Remove {
        index: usize,
    },
}

/// A `SetNodeKind` making `edit` to `node`'s relief, or `None` if it
/// changes nothing, or `node` isn't a shape (or what it names isn't there).
pub fn relief_edit(project: &Project, comp: CompId, node: NodeId, edit: ReliefEdit) -> Option<Entry> {
    let current = &project.compositions.get(&comp)?.nodes.get(&node)?.kind;
    let NodeKind::Shape(shape) = current else { return None };
    let mut shape = shape.clone();
    apply(&mut shape, edit)?;
    let kind = NodeKind::Shape(shape);
    (kind != *current).then(|| Entry::Do(Command::SetNodeKind { comp, node, kind: Box::new(kind) }))
}

fn apply(shape: &mut Shape, edit: ReliefEdit) -> Option<()> {
    let layers = &mut shape.relief;
    match edit {
        ReliefEdit::Add { path, kind } => {
            let path = shape.paths.get(path)?;
            if kind == ReliefKind::Line {
                layers.extend(outline::grooves(&path.path, path.stroke.as_ref()?.width));
            } else {
                layers.push(new_layer(path.path.clone(), kind)?);
            }
        }
        ReliefEdit::Set { index, measure, value } => {
            if !value.is_finite() {
                return None;
            }
            *measure.slot(layers.get_mut(index)?)? = value;
        }
        ReliefEdit::Kind { index, kind } => {
            let layer = layers.get_mut(index)?;
            *layer = with_kind(layer, kind)?;
        }
        ReliefEdit::Move { index, earlier } => {
            let other = if earlier { index.checked_sub(1)? } else { index + 1 };
            if index >= layers.len() || other >= layers.len() {
                return None;
            }
            layers.swap(index, other);
        }
        ReliefEdit::Remove { index } => {
            if index >= layers.len() {
                return None;
            }
            layers.remove(index);
        }
    }
    Some(())
}

/// A layer of `kind` from `outline`, sized to it: it reaches its top a
/// quarter of the way across the outline's narrower side.
fn new_layer(outline: Vec<PathCmd>, kind: ReliefKind) -> Option<ReliefLayer> {
    let (lo, hi) = control_box(&outline);
    let size = hi - lo;
    // A tenth is plenty for a default.
    let reach = ((size.x.min(size.y) / 4.0 * 10.0).round() / 10.0).max(1.0);
    Some(match kind {
        ReliefKind::Solid => ReliefLayer::Solid { path: outline, level: 0.0, lift: 4.0, dome: reach },
        ReliefKind::Over => ReliefLayer::Over { path: outline, lift: 4.0, dome: reach },
        ReliefKind::Soft => ReliefLayer::Soft { path: outline, lift: 6.0, width: reach },
        ReliefKind::Line => return None,
    })
}

/// The box around a path's points, control points included: close enough
/// for picking a default.
pub(crate) fn control_box(path: &[PathCmd]) -> (Vec2, Vec2) {
    let (mut lo, mut hi) = (Vec2::new(f32::MAX, f32::MAX), Vec2::new(f32::MIN, f32::MIN));
    let mut see = |p: Vec2| {
        lo = Vec2::new(lo.x.min(p.x), lo.y.min(p.y));
        hi = Vec2::new(hi.x.max(p.x), hi.y.max(p.y));
    };
    for cmd in path {
        match *cmd {
            PathCmd::MoveTo(p) | PathCmd::LineTo(p) => see(p),
            PathCmd::QuadTo(c, p) => [c, p].into_iter().for_each(&mut see),
            PathCmd::CubicTo(a, b, p) => [a, b, p].into_iter().for_each(&mut see),
            PathCmd::Close => {}
        }
    }
    if lo.x > hi.x { (Vec2::ZERO, Vec2::ZERO) } else { (lo, hi) }
}

/// `layer` as `kind`, keeping its outline and lift; a solid's dome and a
/// soft swell's width stand for each other. `None` for lines either way.
fn with_kind(layer: &ReliefLayer, kind: ReliefKind) -> Option<ReliefLayer> {
    let (path, level, lift, reach) = match layer.clone() {
        ReliefLayer::Solid { path, level, lift, dome } => (path, level, lift, dome),
        ReliefLayer::Over { path, lift, dome } => (path, 0.0, lift, dome),
        ReliefLayer::Soft { path, lift, width } => (path, 0.0, lift, width),
        ReliefLayer::Line { .. } => return None,
    };
    Some(match kind {
        ReliefKind::Solid => ReliefLayer::Solid { path, level, lift, dome: reach },
        ReliefKind::Over => ReliefLayer::Over { path, lift, dome: reach },
        ReliefKind::Soft => ReliefLayer::Soft { path, lift, width: reach },
        ReliefKind::Line => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::sample::{self, ids::*};

    fn relief(project: &Project, node: NodeId) -> &[ReliefLayer] {
        match &project.compositions[&STAGE].nodes[&node].kind {
            NodeKind::Shape(shape) => &shape.relief,
            other => panic!("not a shape: {other:?}"),
        }
    }

    /// Applies `edit` to `node`, checks that its inverse gives back the
    /// whole project, and returns the edited project.
    fn edited(project: &Project, node: NodeId, edit: ReliefEdit) -> Project {
        let Some(Entry::Do(cmd)) = relief_edit(project, STAGE, node, edit) else {
            panic!("no edit for {edit:?}")
        };
        let mut after = project.clone();
        let inverse = cmd.apply(&mut after).unwrap();
        let mut undone = after.clone();
        inverse.apply(&mut undone).unwrap();
        assert_eq!(undone, *project, "{edit:?} undoes exactly");
        after
    }

    #[test]
    fn the_lit_grounds_layers_are_listed_in_order() {
        let project = sample::lit();
        let kind = &project.compositions[&STAGE].nodes[&GROUND].kind;
        let slot = ReliefSlot::build(&project, STAGE, kind).unwrap();
        assert!(slot.lit);
        assert_eq!(slot.paths, 1);
        assert_eq!(slot.layers.len(), 15);
        assert_eq!(slot.layers[0].label, "1 · Soft · path 1");
        assert_eq!(slot.layers[0].measures, vec![(Measure::Lift, 10.0), (Measure::Width, 14.0)]);
        assert_eq!(slot.layers[1].label, "2 · Line · 2 points");
        assert_eq!(slot.layers[1].measures, vec![(Measure::Width, 4.0), (Measure::Amount, -3.0)]);

        let pillow = &project.compositions[&STAGE].nodes[&LIT_PILLOW].kind;
        let slot = ReliefSlot::build(&project, STAGE, pillow).unwrap();
        assert_eq!(slot.layers[0].label, "1 · Soft · path 1", "the same outline as its path");
    }

    #[test]
    fn only_shapes_with_paths_have_relief_and_unlit_projects_say_so() {
        let project = sample::bounce();
        let ground = &project.compositions[&STAGE].nodes[&GROUND].kind;
        let slot = ReliefSlot::build(&project, STAGE, ground).unwrap();
        assert!(!slot.lit);
        assert!(slot.layers.is_empty());
        let instance = &project.compositions[&STAGE].nodes[&FREE_BALL].kind;
        assert_eq!(ReliefSlot::build(&project, STAGE, instance), None);
        assert_eq!(ReliefSlot::build(&project, STAGE, &NodeKind::Shape(Shape::default())), None);
    }

    #[test]
    fn adding_copies_a_paths_outline_sized_to_it() {
        let project = sample::lit();
        let after = edited(&project, LIT_PILLOW, ReliefEdit::Add { path: 0, kind: ReliefKind::Over });
        let layers = relief(&after, LIT_PILLOW);
        assert_eq!(layers.len(), 2, "on top of the one it had");
        let ReliefLayer::Over { path, lift, dome } = &layers[1] else { panic!("{:?}", layers[1]) };
        let NodeKind::Shape(shape) = &project.compositions[&STAGE].nodes[&LIT_PILLOW].kind else { panic!() };
        assert_eq!(*path, shape.paths[0].path);
        assert_eq!((*lift, *dome), (4.0, 30.0), "a quarter of the pane's 120 wide");

        let after = edited(&project, GROUND, ReliefEdit::Add { path: 0, kind: ReliefKind::Solid });
        let ReliefLayer::Solid { level, dome, .. } = relief(&after, GROUND)[15] else { panic!() };
        assert_eq!(level, 0.0);
        assert!(dome > 1.0, "sized to the ground");

        assert_eq!(
            relief_edit(&project, STAGE, GROUND, ReliefEdit::Add { path: 1, kind: ReliefKind::Soft }),
            None
        );
        let line = ReliefEdit::Add { path: 0, kind: ReliefKind::Line };
        assert_eq!(relief_edit(&project, STAGE, GROUND, line), None, "a groove needs a stroke");
    }

    #[test]
    fn a_stroked_path_is_carved_as_a_groove() {
        let mut project = sample::lit();
        let ground = project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap();
        let NodeKind::Shape(shape) = &mut ground.kind else { panic!() };
        let path = vec![PathCmd::MoveTo(Vec2::ZERO), PathCmd::LineTo(Vec2::new(9.0, 0.0))];
        let stroke = backstage_core::Stroke::solid(backstage_core::Color::BLACK, 0.55);
        shape.paths.push(StyledPath::new(path, None, Some(stroke)));
        let slot =
            |p: &Project| ReliefSlot::build(p, STAGE, &p.compositions[&STAGE].nodes[&GROUND].kind).unwrap();
        assert_eq!(slot(&project).stroked, [1], "not the ground itself, which has only a fill");
        let after = edited(&project, GROUND, ReliefEdit::Add { path: 1, kind: ReliefKind::Line });
        let layer = &slot(&after).layers[15];
        assert_eq!(layer.label, "16 · Line · path 2");
        assert_eq!(layer.measures, [(Measure::Width, 0.55), (Measure::Amount, -0.83)]);
    }

    #[test]
    fn a_new_layers_reach_is_what_its_field_shows() {
        let outline = backstage_core::shape::rect_path(Vec2::new(0.0, 0.0), Vec2::new(45.0, 80.0));
        let Some(ReliefLayer::Soft { width, .. }) = new_layer(outline, ReliefKind::Soft) else { panic!() };
        assert_eq!(width, 11.3, "45 / 4, to a tenth");
        let dot = vec![PathCmd::MoveTo(Vec2::new(3.0, 3.0))];
        let Some(ReliefLayer::Over { dome, .. }) = new_layer(dot, ReliefKind::Over) else { panic!() };
        assert_eq!(dome, 1.0, "at least 1");
    }

    #[test]
    fn setting_a_measure_changes_only_it() {
        let project = sample::lit();
        let set = |index, measure, value| ReliefEdit::Set { index, measure, value };
        let after = edited(&project, GROUND, set(0, Measure::Lift, 20.0));
        let before = relief(&project, GROUND);
        let layers = relief(&after, GROUND);
        assert_eq!(
            layers[0],
            ReliefLayer::Soft {
                path: match &before[0] {
                    ReliefLayer::Soft { path, .. } => path.clone(),
                    _ => unreachable!(),
                },
                lift: 20.0,
                width: 14.0
            }
        );
        assert_eq!(layers[1..], before[1..]);

        let after = edited(&project, GROUND, set(3, Measure::Amount, 5.0));
        assert_eq!(Measure::Amount.get(&relief(&after, GROUND)[3]), Some(5.0));

        assert_eq!(relief_edit(&project, STAGE, GROUND, set(0, Measure::Lift, 10.0)), None, "unchanged");
        assert_eq!(
            relief_edit(&project, STAGE, GROUND, set(0, Measure::Dome, 1.0)),
            None,
            "soft has no dome"
        );
        assert_eq!(relief_edit(&project, STAGE, GROUND, set(0, Measure::Lift, f32::NAN)), None);
        assert_eq!(relief_edit(&project, STAGE, GROUND, set(15, Measure::Lift, 1.0)), None, "no such layer");
        let gone = NodeId::from_raw(1);
        assert_eq!(relief_edit(&project, STAGE, gone, set(0, Measure::Lift, 1.0)), None);
        assert_eq!(relief_edit(&project, STAGE, FREE_BALL, set(0, Measure::Lift, 1.0)), None, "not a shape");
    }

    #[test]
    fn switching_kinds_keeps_the_outline_lift_and_reach() {
        let project = sample::lit();
        let kind = |index, kind| ReliefEdit::Kind { index, kind };
        let solid = edited(&project, LIT_PILLOW, kind(0, ReliefKind::Solid));
        let ReliefLayer::Solid { level, lift, dome, .. } = relief(&solid, LIT_PILLOW)[0] else { panic!() };
        assert_eq!((level, lift, dome), (0.0, 10.0, 30.0), "width became dome");
        let over = edited(&solid, LIT_PILLOW, kind(0, ReliefKind::Over));
        let soft = edited(&over, LIT_PILLOW, kind(0, ReliefKind::Soft));
        assert_eq!(relief(&soft, LIT_PILLOW), relief(&project, LIT_PILLOW), "round trip");

        assert_eq!(relief_edit(&project, STAGE, LIT_PILLOW, kind(0, ReliefKind::Soft)), None, "already");
        assert_eq!(relief_edit(&project, STAGE, GROUND, kind(1, ReliefKind::Soft)), None, "a line stays one");
        assert_eq!(relief_edit(&project, STAGE, GROUND, kind(0, ReliefKind::Line)), None);
    }

    #[test]
    fn layers_move_and_go_within_the_stack() {
        let project = sample::lit();
        let before = relief(&project, GROUND).to_vec();
        let after = edited(&project, GROUND, ReliefEdit::Move { index: 0, earlier: false });
        assert_eq!(relief(&after, GROUND)[0], before[1]);
        assert_eq!(relief(&after, GROUND)[1], before[0]);
        let back = edited(&after, GROUND, ReliefEdit::Move { index: 1, earlier: true });
        assert_eq!(relief(&back, GROUND), before);
        let edge = |index, earlier| relief_edit(&project, STAGE, GROUND, ReliefEdit::Move { index, earlier });
        assert_eq!(edge(0, true), None, "already first");
        assert_eq!(edge(14, false), None, "already last");
        assert_eq!(edge(15, true), None, "no such layer");

        let after = edited(&project, GROUND, ReliefEdit::Remove { index: 0 });
        assert_eq!(relief(&after, GROUND), &before[1..]);
        let last = edited(&project, GROUND, ReliefEdit::Remove { index: 14 });
        assert_eq!(relief(&last, GROUND), &before[..14]);
        assert_eq!(relief_edit(&project, STAGE, GROUND, ReliefEdit::Remove { index: 15 }), None);
    }
}
