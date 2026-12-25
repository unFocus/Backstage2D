//! Drawing modes (DE-7): what a shape just drawn does to those it's over.
//! Decided when it's committed, as one entry; moving a shape never changes
//! another. The cutting and joining are [`crate::combine`]'s.

use crate::carve::drawn_order;
use crate::combine::{Picked, cut_from, flat, reshaped, unfilled};
use crate::command::Command;
use crate::edit::At;
use crate::region::{Failed, Op, Region};
use backstage_core::editor;
use backstage_core::eval::{evaluate_from, local_matrix};
use backstage_core::id::{CompId, MaterialId, NodeId};
use backstage_core::node::{NodeKind, Props};
use backstage_core::project::{Composition, Project};
use backstage_core::shape::{Paint, Shape};
use glam::Affine2;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum DrawMode {
    /// Joins what looks the same, and is cut out of what doesn't.
    #[default]
    Merge,
    /// Joins the topmost shape it's over, whatever that looks like.
    Add,
    /// Only leaves its hole.
    Cut,
    /// Touches nothing.
    Separate,
}

impl DrawMode {
    pub const ALL: [DrawMode; 4] = [DrawMode::Merge, DrawMode::Add, DrawMode::Cut, DrawMode::Separate];
}

/// What drawing a shape comes to.
#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    /// `None` if it changes nothing.
    pub command: Option<Command>,
    /// What's selected then: the new shape, or the one it joined. `None`
    /// leaves the selection alone.
    pub select: Option<NodeId>,
    /// What happened, for the status line.
    pub notice: String,
}

/// What `add` (an `AddNode` of a shape to the root, as `draw_shape` and
/// `draw_path` make) comes to in `mode`, with everything where it is at
/// playhead `at`.
///
/// It touches the unlocked shapes with a fill that are the root's own
/// children, or with one shape in a group `selected`, only that. A line
/// touches nothing, nor does an outline, unless it cuts. Neither the drawn
/// shape's stroke nor its fill outlives a join: the shape joined keeps its
/// look.
pub fn draw_into(
    project: &Project,
    comp: CompId,
    at: &At,
    add: Command,
    mode: DrawMode,
    selected: &[NodeId],
) -> Drawn {
    let separate = |add: Command, notice: &str| {
        let select = if let Command::AddNode { id, .. } = &add { Some(*id) } else { None };
        Drawn { command: Some(add), select, notice: notice.to_owned() }
    };
    const ALONE: &str = "Drawn as a shape of its own";
    let result = match Drawing::new(project, comp, at, &add, selected) {
        Some(drawing) => match mode {
            DrawMode::Cut => return drawing.cut(),
            DrawMode::Merge if drawing.fill.is_some() => drawing.merge(&add),
            DrawMode::Add if drawing.fill.is_some() => drawing.join_topmost(),
            _ => Ok(None),
        },
        None => Ok(None),
    };
    match result {
        Ok(Some(drawn)) => drawn,
        Ok(None) => separate(add, ALONE),
        Err(Failed) => separate(add, "Curves didn't work out: drawn separately"),
    }
}

/// A shape that encloses something, and what it could touch.
struct Drawing<'p> {
    comp: CompId,
    composition: &'p Composition,
    fill: Option<Paint>,
    drawn: Shape,
    world: Affine2,
    /// The lowest first.
    targets: Vec<Target<'p>>,
}

struct Target<'p> {
    picked: Picked<'p>,
    props: Props,
}

impl<'p> Drawing<'p> {
    /// `None` if it can't touch anything.
    fn new(project: &'p Project, comp: CompId, at: &At, add: &Command, selected: &[NodeId]) -> Option<Self> {
        let Command::AddNode { parent, node, .. } = add else { return None };
        let NodeKind::Shape(shape) = &node.kind else { return None };
        let composition = project.compositions.get(&comp)?;
        let scene = evaluate_from(project, &at.state(comp), comp, at.clock);
        let flags = editor::effective(composition);
        let world = scene.nodes.get(parent)?.world * local_matrix(&node.rest.transform);
        let drawn = Picked { id: composition.root, path: Vec::new(), shape, world };
        if flat(world) || !drawn.encloses() {
            return None;
        }
        let order = drawn_order(composition);
        // Root, group, shape: one in a group is changed only when it's picked.
        let inside = match selected {
            [one] => order.iter().find(|(id, path)| id == one && path.len() > 2),
            _ => None,
        };
        let inside = inside.map(|(id, _)| *id).filter(|id| shape_of(composition, *id).is_some());
        let targets = order.into_iter().filter_map(|(id, path)| {
            let theirs = shape_of(composition, id)?;
            let state = scene.nodes.get(&id)?;
            let flags = flags.get(&id).copied().unwrap_or_default();
            let mine = inside.map_or(path.len() == 2, |inside| inside == id);
            let open = state.props.visible && !flags.locked && !flags.hidden && !flat(state.world);
            (mine && open && !unfilled(theirs)).then_some(Target {
                picked: Picked { id, path, shape: theirs, world: state.world },
                props: state.props,
            })
        });
        let targets = targets.collect();
        let fill = shape.paths.iter().find_map(|p| p.fill.clone());
        Some(Self { comp, composition, fill, drawn: shape.clone(), world, targets })
    }

    fn drawn(&self) -> Picked<'_> {
        Picked { id: self.composition.root, path: Vec::new(), shape: &self.drawn, world: self.world }
    }

    /// Whether it's over some of what `target` fills.
    fn over(&self, target: &Target) -> Result<bool, Failed> {
        let region = self.drawn().region(target.picked.world)?;
        // The cheap test first: most shapes are nowhere near.
        for path in target.picked.shape.paths.iter().filter(|p| p.fill.is_some()) {
            if Region::of(&path.path, Default::default())?.near(&region)
                && Region::of(&path.path, path.fill_rule)?.overlaps(&region)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn name(&self, id: NodeId) -> &str {
        &self.composition.nodes[&id].name
    }

    fn set(&self, node: NodeId, shape: Shape) -> Command {
        Command::SetNodeKind { comp: self.comp, node, kind: Box::new(NodeKind::Shape(shape)) }
    }

    fn cut(&self) -> Drawn {
        let refused = |notice: String| Drawn { command: None, select: None, notice };
        let mut commands = Vec::new();
        for target in &self.targets {
            let Picked { id, shape, .. } = target.picked;
            let mut left = shape.clone();
            let cut =
                self.drawn().region(target.picked.world).and_then(|hole| cut_from(&mut left, shape, &hole));
            match cut {
                Err(Failed) => return refused(format!("Couldn't work out the curves of {}", self.name(id))),
                Ok(true) if unfilled(&left) => {
                    return refused(format!("Nothing would be left of {}", self.name(id)));
                }
                Ok(true) => commands.push(self.set(id, left)),
                Ok(false) => {}
            }
        }
        match commands.len() {
            0 => refused("No unlocked shape there to cut".into()),
            n => Drawn { notice: cut_from_text(n), command: Some(Command::Batch(commands)), select: None },
        }
    }

    fn join_topmost(&self) -> Result<Option<Drawn>, Failed> {
        for target in self.targets.iter().rev() {
            if self.over(target)? {
                let region = self.drawn().region(target.picked.world)?;
                let commands = self.grown(target, &region)?.into_iter().collect();
                return Ok(Some(self.joined(target, commands, 0)));
            }
        }
        Ok(None)
    }

    /// `target` with `region` joined to it, if that changes it.
    fn grown(&self, target: &Target, region: &Region) -> Result<Option<Command>, Failed> {
        let shape = reshaped(target.picked.shape, region, Op::Union)?;
        Ok(shape.map(|shape| self.set(target.picked.id, shape)))
    }

    fn joined(&self, target: &Target, commands: Vec<Command>, cut: usize) -> Drawn {
        let id = target.picked.id;
        let mut notice = match commands.len() {
            0 => format!("{} covers that already", self.name(id)),
            _ => format!("Joined to {}", self.name(id)),
        };
        if cut > 0 {
            notice = format!("{notice}, {}", cut_from_text(cut).to_lowercase());
        }
        let command = (!commands.is_empty()).then_some(Command::Batch(commands));
        Drawn { command, select: Some(id), notice }
    }

    fn merge(&self, add: &Command) -> Result<Option<Drawn>, Failed> {
        let look = (self.fill.clone(), self.drawn.paths.iter().find_map(|p| p.material));
        let (mut same, mut others) = (Vec::new(), Vec::new());
        for (i, target) in self.targets.iter().enumerate() {
            if self.over(target)? {
                if target.looks(&look) { same.push(i) } else { others.push(i) }
            }
        }
        // What it hides whole stays: nothing shows that it's there, and
        // moving the new shape off gives it back.
        let mut commands = Vec::new();
        for &i in &others {
            let Picked { id, shape, world, .. } = self.targets[i].picked;
            let mut left = shape.clone();
            cut_from(&mut left, shape, &self.drawn().region(world)?)?;
            if !unfilled(&left) && left != *shape {
                commands.push(self.set(id, left));
            }
        }
        let cut = commands.len();
        let Some(top) = same.pop() else {
            if cut == 0 {
                return Ok(None);
            }
            commands.push(add.clone());
            let select = if let Command::AddNode { id, .. } = add { Some(*id) } else { None };
            return Ok(Some(Drawn {
                command: Some(Command::Batch(commands)),
                select,
                notice: cut_from_text(cut),
            }));
        };
        let grower = &self.targets[top];
        let world = grower.picked.world;
        let mut region = self.drawn().region(world)?;
        let mut taken = Vec::new();
        // The nearest below first: one that stays is between the rest and
        // the grower.
        for &i in same.iter().rev() {
            let target = &self.targets[i];
            if self.plain(target, grower) && !self.anything_between(target, grower, &taken)? {
                region = region.combined(&target.picked.region(world)?, Op::Union)?;
                taken.push(target.picked.id);
            }
        }
        commands.extend(self.grown(grower, &region)?);
        commands.extend(taken.iter().map(|&node| Command::RemoveNode { comp: self.comp, node }));
        Ok(Some(self.joined(grower, commands, cut)))
    }

    /// Whether nothing is lost if `target` becomes part of `grower`, which
    /// has its fill.
    fn plain(&self, target: &Target, grower: &Target) -> bool {
        let id = target.picked.id;
        let animated = self.composition.animations.values().any(|a| a.tracks.iter().any(|t| t.node == id));
        let ([path], [theirs, ..]) = (&target.picked.shape.paths[..], &grower.picked.shape.paths[..]) else {
            return false;
        };
        let stroke = match &path.stroke {
            None => theirs.stroke.is_none(),
            // Widths and gradients are in the shape's own units.
            Some(stroke) => {
                let (a, b) = (target.picked.world.matrix2, grower.picked.world.matrix2);
                matches!(stroke.paint, Paint::Solid(_))
                    && theirs.stroke.as_ref() == Some(stroke)
                    && a.abs_diff_eq(b, 1e-4)
            }
        };
        stroke
            && !animated
            && target.picked.shape.relief.is_empty()
            && self.composition.nodes[&id].children.is_empty()
    }

    /// Whether raising `low` to `high`'s place could cover something drawn
    /// between them. Only shapes can be measured here, so any other node
    /// counts. `taken` are going too.
    fn anything_between(&self, low: &Target, high: &Target, taken: &[NodeId]) -> Result<bool, Failed> {
        let order = drawn_order(self.composition);
        let place = |t: &Target| order.iter().position(|(id, _)| *id == t.picked.id).unwrap_or_default();
        for (id, _) in &order[place(low) + 1..place(high)] {
            if taken.contains(id) {
                continue;
            }
            let Some(target) = self.targets.iter().find(|t| t.picked.id == *id) else { return Ok(true) };
            let world = target.picked.world;
            if target.picked.region(world)?.near(&low.picked.region(world)?) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

impl Target<'_> {
    /// Whether all its fills are `look`, shown as they are.
    fn looks(&self, look: &(Option<Paint>, Option<MaterialId>)) -> bool {
        let shown =
            Props { transform: self.props.transform, drawing: self.props.drawing, ..Props::default() };
        let mut fills = self.picked.shape.paths.iter().filter(|p| p.fill.is_some());
        self.props == shown && fills.all(|p| (&p.fill, &p.material) == (&look.0, &look.1))
    }
}

fn shape_of(composition: &Composition, id: NodeId) -> Option<&Shape> {
    match &composition.nodes.get(&id)?.kind {
        NodeKind::Shape(shape) => Some(shape),
        _ => None,
    }
}

fn cut_from_text(shapes: usize) -> String {
    match shapes {
        1 => "Cut from 1 shape".into(),
        n => format!("Cut from {n} shapes"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{DrawPaint, Figure, draw_shape};
    use backstage_core::animation::{Animation, Ease, Key, LoopMode, Property, Track, Value};
    use backstage_core::geom::{Color, Vec2};
    use backstage_core::id::AnimId;
    use backstage_core::node::Node;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::shape::{ReliefLayer, StyledPath, rect_path};
    use backstage_core::time::Time;

    const NEW: NodeId = NodeId::from_raw(0xd0a0);
    const LOW: NodeId = NodeId::from_raw(0xd0a1);
    const MID: NodeId = NodeId::from_raw(0xd0a2);
    const TOP: NodeId = NodeId::from_raw(0xd0a3);
    const GROUP: NodeId = NodeId::from_raw(0xd0a4);
    const INNER: NodeId = NodeId::from_raw(0xd0a5);
    const NOW: At = At { anim: None, clock: Time::ZERO };
    const RED: Color = Color::rgb8(0xff, 0, 0);
    const BLUE: Color = Color::rgb8(0, 0, 0xff);

    fn v(x: f32, y: f32) -> Vec2 {
        Vec2::new(x, y)
    }

    /// The sample with `shapes` beside its art, in order: 100 square, each
    /// at its x and y 1000, of its colour.
    fn project(shapes: &[(NodeId, NodeId, f32, Color)]) -> Project {
        let mut project = sample::bounce();
        for &(parent, id, x, color) in shapes {
            let kind =
                NodeKind::Shape(Shape::rect(Vec2::ZERO, v(100.0, 100.0), Some(Paint::Solid(color)), None));
            add(&mut project, parent, id, kind, v(x, 1000.0));
        }
        project
    }

    fn add(project: &mut Project, parent: NodeId, id: NodeId, kind: NodeKind, at: Vec2) {
        let index = project.compositions[&STAGE].nodes[&parent].children.len();
        let node = Box::new(Node::new(format!("{id}"), kind).with_rest(Props::at(at.x, at.y)));
        Command::AddNode { comp: STAGE, parent, index, id, node }.apply(project).unwrap();
    }

    fn node(project: &mut Project, id: NodeId) -> &mut Node {
        project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&id).unwrap()
    }

    fn path(project: &mut Project, id: NodeId) -> &mut StyledPath {
        let NodeKind::Shape(shape) = &mut node(project, id).kind else { panic!() };
        &mut shape.paths[0]
    }

    fn there(project: &Project, id: NodeId) -> bool {
        project.compositions[&STAGE].nodes.contains_key(&id)
    }

    /// How much `id` fills.
    fn area(project: &Project, id: NodeId) -> f32 {
        let shape = shape_of(&project.compositions[&STAGE], id).unwrap();
        let filled = shape.paths.iter().filter(|p| p.fill.is_some());
        filled.map(|p| Region::of(&p.path, p.fill_rule).unwrap().area()).sum()
    }

    /// Draws a red rectangle, from `x` across `width`, 1020 to 1070 down,
    /// checks that undoing it gives back the whole project, and returns
    /// what it made.
    fn draw(project: &Project, x: f32, width: f32, mode: DrawMode, selected: &[NodeId]) -> (Project, Drawn) {
        let paint = DrawPaint { fill: RED, outlined: false, ..Default::default() };
        draw_with(project, Figure::Rectangle, (v(x, 1020.0), v(x + width, 1070.0)), &paint, mode, selected)
    }

    fn draw_with(
        project: &Project,
        figure: Figure,
        ends: (Vec2, Vec2),
        paint: &DrawPaint,
        mode: DrawMode,
        selected: &[NodeId],
    ) -> (Project, Drawn) {
        let add = draw_shape(project, STAGE, NEW, figure, ends, Affine2::IDENTITY, paint).unwrap();
        let drawn = draw_into(project, STAGE, &NOW, add, mode, selected);
        let mut after = project.clone();
        if let Some(command) = &drawn.command {
            let undo = command.apply(&mut after).unwrap();
            let mut back = after.clone();
            undo.apply(&mut back).unwrap();
            assert_eq!(back, *project);
        }
        (after, drawn)
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1.0
    }

    #[test]
    fn a_merge_joins_the_same_look_and_cuts_the_rest() {
        let project = project(&[(STAGE_ROOT, LOW, 1000.0, RED), (STAGE_ROOT, TOP, 1120.0, BLUE)]);
        // 50 into the red one, 20 of gap, and 30 into the blue one.
        let (after, drawn) = draw(&project, 1050.0, 100.0, DrawMode::Merge, &[]);
        assert_eq!(drawn.select, Some(LOW));
        assert_eq!(drawn.notice, format!("Joined to {LOW}, cut from 1 shape"));
        assert!(!there(&after, NEW), "part of the red one");
        assert!(near(area(&after, LOW), 12500.0) && near(area(&after, TOP), 8500.0));
    }

    #[test]
    fn with_nothing_to_join_a_merge_cuts_and_stays_itself() {
        let project = project(&[(STAGE_ROOT, LOW, 1000.0, BLUE)]);
        let (after, drawn) = draw(&project, 1050.0, 100.0, DrawMode::Merge, &[]);
        assert_eq!(drawn.select, Some(NEW));
        assert!(near(area(&after, NEW), 5000.0) && near(area(&after, LOW), 7500.0));
        let (after, drawn) = draw(&project, 1300.0, 100.0, DrawMode::Merge, &[]);
        assert_eq!((drawn.select, area(&after, LOW)), (Some(NEW), area(&project, LOW)), "over nothing");
        // Hidden whole, it's kept.
        let ends = (v(990.0, 990.0), v(1110.0, 1110.0));
        let paint = DrawPaint { fill: RED, ..Default::default() };
        let (after, _) = draw_with(&project, Figure::Rectangle, ends, &paint, DrawMode::Merge, &[]);
        assert!(there(&after, NEW));
        assert_eq!(area(&after, LOW), area(&project, LOW));
    }

    #[test]
    fn material_and_opacity_are_part_of_the_look() {
        let plain = project(&[(STAGE_ROOT, LOW, 1000.0, RED)]);
        let stone = MaterialId::from_raw(0xd0b0);
        let mut project = plain.clone();
        project.materials.insert(stone, backstage_core::Material::new("stone"));
        path(&mut project, LOW).material = Some(stone);
        assert_eq!(draw(&project, 1050.0, 100.0, DrawMode::Merge, &[]).1.select, Some(NEW));
        assert_eq!(
            draw(&project, 1050.0, 100.0, DrawMode::Add, &[]).1.select,
            Some(LOW),
            "adding doesn't ask"
        );
        let mut project = plain;
        node(&mut project, LOW).rest.opacity = 0.5;
        assert_eq!(draw(&project, 1050.0, 100.0, DrawMode::Merge, &[]).1.select, Some(NEW));
    }

    #[test]
    fn a_merge_bridges_shapes_that_have_nothing_to_lose() {
        let two = project(&[(STAGE_ROOT, LOW, 1000.0, RED), (STAGE_ROOT, TOP, 1120.0, RED)]);
        let (after, drawn) = draw(&two, 1050.0, 100.0, DrawMode::Merge, &[]);
        assert_eq!(drawn.select, Some(TOP));
        assert!(!there(&after, LOW) && near(area(&after, TOP), 21000.0));

        let kept = |project: &Project, why: &str| {
            let (after, drawn) = draw(project, 1050.0, 100.0, DrawMode::Merge, &[]);
            assert_eq!(drawn.select, Some(TOP), "{why}");
            assert_eq!(area(&after, LOW), area(project, LOW), "{why}");
        };
        let mut relief = two.clone();
        let NodeKind::Shape(shape) = &mut node(&mut relief, LOW).kind else { panic!() };
        let outline = rect_path(Vec2::ZERO, v(100.0, 100.0));
        shape.relief.push(ReliefLayer::Soft { path: outline, lift: 4.0, width: 3.0 });
        kept(&relief, "relief");
        let mut moving = two.clone();
        let mut spin = Animation::new("spin", Time::from_secs(1), LoopMode::Loop);
        let keys = vec![Key::new(Time::ZERO, Value::Number(0.0), Ease::Linear)];
        spin.tracks.push(Track { node: LOW, property: Property::Rotation, keys });
        let stage = moving.compositions.get_mut(&STAGE).unwrap();
        stage.animations.insert(AnimId::from_raw(0xd0591), spin);
        kept(&moving, "animation");
        let mut parent = two.clone();
        add(&mut parent, LOW, INNER, NodeKind::Group, Vec2::ZERO);
        kept(&parent, "children");
        // Raised to the top one's place, it would cover this.
        let between = project(&[
            (STAGE_ROOT, LOW, 1000.0, RED),
            (STAGE_ROOT, MID, 950.0, BLUE),
            (STAGE_ROOT, TOP, 1120.0, RED),
        ]);
        kept(&between, "something over it");
    }

    #[test]
    fn adding_joins_the_topmost_and_takes_its_look() {
        let project = project(&[(STAGE_ROOT, LOW, 1000.0, RED), (STAGE_ROOT, TOP, 1050.0, BLUE)]);
        let (after, drawn) = draw(&project, 1080.0, 100.0, DrawMode::Add, &[]);
        assert_eq!(drawn.select, Some(TOP));
        assert!(near(area(&after, TOP), 11500.0));
        assert_eq!(area(&after, LOW), area(&project, LOW));
        assert_eq!(path(&mut after.clone(), TOP).fill, Some(Paint::Solid(BLUE)));
        let (_, drawn) = draw(&project, 1060.0, 20.0, DrawMode::Add, &[]);
        assert_eq!((drawn.command, drawn.select), (None, Some(TOP)), "it's all there already");
        assert_eq!(draw(&project, 1300.0, 20.0, DrawMode::Add, &[]).1.select, Some(NEW), "over nothing");
    }

    #[test]
    fn a_cut_leaves_only_its_hole() {
        let project = project(&[(STAGE_ROOT, LOW, 1000.0, RED), (STAGE_ROOT, TOP, 1050.0, BLUE)]);
        let (after, drawn) = draw(&project, 1060.0, 20.0, DrawMode::Cut, &[LOW]);
        assert_eq!((drawn.select, drawn.notice.as_str()), (None, "Cut from 2 shapes"));
        assert!(!there(&after, NEW));
        assert!(near(area(&after, LOW), 9000.0) && near(area(&after, TOP), 9000.0));
        // Paint doesn't matter: an outline cuts too.
        let bare = DrawPaint { filled: false, ..Default::default() };
        let ends = (v(1060.0, 1020.0), v(1080.0, 1070.0));
        let (outlined, _) = draw_with(&project, Figure::Rectangle, ends, &bare, DrawMode::Cut, &[]);
        assert_eq!(outlined, after);

        let (_, drawn) = draw(&project, 1300.0, 20.0, DrawMode::Cut, &[]);
        assert_eq!((drawn.command, drawn.notice.as_str()), (None, "No unlocked shape there to cut"));
        let ends = (v(990.0, 990.0), v(1110.0, 1110.0));
        let (_, drawn) = draw_with(&project, Figure::Rectangle, ends, &bare, DrawMode::Cut, &[]);
        assert_eq!((drawn.command, drawn.notice), (None, format!("Nothing would be left of {LOW}")));
    }

    #[test]
    fn separate_shapes_lines_and_outlines_touch_nothing() {
        let project = project(&[(STAGE_ROOT, LOW, 1000.0, RED)]);
        let alone = |(after, drawn): (Project, Drawn), why: &str| {
            assert_eq!(drawn.select, Some(NEW), "{why}");
            assert!(there(&after, NEW), "{why}");
            assert_eq!(area(&after, LOW), area(&project, LOW), "{why}");
        };
        alone(draw(&project, 1050.0, 100.0, DrawMode::Separate, &[LOW]), "separate");
        let ends = (v(1050.0, 1020.0), v(1150.0, 1070.0));
        let paint = DrawPaint { fill: RED, ..Default::default() };
        for mode in DrawMode::ALL {
            alone(draw_with(&project, Figure::Line, ends, &paint, mode, &[]), "a line");
        }
        let bare = DrawPaint { filled: false, ..paint };
        for mode in [DrawMode::Merge, DrawMode::Add] {
            alone(draw_with(&project, Figure::Rectangle, ends, &bare, mode, &[]), "an outline");
        }
    }

    #[test]
    fn locks_and_groups_keep_shapes_out_of_reach() {
        let mut project = project(&[(STAGE_ROOT, LOW, 1000.0, BLUE)]);
        add(&mut project, STAGE_ROOT, GROUP, NodeKind::Group, v(1000.0, 1000.0));
        let square = Shape::rect(Vec2::ZERO, v(100.0, 100.0), Some(Paint::Solid(BLUE)), None);
        add(&mut project, GROUP, INNER, NodeKind::Shape(square), Vec2::ZERO);
        let cut = |project: &Project, selected: &[NodeId]| {
            let (after, _) = draw(project, 1050.0, 20.0, DrawMode::Cut, selected);
            [LOW, INNER].map(|id| area(&after, id) < area(project, id) - 1.0)
        };
        assert_eq!(cut(&project, &[]), [true, false]);
        assert_eq!(cut(&project, &[GROUP]), [true, false], "a group isn't the shape in it");
        assert_eq!(cut(&project, &[INNER]), [false, true], "only the one selected");
        assert_eq!(cut(&project, &[INNER, LOW]), [true, false]);
        node(&mut project, GROUP).editor.locked = true;
        assert_eq!(cut(&project, &[INNER]), [false, false]);
        node(&mut project, LOW).editor.locked = true;
        assert_eq!(cut(&project, &[]), [false, false]);
        node(&mut project, LOW).editor = Default::default();
        node(&mut project, LOW).rest.visible = false;
        assert_eq!(cut(&project, &[]), [false, false]);
    }

    #[test]
    fn curves_that_dont_work_out_are_drawn_separately() {
        let mut project = project(&[(STAGE_ROOT, LOW, 1000.0, BLUE)]);
        path(&mut project, LOW).path[1] = backstage_core::shape::PathCmd::LineTo(v(f32::NAN, 0.0));
        let ends = (v(1050.0, 1020.0), v(1070.0, 1070.0));
        let paint = DrawPaint { fill: RED, ..Default::default() };
        for mode in [DrawMode::Merge, DrawMode::Add, DrawMode::Cut] {
            let add =
                draw_shape(&project, STAGE, NEW, Figure::Rectangle, ends, Affine2::IDENTITY, &paint).unwrap();
            let drawn = draw_into(&project, STAGE, &NOW, add.clone(), mode, &[]);
            if mode == DrawMode::Cut {
                assert_eq!(drawn.command, None);
                assert_eq!(drawn.notice, format!("Couldn't work out the curves of {LOW}"));
            } else {
                assert_eq!(drawn.command, Some(add));
                assert!(drawn.notice.ends_with("drawn separately"), "{}", drawn.notice);
            }
        }
    }
}
