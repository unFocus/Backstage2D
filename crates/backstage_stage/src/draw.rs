//! The drawing tools' press-and-drag (DE-2): what it draws, shown on a copy
//! of the document until the release commits it (ADR 0006). The pen, which
//! draws over many presses, is `pen.rs`; both show a [`Sketch`].

use crate::points::edge_marks;
use crate::snap_spacing;
use backstage_core::{CompId, EditorPrefs, NodeId, NodeKind, Project, Scene, Shape, Vec2};
use backstage_edit::outline::Outline;
use backstage_edit::{self as edit, Command, DrawPaint, Figure};
use backstage_protocol::Modifiers;
use backstage_render::Overlay;
use glam::Affine2;

/// A shape being drawn, not committed yet.
pub struct Sketch {
    pub comp: CompId,
    /// The new node's ID, picked here (commands never pick IDs).
    pub id: NodeId,
    /// What committing it does, if anything is drawn.
    pub command: Option<Command>,
    /// The document with the shape in, from the first time there is one.
    preview: Option<Project>,
}

impl Sketch {
    pub fn new(comp: CompId) -> Self {
        Self { comp, id: NodeId::new(), command: None, preview: None }
    }

    pub fn preview(&self) -> Option<&Project> {
        self.preview.as_ref()
    }

    /// The shape as the preview has it.
    pub fn shape(&self) -> Option<&Shape> {
        match &self.preview.as_ref()?.compositions.get(&self.comp)?.nodes.get(&self.id)?.kind {
            NodeKind::Shape(shape) => Some(shape),
            _ => None,
        }
    }

    /// Shows what `command` adds to `document`, or nothing. Whether this
    /// started the preview.
    pub fn show(&mut self, document: &Project, command: Option<Command>) -> bool {
        self.command = command;
        let started = self.preview.is_none();
        match (&self.command, &mut self.preview) {
            (Some(command), None) => {
                let mut preview = document.clone();
                if command.apply(&mut preview).is_ok() {
                    self.preview = Some(preview);
                }
            }
            // Changed in place: taking the node out and back could move
            // others, and the renderer knows shapes by their address.
            (command, Some(preview)) => {
                let node = preview.compositions.get_mut(&self.comp).and_then(|c| c.nodes.get_mut(&self.id));
                match (command, node) {
                    (Some(Command::AddNode { node: drawn, .. }), Some(node)) => *node = (**drawn).clone(),
                    (_, Some(node)) => node.kind = NodeKind::Shape(Shape::default()),
                    _ => {}
                }
            }
            (None, None) => {}
        }
        started && self.preview.is_some()
    }

    /// Forgets the preview: the document it was made from has changed.
    pub fn stale(&mut self) {
        self.preview = None;
    }
}

/// A press with a drawing tool, and the drag since.
pub struct Drawing {
    pub sketch: Sketch,
    figure: Figure,
    /// Where the press was, in stage coordinates.
    pub from: Vec2,
    /// Where the composition's origin is drawn: the grid goes through it.
    origin: Vec2,
    /// Stage coordinates to the root's own, where the shape goes.
    into_root: Affine2,
    /// The pointer has moved far enough to be drawing.
    pub live: bool,
}

impl Drawing {
    pub fn new(comp: CompId, figure: Figure, from: Vec2, origin: Vec2, into_root: Affine2) -> Self {
        Self { sketch: Sketch::new(comp), figure, from, origin, into_root, live: false }
    }

    /// The pointer is at stage point `to`: draws from the press to there,
    /// both on the grid if it's on. Shift makes it even, and Alt draws from
    /// the middle. Whether this started the preview.
    pub fn update(
        &mut self,
        document: &Project,
        paint: &DrawPaint,
        prefs: &EditorPrefs,
        to: Vec2,
        modifiers: Modifiers,
    ) -> bool {
        // All in stage space, where the grid is even and a square is square.
        let place = |p: Vec2| edit::snap(p - self.origin, snap_spacing(prefs)) + self.origin;
        let ends = self.figure.stretch(place(self.from), place(to), modifiers.shift, modifiers.alt);
        let Sketch { comp, id, .. } = self.sketch;
        let command = edit::draw_shape(document, comp, id, self.figure, ends, self.into_root, paint);
        self.sketch.show(document, command)
    }

    /// The edge of a shape that only cuts (DE-7), which draws nothing
    /// itself. A line has its stroke, and no marks.
    pub fn cut_marks(&self, scene: &Scene, view: Affine2, px: f32) -> Vec<Overlay> {
        let state = scene.nodes.get(&self.sketch.id);
        let (Some(shape), Some(state)) = (self.sketch.shape(), state) else { return Vec::new() };
        if self.figure == Figure::Line {
            return Vec::new();
        }
        let outlines = shape.paths.iter().map(|p| Outline::of(&p.path));
        let mut marks = Vec::new();
        for outline in outlines {
            for c in &outline.contours {
                marks.extend((0..c.edge_count()).flat_map(|i| {
                    let curve = c.curve(i).map(|p| state.world.transform_point2(p));
                    edge_marks(curve, c.is_line(i), view, px)
                }));
            }
        }
        marks
    }
}
