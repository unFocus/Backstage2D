//! Output of `evaluate`: a flat list of things to draw, in painter's order.

use crate::geom::{Color, ColorTransform};
use crate::id::{AssetId, NodeId};
use crate::node::{BlendMode, Props, Text};
use crate::shape::Shape;
use crate::world::Handle;
use glam::Affine2;
use std::borrow::Cow;
use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Scene<'p> {
    pub items: Vec<DrawItem<'p>>,
    /// Each node of the evaluated composition itself (not of instances
    /// inside it), groups included: what editing needs to turn a stage
    /// position into a node's own values. Nodes under an invisible one are
    /// left out.
    pub nodes: BTreeMap<NodeId, NodeState>,
    /// The lights shining on it, wherever they sit in the tree. A lit
    /// project's renderer uses them; an unlit one ignores them.
    pub lights: Vec<LightItem>,
    /// How it's lit: the scene's lighting, else the project's
    /// ([`Project::lighting_for`](crate::Project::lighting_for)). With
    /// none, the renderer draws it unlit.
    pub lighting: Option<crate::lighting::Lighting>,
}

/// A light as evaluated: where it is on the stage and how bright.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightItem {
    /// The live instance it was found in, as for [`DrawItem::instance`].
    pub instance: Option<Handle>,
    /// As for [`DrawItem::top`]: the evaluated composition's node it sits under.
    pub top: NodeId,
    pub node: NodeId,
    /// Stage coordinates.
    pub position: glam::Vec2,
    /// Above the stage, in stage units.
    pub height: f32,
    /// In stage units: where it has dimmed to half.
    pub radius: f32,
    /// Its colour, tinted by its colour transform (sRGB, as authored).
    pub color: Color,
    /// Its intensity scaled by its opacity.
    pub intensity: f32,
}

/// A node as evaluated: its properties at that moment (rest values with
/// animations applied) and its transform to the stage.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeState {
    pub props: Props,
    /// Local (node) coordinates to stage pixels.
    pub world: Affine2,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DrawItem<'p> {
    /// The live instance this item was drawn in (the world's root for the
    /// evaluated composition's own nodes). `None` where the world has no
    /// instance bound.
    pub instance: Option<Handle>,
    /// The node of the evaluated composition this item sits under: the item's
    /// own node, or the outermost `Instance` node around it. What picking
    /// selects.
    pub top: NodeId,
    /// The node within that composition.
    pub node: NodeId,
    /// Local (node) coordinates to stage pixels.
    pub transform: Affine2,
    /// Product of the node's and its ancestors' opacities.
    pub opacity: f32,
    /// Node's color transform composed with its ancestors'.
    pub color: ColorTransform,
    pub blend: BlendMode,
    pub content: DrawContent<'p>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum DrawContent<'p> {
    Shape(&'p Shape),
    Bitmap(AssetId),
    /// A text node, showing `string`: its own text, or what game code set.
    Text {
        text: &'p Text,
        string: Cow<'p, str>,
    },
}
