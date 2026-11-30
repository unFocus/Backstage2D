//! Output of `evaluate`: a flat list of things to draw, in painter's order.

use crate::geom::ColorTransform;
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
