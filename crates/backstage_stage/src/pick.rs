//! Picking on the editor's stage: which node of the edited composition a
//! click selects, and the bounds its selection box goes around. Works on
//! the scene as the editor shows it (`view::editor_view`), so hidden nodes
//! never hit.
//!
//! - A click picks the outermost group holding the hit: the child of the
//!   composition's root. `deep` (Ctrl) picks the node itself.
//! - Content inside an instance always picks the instance; it belongs to
//!   another composition.
//! - Locked nodes are skipped, so the click reaches what's under them.
//! - Lights draw nothing, so they're picked by their markers (DE-40),
//!   which the stage draws over all the art: a click near one picks it
//!   first, a marquee takes it when its centre is inside, and its marker
//!   is its box.

use backstage_core::{Composition, DrawItem, LightItem, NodeFlags, NodeId, NodeKind, Scene, Vec2};
use backstage_render::pick::{Rect, fillable_path, hit_item, item_bounds, item_bounds_in};
use backstage_render::text::Typesetter;
use std::collections::BTreeMap;

/// The edited composition's structure, for mapping items to nodes.
pub struct Picker<'c> {
    comp: &'c Composition,
    /// Lays out text, for its boxes.
    typesetter: &'c Typesetter,
    flags: BTreeMap<NodeId, NodeFlags>,
    parents: BTreeMap<NodeId, NodeId>,
    /// How far a light's marker reaches from its centre, in stage units.
    marker: f32,
}

impl<'c> Picker<'c> {
    /// `marker`: how far a light's marker reaches from its centre, in stage
    /// units (it's a fixed size on screen, so this follows the zoom).
    pub fn new(comp: &'c Composition, typesetter: &'c Typesetter, marker: f32) -> Self {
        let parents =
            comp.nodes.iter().flat_map(|(&id, node)| node.children.iter().map(move |&c| (c, id))).collect();
        Self { comp, typesetter, flags: backstage_core::editor::effective(comp), parents, marker }
    }

    fn is_locked(&self, owner: NodeId) -> bool {
        self.flags.get(&owner).is_some_and(|f| f.locked)
    }

    /// The stage box of a light's marker.
    fn marker_rect(&self, light: &LightItem) -> Rect {
        Rect {
            min: light.position - Vec2::splat(self.marker),
            max: light.position + Vec2::splat(self.marker),
        }
    }

    /// The node of this composition that drew `item`: itself, or the
    /// top-level instance it's inside.
    fn owner(item: &DrawItem) -> NodeId {
        item.top
    }

    /// What a click on `owner` selects.
    fn target(&self, owner: NodeId, deep: bool) -> NodeId {
        if deep {
            return owner;
        }
        let mut node = owner;
        while let Some(&parent) = self.parents.get(&node) {
            if parent == self.comp.root {
                break;
            }
            node = parent;
        }
        node
    }

    /// The node a click at stage point `at` selects, if any: the topmost
    /// unlocked item hit, within `slop` stage units of a stroke.
    /// Light markers are over the art, so they come first: the nearest
    /// unlocked one within reach.
    pub fn pick(&self, scene: &Scene, at: Vec2, deep: bool, slop: f32) -> Option<NodeId> {
        let light = scene
            .lights
            .iter()
            .filter(|light| !self.is_locked(light.top))
            .map(|light| (light, light.position.distance(at)))
            .filter(|(_, d)| *d <= self.marker)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(light, _)| light.top);
        light
            .or_else(|| {
                scene
                    .items
                    .iter()
                    .rev()
                    .filter(|item| !self.is_locked(Self::owner(item)))
                    .find(|item| hit_item(item, at, slop, self.typesetter))
                    .map(Self::owner)
            })
            .map(|owner| self.target(owner, deep))
    }

    /// The shape and which of its paths the Bucket paints at stage point `at`
    /// (DE-6): the topmost unlocked one there, inside groups too. Anything
    /// else drawn there (text, an instance, a flipbook) is in the way.
    /// Lights' markers aren't art, so they never are.
    pub fn fillable(&self, scene: &Scene, at: Vec2, slop: f32) -> Option<(NodeId, usize)> {
        for item in scene.items.iter().rev() {
            let owner = Self::owner(item);
            if self.is_locked(owner) {
                continue;
            }
            if matches!(self.comp.nodes.get(&owner)?.kind, NodeKind::Shape(_)) {
                if let Some(path) = fillable_path(item, at, slop) {
                    return Some((owner, path));
                }
            } else if hit_item(item, at, slop, self.typesetter) {
                return None;
            }
        }
        None
    }

    /// What a marquee over stage rect `rect` selects: every unlocked node
    /// whose items' bounds touch it, picked by the same rule as a click
    /// (`deep`: Ctrl), each once, bottom to top.
    pub fn in_rect(&self, scene: &Scene, rect: Rect, deep: bool) -> Vec<NodeId> {
        let items = scene
            .items
            .iter()
            .filter(|item| item_bounds(item, self.typesetter).is_some_and(|b| b.intersects(rect)))
            .map(Self::owner);
        // Lights' markers are drawn over everything; a light counts when
        // its centre is inside.
        let lights = scene.lights.iter().filter(|light| rect.contains(light.position)).map(|light| light.top);
        let mut nodes = Vec::new();
        for owner in items.chain(lights) {
            if self.is_locked(owner) {
                continue;
            }
            let node = self.target(owner, deep);
            // Painter's order: a node drawn again higher up moves up.
            nodes.retain(|n| *n != node);
            nodes.push(node);
        }
        nodes
    }

    /// Bounds on the stage of everything `node` draws (its whole subtree),
    /// or `None` if it draws nothing.
    pub fn bounds(&self, scene: &Scene, node: NodeId) -> Option<Rect> {
        let items = scene
            .items
            .iter()
            .filter(|item| self.is_within(Self::owner(item), node))
            .filter_map(|item| item_bounds(item, self.typesetter));
        let lights = self.lights_within(scene, node).map(|light| self.marker_rect(light));
        items.chain(lights).reduce(Rect::union)
    }

    /// Whether `node`'s subtree draws nothing but holds lights: a light, or
    /// a group of them.
    pub fn draws_only_lights(&self, scene: &Scene, node: NodeId) -> bool {
        self.lights_within(scene, node).next().is_some()
            && !scene.items.iter().any(|item| self.is_within(Self::owner(item), node))
    }

    /// The lights `node`'s subtree holds (or, for an instance, shows).
    fn lights_within<'s>(&'s self, scene: &'s Scene, node: NodeId) -> impl Iterator<Item = &'s LightItem> {
        scene.lights.iter().filter(move |light| self.is_within(light.top, node))
    }

    /// The box around everything `node` draws, in the node's own space
    /// (so it turns and skews with the node), or `None` if it draws nothing.
    pub fn local_bounds(&self, scene: &Scene, node: NodeId) -> Option<Rect> {
        let world = scene.nodes.get(&node)?.world;
        if world.matrix2.determinant().abs() < 1e-12 {
            return None;
        }
        let into_node = world.inverse();
        let items = scene
            .items
            .iter()
            .filter(|item| self.is_within(Self::owner(item), node))
            .filter_map(|item| item_bounds_in(item, into_node, self.typesetter));
        // A marker is square on screen; in the node's space, the box around it.
        let lights = self.lights_within(scene, node).filter_map(|light| {
            let r = self.marker_rect(light);
            let corners = [r.min, Vec2::new(r.max.x, r.min.y), r.max, Vec2::new(r.min.x, r.max.y)];
            Rect::around(corners.map(|c| into_node.transform_point2(c)))
        });
        items.chain(lights).reduce(Rect::union)
    }

    /// Whether `node` is `ancestor` or below it.
    fn is_within(&self, mut node: NodeId, ancestor: NodeId) -> bool {
        loop {
            if node == ancestor {
                return true;
            }
            match self.parents.get(&node) {
                Some(&parent) => node = parent,
                None => return false,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Picker, Typesetter};
    use backstage_core::sample::{self, ids::*};
    use backstage_core::{Node, NodeFlags, NodeId, NodeKind, Project, Scene, Time, Vec2, World, evaluate};
    use backstage_edit::Command;
    use backstage_render::pick::item_bounds;

    const GROUP: NodeId = NodeId::from_raw(0x9999);

    /// The sample with the ground moved into a new group under the root.
    fn grouped() -> Project {
        let mut project = sample::bounce();
        let add = Command::AddNode {
            comp: STAGE,
            parent: STAGE_ROOT,
            index: 0,
            id: GROUP,
            node: Box::new(Node::new("group", NodeKind::Group)),
        };
        let mv = Command::MoveNode { comp: STAGE, node: GROUND, parent: GROUP, index: 0 };
        Command::Batch(vec![add, mv]).apply(&mut project).unwrap();
        project
    }

    fn scene(project: &Project) -> Scene<'_> {
        evaluate(project, &World::default(), Time::ZERO)
    }

    /// The centre of what `node` draws.
    fn centre(project: &Project, node: NodeId) -> Vec2 {
        let scene = scene(project);
        let b =
            Picker::new(&project.compositions[&STAGE], &Typesetter::new(), 0.0).bounds(&scene, node).unwrap();
        (b.min + b.max) / 2.0
    }

    fn pick(project: &Project, at: Vec2, deep: bool) -> Option<NodeId> {
        let scene = scene(project);
        Picker::new(&project.compositions[&STAGE], &Typesetter::new(), 0.0).pick(&scene, at, deep, 0.0)
    }

    #[test]
    fn a_click_picks_the_top_level_node_it_hits() {
        let project = sample::bounce();
        assert_eq!(pick(&project, centre(&project, GROUND), false), Some(GROUND));
        assert_eq!(pick(&project, centre(&project, FREE_BALL), false), Some(FREE_BALL), "an instance");
        assert_eq!(pick(&project, Vec2::new(5.0, 5.0), false), None, "empty stage");
    }

    #[test]
    fn a_bucket_reaches_into_groups_and_stops_at_instances() {
        let mut project = grouped();
        let fillable = |project: &Project, at| {
            Picker::new(&project.compositions[&STAGE], &Typesetter::new(), 0.0).fillable(
                &scene(project),
                at,
                0.0,
            )
        };
        let (ground, ball) = (centre(&project, GROUND), centre(&project, FREE_BALL));
        assert_eq!(fillable(&project, ground), Some((GROUND, 0)), "inside a group");
        assert_eq!(fillable(&project, Vec2::new(5.0, 5.0)), None, "empty stage");
        // The ground, stretched under the ball.
        let mut rest = project.compositions[&STAGE].nodes[&GROUND].rest;
        rest.transform.position.y -= ground.y - ball.y;
        Command::SetRest { comp: STAGE, node: GROUND, rest }.apply(&mut project).unwrap();
        Command::MoveNode { comp: STAGE, node: GROUP, parent: STAGE_ROOT, index: 0 }
            .apply(&mut project)
            .unwrap();
        assert_eq!(pick(&project, ball, false), Some(FREE_BALL));
        assert_eq!(fillable(&project, ball), None, "an instance is in the way");
        let lock = NodeFlags { locked: true, ..Default::default() };
        Command::SetNodeFlags { comp: STAGE, node: FREE_BALL, flags: lock }.apply(&mut project).unwrap();
        assert_eq!(fillable(&project, ball), Some((GROUND, 0)), "locked: through it");
        Command::SetNodeFlags { comp: STAGE, node: GROUP, flags: lock }.apply(&mut project).unwrap();
        assert_eq!(fillable(&project, ball), None, "locked through its group");
    }

    #[test]
    fn content_inside_an_instance_picks_the_instance_even_deep() {
        let project = sample::bounce();
        assert_eq!(pick(&project, centre(&project, FREE_BALL), true), Some(FREE_BALL));
    }

    #[test]
    fn groups_are_picked_whole_unless_deep() {
        let project = grouped();
        let at = centre(&project, GROUND);
        assert_eq!(pick(&project, at, false), Some(GROUP), "the outermost group");
        assert_eq!(pick(&project, at, true), Some(GROUND), "Ctrl: the node itself");
    }

    #[test]
    fn locked_nodes_let_clicks_through() {
        let mut project = grouped();
        let at = centre(&project, GROUND);
        let lock = NodeFlags { locked: true, ..Default::default() };
        Command::SetNodeFlags { comp: STAGE, node: GROUP, flags: lock }.apply(&mut project).unwrap();
        assert_eq!(pick(&project, at, false), None, "locked through its group");
        assert_eq!(pick(&project, at, true), None);

        // Something locked on top: the click reaches what's under it.
        let mut project = sample::bounce();
        let ball = centre(&project, FREE_BALL);
        let top = Command::MoveNode { comp: STAGE, node: GROUND, parent: STAGE_ROOT, index: 3 };
        // The strip is drawn at y 340..400; centre it on the ball.
        let over = ball - Vec2::new(275.0, 370.0);
        let over = backstage_core::Props::at(over.x, over.y);
        Command::Batch(vec![top, Command::SetRest { comp: STAGE, node: GROUND, rest: over }])
            .apply(&mut project)
            .unwrap();
        let ground = Picker::new(&project.compositions[&STAGE], &Typesetter::new(), 0.0)
            .bounds(&scene(&project), GROUND)
            .unwrap();
        assert!(ground.min.y <= ball.y && ball.y <= ground.max.y, "the ground now covers the ball");
        assert_eq!(pick(&project, ball, false), Some(GROUND), "the ground is on top");
        Command::SetNodeFlags { comp: STAGE, node: GROUND, flags: lock }.apply(&mut project).unwrap();
        assert_eq!(pick(&project, ball, false), Some(FREE_BALL), "locked: the ball under it");
    }

    fn marquee(project: &Project, min: Vec2, max: Vec2, deep: bool) -> Vec<NodeId> {
        let scene = scene(project);
        Picker::new(&project.compositions[&STAGE], &Typesetter::new(), 0.0).in_rect(
            &scene,
            backstage_render::pick::Rect { min, max },
            deep,
        )
    }

    #[test]
    fn a_marquee_selects_what_it_touches_bottom_to_top() {
        let project = sample::bounce();
        let all = marquee(&project, Vec2::ZERO, Vec2::new(550.0, 400.0), false);
        assert_eq!(all, [GROUND, EYES, FREE_BALL, SYNCED_BALL], "painter's order");
        let above_ground = marquee(&project, Vec2::new(10.0, 10.0), Vec2::new(540.0, 330.0), false);
        assert_eq!(above_ground, [EYES, FREE_BALL, SYNCED_BALL]);
        // Just touching the free ball's edge is enough.
        let ball = centre(&project, FREE_BALL);
        let edge = marquee(&project, ball, ball + Vec2::splat(200.0), false);
        assert!(edge.contains(&FREE_BALL), "{edge:?}");
        assert_eq!(marquee(&project, Vec2::new(1.0, 1.0), Vec2::new(5.0, 5.0), false), [], "nothing there");
    }

    #[test]
    fn a_marquee_follows_the_pick_rules() {
        let mut project = grouped();
        let everything = (Vec2::ZERO, Vec2::new(550.0, 400.0));
        assert!(marquee(&project, everything.0, everything.1, false).contains(&GROUP), "the outermost group");
        let deep = marquee(&project, everything.0, everything.1, true);
        assert!(deep.contains(&GROUND) && !deep.contains(&GROUP), "Ctrl: the nodes themselves");
        let lock = NodeFlags { locked: true, ..Default::default() };
        Command::SetNodeFlags { comp: STAGE, node: GROUP, flags: lock }.apply(&mut project).unwrap();
        let unlocked = marquee(&project, everything.0, everything.1, false);
        assert!(!unlocked.contains(&GROUP) && !unlocked.is_empty(), "locked: left out, {unlocked:?}");
    }

    #[test]
    fn local_bounds_are_in_the_nodes_own_space() {
        let mut project = sample::bounce();
        let ground = project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap();
        ground.rest.transform.rotation = 30.0;
        ground.rest.transform.position = Vec2::new(5.0, 7.0);
        let scene = scene(&project);
        let local = Picker::new(&project.compositions[&STAGE], &Typesetter::new(), 0.0)
            .local_bounds(&scene, GROUND)
            .unwrap();
        // The rect as drawn in its shape, whatever the node's transform.
        assert!(local.min.abs_diff_eq(Vec2::new(0.0, 340.0), 1e-3), "{local:?}");
        assert!(local.max.abs_diff_eq(Vec2::new(550.0, 400.0), 1e-3), "{local:?}");
    }

    const LAMP: NodeId = NodeId::from_raw(0x1a3b);
    const LAMP_AT: Vec2 = Vec2::new(60.0, 50.0);
    /// Markers reach this far, in stage units.
    const MARKER: f32 = 10.0;

    /// The sample with a light on top at `LAMP_AT`, in a new group if
    /// `grouped`.
    fn with_lamp(grouped: bool) -> Project {
        let mut project = if grouped { self::grouped() } else { sample::bounce() };
        let light = backstage_edit::new_light(Vec2::new(550.0, 400.0));
        backstage_edit::place_light(&project, STAGE, LAMP, LAMP_AT, light)
            .unwrap()
            .apply(&mut project)
            .unwrap();
        if grouped {
            Command::MoveNode { comp: STAGE, node: LAMP, parent: GROUP, index: 1 }
                .apply(&mut project)
                .unwrap();
        }
        project
    }

    fn picker<'a>(project: &'a Project, typesetter: &'a Typesetter) -> Picker<'a> {
        Picker::new(&project.compositions[&STAGE], typesetter, MARKER)
    }

    #[test]
    fn a_light_is_picked_by_its_marker_over_the_art() {
        let ts = Typesetter::new();
        let mut project = with_lamp(false);
        let scene = scene(&project);
        let picker = picker(&project, &ts);
        assert_eq!(picker.pick(&scene, LAMP_AT + Vec2::new(6.0, -6.0), false, 0.0), Some(LAMP));
        assert_eq!(picker.pick(&scene, LAMP_AT + Vec2::new(11.0, 0.0), false, 0.0), None, "out of reach");
        // Over the ground, the marker still wins: it's drawn on top.
        let ground = centre(&project, GROUND);
        Command::SetRest { comp: STAGE, node: LAMP, rest: backstage_core::Props::at(ground.x, ground.y) }
            .apply(&mut project)
            .unwrap();
        let scene = self::scene(&project);
        let picker = self::picker(&project, &ts);
        assert_eq!(picker.pick(&scene, ground, false, 0.0), Some(LAMP));
        let lock = NodeFlags { locked: true, ..Default::default() };
        Command::SetNodeFlags { comp: STAGE, node: LAMP, flags: lock }.apply(&mut project).unwrap();
        let scene = self::scene(&project);
        assert_eq!(
            self::picker(&project, &ts).pick(&scene, ground, false, 0.0),
            Some(GROUND),
            "locked: through it"
        );
    }

    #[test]
    fn a_light_in_a_group_picks_the_group_unless_deep() {
        let ts = Typesetter::new();
        let project = with_lamp(true);
        let scene = scene(&project);
        let picker = picker(&project, &ts);
        assert_eq!(picker.pick(&scene, LAMP_AT, false, 0.0), Some(GROUP));
        assert_eq!(picker.pick(&scene, LAMP_AT, true, 0.0), Some(LAMP));
    }

    #[test]
    fn a_light_inside_an_instance_picks_the_instance() {
        let ts = Typesetter::new();
        let project = sample::lit();
        let scene = scene(&project);
        let light = scene.lights.first().expect("the lit sample's balls carry lights");
        assert_ne!(light.top, light.node, "inside an instance");
        let picker = picker(&project, &ts);
        assert_eq!(picker.pick(&scene, light.position, true, 0.0), Some(light.top));
    }

    #[test]
    fn a_marquee_takes_a_light_by_its_centre() {
        let ts = Typesetter::new();
        let project = with_lamp(false);
        let scene = scene(&project);
        let picker = picker(&project, &ts);
        let around =
            |min: Vec2, max: Vec2| picker.in_rect(&scene, backstage_render::pick::Rect { min, max }, false);
        assert_eq!(around(LAMP_AT - 1.0, LAMP_AT + 1.0), [LAMP]);
        assert_eq!(around(LAMP_AT + 2.0, LAMP_AT + 8.0), [], "over its marker but not its centre");
    }

    #[test]
    fn a_lights_box_is_its_marker() {
        let ts = Typesetter::new();
        let project = with_lamp(true);
        let scene = scene(&project);
        let picker = picker(&project, &ts);
        let b = picker.bounds(&scene, LAMP).unwrap();
        assert_eq!((b.min, b.max), (LAMP_AT - MARKER, LAMP_AT + MARKER));
        let local = picker.local_bounds(&scene, LAMP).unwrap();
        assert_eq!((local.min, local.max), (Vec2::splat(-MARKER), Vec2::splat(MARKER)), "around its origin");
        let group = picker.bounds(&scene, GROUP).unwrap();
        assert!(
            group.min.cmple(b.min).all() && group.max.cmpge(b.max).all(),
            "a group's box holds its lights"
        );
    }

    #[test]
    fn bounds_cover_a_nodes_whole_subtree() {
        let project = grouped();
        let scene = scene(&project);
        let typesetter = Typesetter::new();
        let picker = Picker::new(&project.compositions[&STAGE], &typesetter, 0.0);
        let ground = scene
            .items
            .iter()
            .find(|i| i.node == GROUND)
            .and_then(|i| item_bounds(i, &Typesetter::new()))
            .unwrap();
        assert_eq!(picker.bounds(&scene, GROUP), Some(ground), "the group around its only child");
        assert_eq!(picker.bounds(&scene, GROUND), Some(ground));
        let all = picker.bounds(&scene, STAGE_ROOT).unwrap();
        let ball = picker.bounds(&scene, FREE_BALL).unwrap();
        assert!(all.min.cmple(ball.min).all() && all.max.cmpge(ball.max).all(), "the root holds everything");
        assert_eq!(picker.bounds(&scene, NodeId::from_raw(1)), None, "no such node");
    }
}
