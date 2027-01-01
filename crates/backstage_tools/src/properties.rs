//! The properties panel: the selected node's properties, or the document
//! settings when nothing is selected. Every change goes out as an entry
//! (`SetKey`, `SetRest`, `RenameNode`, `SetSettings`), so it's undoable and
//! autosaved like any edit.
//!
//! A property the shown animation keys shows its value at the playhead, and
//! editing it sets a key there, as a drag on the stage does
//! (`backstage_edit::set_values`). The others show and edit the rest value,
//! which a node has when no animation keys the property. Each property's ◆
//! adds or removes its key at the playhead.
//!
//! The model and the edit helpers are plain data, tested without GTK. The
//! [`Properties`] component shows them and reports changes to the app.

use crate::actions::{ActionEdit, ActionPage, ActionView};
use crate::clocks::{self, ClockField, ClockPage, ClockView};
use crate::context_menu;
use crate::library::Item;
use crate::paint::{
    self, CAPS, END_DIGITS, End, JOINS, OFFSET_DIGITS, PaintEdit, PaintKind, PaintSlot, Part, PathView,
    STROKE_DIGITS,
};
use crate::relief::{Measure, ReliefEdit, ReliefKind, ReliefSlot};
use crate::scenes::{SceneEdit, ScenePage, SceneView};
use crate::songs::{InstrumentField, InstrumentPage, InstrumentView, SongEdit};
use crate::sounds::{SoundAsk, SoundField, SoundPage, SoundView};
use crate::text::{self, TextField, TextSlot, TextWidgets, text_section};
use backstage_core::{
    AnimId, AssetId, BlendMode, ClockId, Color, CompId, Composition, EditorPrefs, Glass, Light, Lighting,
    LineJoin, Material, MaterialId, Node, NodeId, NodeKind, Project, ProjectSettings, Property, Props,
    PublishSettings, SoundId, StateId, Time, TimeMode, Value,
};
use backstage_edit::{self as edit, At, Command, Entry, PlayEdit};
use backstage_protocol::Heard;
use gtk::{gdk, glib, prelude::*};
use relm4::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// The node properties the panel edits, in display order.
pub const FIELDS: [Property; 16] = [
    // Under what an instance plays.
    Property::TimeOffset,
    Property::X,
    Property::Y,
    Property::Rotation,
    Property::ScaleX,
    Property::ScaleY,
    Property::SkewX,
    Property::SkewY,
    Property::PivotX,
    Property::PivotY,
    Property::Opacity,
    Property::ColorMultiply,
    Property::ColorAdd,
    Property::Visible,
    Property::Blend,
    Property::Drawing,
];

pub const BLEND_MODES: [BlendMode; 8] = [
    BlendMode::Normal,
    BlendMode::Multiply,
    BlendMode::Screen,
    BlendMode::Add,
    BlendMode::Subtract,
    BlendMode::Overlay,
    BlendMode::Darken,
    BlendMode::Lighten,
];

/// Where `mode` is in [`BLEND_MODES`]. Exhaustive, so a new blend mode
/// can't be forgotten in the dropdown.
pub fn blend_index(mode: BlendMode) -> usize {
    match mode {
        BlendMode::Normal => 0,
        BlendMode::Multiply => 1,
        BlendMode::Screen => 2,
        BlendMode::Add => 3,
        BlendMode::Subtract => 4,
        BlendMode::Overlay => 5,
        BlendMode::Darken => 6,
        BlendMode::Lighten => 7,
    }
}

/// What the panel shows.
#[derive(Debug, Clone, PartialEq)]
pub enum PropertiesModel {
    Document(DocumentView),
    Node(Box<NodeView>),
    /// A material picked in the Library.
    Material(MaterialView),
    /// A sound picked there.
    Sound(Box<SoundView>),
    /// An instrument of the open song.
    Instrument(Box<InstrumentView>),
    /// A scene picked there.
    Scene(SceneView),
    /// An input action picked there.
    Action(ActionView),
    /// A clock picked there.
    Clock(ClockView),
}

/// A palette material and how many paths and texts paint with it.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialView {
    pub id: MaterialId,
    pub material: Material,
    pub users: usize,
}

impl MaterialView {
    pub fn build(project: &Project, id: MaterialId) -> Option<Self> {
        let material = project.materials.get(&id)?.clone();
        Some(MaterialView { id, material, users: material_users(project, id) })
    }

    /// "Used by 3 paths and texts", or a warning that edits are shared.
    pub fn note(&self) -> String {
        match self.users {
            0 => "Not used yet".to_owned(),
            1 => "Used by 1 path or text".to_owned(),
            n => format!("Shared by {n} paths and texts: editing changes them all"),
        }
    }
}

/// Which material a node's art paints with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialPick {
    None,
    One(MaterialId),
    /// A shape whose paths use different ones.
    Mixed,
}

/// A shape's or text's material: the pick, the palette to pick from (by
/// name), and the picked material's own fields.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialSlot {
    pub pick: MaterialPick,
    pub palette: Vec<(MaterialId, String)>,
    pub shared: Option<MaterialView>,
}

impl MaterialSlot {
    /// For a node whose art can have a material: text, and shapes with at
    /// least one path (an empty shape has nothing to paint).
    pub fn build(project: &Project, kind: &NodeKind) -> Option<Self> {
        let pick = match kind {
            NodeKind::Shape(shape) if shape.paths.is_empty() => return None,
            NodeKind::Shape(shape) => {
                let mut materials = shape.paths.iter().map(|p| p.material);
                match materials.next() {
                    None => MaterialPick::None,
                    Some(first) if materials.all(|m| m == first) => {
                        first.map_or(MaterialPick::None, MaterialPick::One)
                    }
                    Some(_) => MaterialPick::Mixed,
                }
            }
            NodeKind::Text(text) => text.material.map_or(MaterialPick::None, MaterialPick::One),
            _ => return None,
        };
        let mut palette: Vec<_> = project.materials.iter().map(|(&id, m)| (id, m.name.clone())).collect();
        palette.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
        let shared = match pick {
            MaterialPick::One(id) => MaterialView::build(project, id),
            _ => None,
        };
        Some(MaterialSlot { pick, palette, shared })
    }

    /// The dropdown's entries: "None", the palette, then "New material…".
    pub fn choices(&self) -> Vec<String> {
        std::iter::once("None".to_owned())
            .chain(self.palette.iter().map(|(_, name)| name.clone()))
            .chain(std::iter::once("New material…".to_owned()))
            .collect()
    }

    /// The dropdown entry showing the pick; `None` when mixed.
    pub fn choice(&self) -> Option<u32> {
        match self.pick {
            MaterialPick::None => Some(0),
            MaterialPick::One(id) => self.palette.iter().position(|(m, _)| *m == id).map(|i| i as u32 + 1),
            MaterialPick::Mixed => None,
        }
    }

    /// What choosing dropdown entry `index` asks for.
    pub fn chosen(&self, index: u32) -> Option<MaterialChoice> {
        let index = index as usize;
        match index {
            0 => Some(MaterialChoice::Use(None)),
            i if i <= self.palette.len() => Some(MaterialChoice::Use(Some(self.palette[i - 1].0))),
            i if i == self.palette.len() + 1 => Some(MaterialChoice::New),
            _ => None,
        }
    }
}

/// A material dropdown choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MaterialChoice {
    Use(Option<MaterialId>),
    New,
}

/// How many paths (in shapes and flipbook drawings) and texts paint with
/// material `id`.
pub fn material_users(project: &Project, id: MaterialId) -> usize {
    let paths = |shape: &backstage_core::Shape| shape.paths.iter().filter(|p| p.material == Some(id)).count();
    project
        .compositions
        .values()
        .flat_map(|c| c.nodes.values())
        .map(|n| match &n.kind {
            NodeKind::Shape(shape) => paths(shape),
            NodeKind::Flipbook(drawings) => drawings.iter().map(|d| paths(&d.shape)).sum(),
            NodeKind::Text(text) => (text.material == Some(id)) as usize,
            _ => 0,
        })
        .sum()
}

/// A matte material named "Material", or "Material 2", … whichever the
/// palette doesn't have yet.
pub fn new_material(project: &Project) -> Material {
    Material::new(spare_name("Material", |name| project.materials.values().any(|m| m.name == name)))
}

/// `base`, or `base 2`, `base 3`, … whichever isn't `taken` yet.
pub(crate) fn spare_name(base: &str, taken: impl Fn(&str) -> bool) -> String {
    std::iter::once(base.to_owned())
        .chain((2..).map(|n| format!("{base} {n}")))
        .find(|n| !taken(n))
        .expect("an unbounded search finds a free name")
}

/// Adds a new material with ID `id` (the caller picks it).
pub fn add_material(project: &Project, id: MaterialId) -> Entry {
    Entry::Do(Command::SetMaterial { id, material: Some(new_material(project)) })
}

/// One of a material's fields, as its widget shows it.
#[derive(Debug, Clone, PartialEq)]
pub enum MaterialField {
    Name(String),
    Emission(f64),
    Gloss(f64),
    Shininess(f64),
    Glass(bool),
    Refraction(f64),
}

/// `material` with `field` set, or `None` if the field already shows that.
/// The name is trimmed, and an empty one changes nothing.
pub fn material_with(material: &Material, field: MaterialField) -> Option<Material> {
    let mut next = material.clone();
    let changed = match field {
        MaterialField::Name(name) => {
            next.name = name.trim().to_owned();
            !next.name.is_empty() && next.name != material.name
        }
        MaterialField::Emission(v) => set_number(&mut next.emission, v, MATERIAL_DIGITS.emission),
        MaterialField::Gloss(v) => set_number(&mut next.gloss, v, MATERIAL_DIGITS.gloss),
        MaterialField::Shininess(v) => set_number(&mut next.shininess, v, MATERIAL_DIGITS.shininess),
        MaterialField::Glass(on) => {
            next.glass = on.then(|| material.glass.unwrap_or_default());
            on != material.glass.is_some()
        }
        MaterialField::Refraction(v) => {
            set_number(&mut next.glass.as_mut()?.refraction, v, MATERIAL_DIGITS.refraction)
        }
    };
    changed.then_some(next)
}

/// Decimals a material's fields show.
struct MaterialDigits {
    emission: u32,
    gloss: u32,
    shininess: u32,
    refraction: u32,
}

const MATERIAL_DIGITS: MaterialDigits = MaterialDigits { emission: 2, gloss: 2, shininess: 0, refraction: 1 };

/// Sets `old` to what a field with `digits` decimals has, if it shows a
/// change (see [`moved`]): whether it did.
fn set_number(old: &mut f32, new: f64, digits: u32) -> bool {
    let changed = moved(*old, new, digits);
    if changed {
        *old = new as f32;
    }
    changed
}

/// A `SetMaterial` changing one of material `id`'s fields, or `None` if
/// nothing changed.
pub fn material_edit(project: &Project, id: MaterialId, field: MaterialField) -> Option<Entry> {
    let material = material_with(project.materials.get(&id)?, field)?;
    Some(Entry::Do(Command::SetMaterial { id, material: Some(material) }))
}

/// Removes material `id`, or explains why it can't: it's missing, or art
/// still paints with it.
pub fn remove_material(project: &Project, id: MaterialId) -> Result<Entry, String> {
    let material = project.materials.get(&id).ok_or("That material is gone")?;
    match material_users(project, id) {
        0 => Ok(Entry::Do(Command::SetMaterial { id, material: None })),
        n => Err(format!(
            "“{}” is used by {n} {}: give them another material first",
            material.name,
            if n == 1 { "path or text" } else { "paths and texts" }
        )),
    }
}

/// `kind` with its art painting with `material` (every path of a shape),
/// or `None` if it can't have one (or is a shape with no paths).
fn with_material(kind: &NodeKind, material: Option<MaterialId>) -> Option<NodeKind> {
    let mut kind = kind.clone();
    match &mut kind {
        NodeKind::Shape(shape) if shape.paths.is_empty() => return None,
        NodeKind::Shape(shape) => shape.paths.iter_mut().for_each(|p| p.material = material),
        NodeKind::Text(text) => text.material = material,
        _ => return None,
    }
    Some(kind)
}

/// A `SetNodeKind` giving `node`'s art `material`, or `None` if it already
/// has it or can't have one.
pub fn material_assign(
    project: &Project,
    comp: CompId,
    node: NodeId,
    material: Option<MaterialId>,
) -> Option<Entry> {
    let current = &project.compositions.get(&comp)?.nodes.get(&node)?.kind;
    let kind = with_material(current, material)?;
    (kind != *current).then(|| Entry::Do(Command::SetNodeKind { comp, node, kind: Box::new(kind) }))
}

/// A new material (ID `id`) given to `node`'s art, in one undoable entry.
pub fn assign_new_material(project: &Project, comp: CompId, node: NodeId, id: MaterialId) -> Option<Entry> {
    let current = &project.compositions.get(&comp)?.nodes.get(&node)?.kind;
    let kind = with_material(current, Some(id))?;
    Some(Entry::Do(Command::Batch(vec![
        Command::SetMaterial { id, material: Some(new_material(project)) },
        Command::SetNodeKind { comp, node, kind: Box::new(kind) },
    ])))
}

impl Default for PropertiesModel {
    fn default() -> Self {
        PropertiesModel::Document(DocumentView::default())
    }
}

/// The document's settings, shown when nothing is selected.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DocumentView {
    pub name: String,
    pub settings: ProjectSettings,
    pub prefs: EditorPrefs,
    pub publish: PublishSettings,
    pub lighting: LightingView,
}

/// Whose lighting the document view edits.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum LightingOwner {
    /// The project's (`settings.lighting`), which every scene without its
    /// own uses.
    #[default]
    Project,
    /// A director scene's own (`Scene.lighting`), replacing the project's.
    Scene(StateId),
}

/// The lighting the edited composition is drawn in, and who owns it
/// (DE-42, ML-5).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LightingView {
    pub owner: LightingOwner,
    /// The owner's lighting: `None` is unlit (only the project can be).
    pub lighting: Option<Lighting>,
    /// The scene showing the edited composition, which can be given its own
    /// lighting, and its name. `None` when no scene shows it.
    pub scene: Option<(StateId, String)>,
}

impl LightingView {
    /// The lighting composition `comp` is edited in, by
    /// [`Project::lighting_for`]'s rule: the first scene showing it that
    /// has its own, else the project's.
    pub fn build(project: &Project, comp: CompId) -> Self {
        let showing = || project.director.states.iter().filter(|(_, s)| s.comp == comp);
        let own = showing().find(|(_, s)| s.lighting.is_some());
        let scene = own.or_else(|| showing().next()).map(|(&id, s)| (id, s.name.clone()));
        match own {
            Some((&id, s)) => LightingView { owner: LightingOwner::Scene(id), lighting: s.lighting, scene },
            None => {
                LightingView { owner: LightingOwner::Project, lighting: project.settings.lighting, scene }
            }
        }
    }
}

/// The lighting a project gets when it's first made lit: white ambient
/// light, so nothing changes until it's dimmed or lights are added.
pub fn default_lighting() -> Lighting {
    Lighting::new(Color::WHITE)
}

/// One of the lighting section's fields, as its widget shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LightingField {
    Lit(bool),
    Ambient(Color),
    Exposure(f64),
    Bloom(bool),
    Threshold(f64),
    Strength(f64),
    Radius(f64),
}

/// `lighting` with `field` set (`Some(None)` is unlit), or `None` if the
/// field already shows that, or there's nothing to set it on.
fn lighting_with(lighting: Option<Lighting>, field: LightingField) -> Option<Option<Lighting>> {
    if let LightingField::Lit(on) = field {
        return (on != lighting.is_some()).then(|| on.then(default_lighting));
    }
    let old = lighting?;
    let mut next = old;
    let changed = match field {
        LightingField::Lit(_) => unreachable!("handled above"),
        LightingField::Ambient(c) => {
            next.ambient = c;
            c != old.ambient
        }
        LightingField::Exposure(v) => set_number(&mut next.exposure, v, LIGHTING_DIGITS),
        LightingField::Bloom(on) => {
            next.bloom = on.then(|| old.bloom.unwrap_or_default());
            on != old.bloom.is_some()
        }
        LightingField::Threshold(v) => set_number(&mut next.bloom.as_mut()?.threshold, v, LIGHTING_DIGITS),
        LightingField::Strength(v) => set_number(&mut next.bloom.as_mut()?.strength, v, LIGHTING_DIGITS),
        LightingField::Radius(v) => set_number(&mut next.bloom.as_mut()?.radius, v, BLOOM_RADIUS_DIGITS),
    };
    changed.then_some(Some(next))
}

/// Decimals the lighting fields show, and the glow's radius.
const LIGHTING_DIGITS: u32 = 2;
const BLOOM_RADIUS_DIGITS: u32 = 1;

/// An entry changing one field of `owner`'s lighting, or `None` if it
/// wouldn't change. A scene's own lighting can't be unlit: that hands it
/// back to the project's.
pub fn lighting_edit(project: &Project, owner: &LightingOwner, field: LightingField) -> Option<Entry> {
    Some(Entry::Do(match *owner {
        LightingOwner::Project => {
            let lighting = lighting_with(project.settings.lighting, field)?;
            Command::SetSettings(ProjectSettings { lighting, ..project.settings })
        }
        LightingOwner::Scene(scene) => {
            let lighting = lighting_with(project.director.states.get(&scene)?.lighting, field)?;
            Command::SetSceneLighting { scene, lighting }
        }
    }))
}

/// Gives `scene` its own lighting, starting as a copy of the project's (or
/// [`default_lighting`]), or hands it back to the project's. `None` if it
/// already is that way.
pub fn scene_lighting_edit(project: &Project, scene: StateId, own: bool) -> Option<Entry> {
    let lighting = own.then(|| project.settings.lighting.unwrap_or_else(default_lighting));
    let current = project.director.states.get(&scene)?.lighting;
    (current.is_some() != own).then_some(Entry::Do(Command::SetSceneLighting { scene, lighting }))
}

/// What the fields show at a playhead: a keyed property's value there, and
/// any other's rest value.
#[derive(Debug, Clone, PartialEq)]
pub struct Values {
    pub at: At,
    pub props: Props,
    /// A synced instance's time offset.
    pub offset: Option<Time>,
    /// The properties the shown animation keys, and whether each has a key
    /// at the playhead.
    pub keyed: BTreeMap<Property, bool>,
}

impl Values {
    pub fn build(comp: &Composition, at: At, node: NodeId) -> Option<Self> {
        let props = at.props(comp, node)?;
        let offset = match at.value(comp, node, Property::TimeOffset) {
            Some(Value::Time(t)) => Some(t),
            _ => None,
        };
        let keyed = at.animation(comp).map_or_else(BTreeMap::new, |(_, animation)| {
            let local = at.local(animation);
            let tracks = animation.tracks.iter().filter(|t| t.node == node);
            tracks.map(|t| (t.property, t.keys.iter().any(|k| k.at == local))).collect()
        });
        Some(Self { at, props, offset, keyed })
    }

    fn get(&self, property: Property) -> Value {
        match (property, self.offset) {
            (Property::TimeOffset, Some(offset)) => Value::Time(offset),
            _ => self.props.get(property),
        }
    }

    /// The properties whose fields may show something else than with `old`:
    /// the keyed ones. The others show rest values, which the playhead doesn't
    /// change, and showing one again would wipe a number being typed there.
    fn moved_from(&self, old: &Values) -> BTreeSet<Property> {
        self.keyed.keys().chain(old.keyed.keys()).copied().collect()
    }

    /// What `property`'s ◆ button shows.
    fn key(&self, property: Property) -> KeyMark {
        match self.keyed.get(&property) {
            None => KeyMark::None,
            Some(false) => KeyMark::Elsewhere,
            Some(true) => KeyMark::Here,
        }
    }
}

/// Where a property has keys in the shown animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum KeyMark {
    None,
    /// Not at the playhead.
    Elsewhere,
    Here,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeView {
    pub id: NodeId,
    pub name: String,
    /// "Shape", "Instance of Ball", …
    pub kind: String,
    /// Its rest values.
    pub rest: Props,
    pub values: Values,
    /// Which of [`FIELDS`] apply to this node.
    pub fields: Vec<Property>,
    /// The shown animation's name, for the ◆ buttons. `None`: there's nothing
    /// to key.
    pub animation: Option<String>,
    /// Number of drawings, for flipbooks.
    pub drawings: u32,
    /// Locked in the editor (its own lock or an ancestor's): only the name
    /// can be edited.
    pub locked: bool,
    /// A shape's or text's material; `None` for other kinds.
    pub material: Option<MaterialSlot>,
    /// A shape's paths' fills and strokes; `None` for other kinds.
    pub paint: Option<PaintSlot>,
    /// A shape's relief layers; `None` for other kinds.
    pub relief: Option<ReliefSlot>,
    /// A text's own fields; `None` for other kinds.
    pub text: Option<TextSlot>,
    /// A light's own fields; `None` for other kinds.
    pub light: Option<LightSlot>,
    /// What an instance plays; `None` for other kinds.
    pub plays: Option<PlaySlot>,
    /// Comma-joined semantic tags on the node.
    pub tags: String,
    /// All unique tags used across the project, sorted alphabetically.
    pub used_tags: Vec<String>,
}

impl NodeView {
    /// `property`'s rest value.
    fn rest(&self, property: Property) -> Value {
        match (property, &self.plays) {
            (Property::TimeOffset, Some(PlaySlot { offset: Some(offset), .. })) => Value::Time(*offset),
            _ => self.rest.get(property),
        }
    }
}

/// What an instance plays: the two dropdowns above its fields.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaySlot {
    /// Its composition's animations, by name.
    pub animations: Vec<(AnimId, String)>,
    /// The default's name, if it has one.
    pub default: Option<String>,
    /// The animation it names. `None`: the default.
    pub animation: Option<AnimId>,
    /// In step with its parent, with this offset when nothing keys it.
    pub offset: Option<Time>,
    /// The project's clocks, by name.
    pub clocks: Vec<(ClockId, String)>,
    /// The one it runs on. `None`: its parent's.
    pub clock: Option<ClockId>,
}

impl PlaySlot {
    pub fn build(project: &Project, node: &Node) -> Option<Self> {
        let NodeKind::Instance(instance) = &node.kind else { return None };
        let comp = project.compositions.get(&instance.comp)?;
        let mut animations: Vec<_> = comp.animations.iter().map(|(&id, a)| (id, a.name.clone())).collect();
        animations.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then(a.0.cmp(&b.0)));
        let default = comp.default_animation.and_then(|id| Some(comp.animations.get(&id)?.name.clone()));
        let animation = match instance.time {
            TimeMode::Free { animation } => animation,
            TimeMode::Synced { animation, .. } => Some(animation),
        };
        let (clocks, clock) = (clocks::by_name(project), instance.clock);
        Some(Self { animations, default, animation, offset: edit::rest_offset(node), clocks, clock })
    }

    /// The animation each entry of the dropdown is for. In step, an instance
    /// names one: there's no entry for the default.
    fn entries(&self) -> impl Iterator<Item = Option<AnimId>> {
        let default = self.offset.is_none().then_some(None);
        default.into_iter().chain(self.animations.iter().map(|(id, _)| Some(*id)))
    }

    pub fn choices(&self) -> Vec<String> {
        let name = |id| self.animations.iter().find(|(a, _)| *a == id).map(|(_, name)| name.clone());
        let default = || format!("Default ({})", self.default.as_deref().unwrap_or("none"));
        self.entries().map(|entry| entry.and_then(name).unwrap_or_else(default)).collect()
    }

    pub fn choice(&self) -> Option<u32> {
        self.entries().position(|entry| entry == self.animation).map(|i| i as u32)
    }

    pub fn chosen(&self, index: u32) -> Option<PlayEdit> {
        self.entries().nth(index as usize).map(PlayEdit::Animation)
    }

    pub fn clock_choices(&self) -> Vec<String> {
        let clocks = self.clocks.iter().map(|(_, name)| name.clone());
        std::iter::once("Its parent's".to_owned()).chain(clocks).collect()
    }

    pub fn clock_choice(&self) -> u32 {
        let at = self.clock.and_then(|id| self.clocks.iter().position(|(clock, _)| *clock == id));
        at.map_or(0, |i| i as u32 + 1)
    }

    pub fn chosen_clock(&self, index: u32) -> Option<PlayEdit> {
        match index.checked_sub(1) {
            None => Some(PlayEdit::Clock(None)),
            Some(i) => self.clocks.get(i as usize).map(|(id, _)| PlayEdit::Clock(Some(*id))),
        }
    }

    /// Whether it can go in step: it needs an animation to play.
    pub fn can_sync(&self) -> bool {
        self.offset.is_some() || self.animation.is_some() || self.default.is_some()
    }
}

/// One of a light's fields, as its widget shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum LightField {
    Color(Color),
    Intensity(f64),
    Radius(f64),
    Height(f64),
}

/// `light` with `field` set, or `None` if the field already shows that
/// (numbers compare as their fields show them, so focusing one edits nothing).
pub fn light_with(light: Light, field: LightField) -> Option<Light> {
    let mut next = light;
    let changed = match field {
        LightField::Color(c) => {
            next.color = Color { a: 1.0, ..c };
            next.color != light.color
        }
        LightField::Intensity(v) => {
            next.intensity = v as f32;
            moved(light.intensity, v, LIGHT_DIGITS.0)
        }
        LightField::Radius(v) => {
            next.radius = v as f32;
            moved(light.radius, v, LIGHT_DIGITS.1)
        }
        LightField::Height(v) => {
            next.height = v as f32;
            moved(light.height, v, LIGHT_DIGITS.1)
        }
    };
    changed.then_some(next)
}

/// Decimals the light's fields show: intensity, then lengths.
const LIGHT_DIGITS: (u32, u32) = (2, 1);

/// A light's fields in Properties (DE-40).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightSlot {
    pub light: Light,
    /// Whether the edited composition is drawn lit; unlit, lights don't show.
    pub lit: bool,
}

impl LightSlot {
    pub fn build(project: &Project, comp: CompId, kind: &NodeKind) -> Option<Self> {
        let NodeKind::Light(light) = kind else { return None };
        Some(LightSlot { light: *light, lit: project.lighting_for(None, comp).is_some() })
    }
}

/// A `SetNodeKind` changing one of light `node`'s fields, or `None` if it
/// has that already (or isn't a light).
pub fn light_edit(project: &Project, comp: CompId, node: NodeId, field: LightField) -> Option<Entry> {
    let NodeKind::Light(old) = project.compositions.get(&comp)?.nodes.get(&node)?.kind else { return None };
    let light = light_with(old, field)?;
    Some(Entry::Do(Command::SetNodeKind { comp, node, kind: Box::new(NodeKind::Light(light)) }))
}

impl PropertiesModel {
    /// What's picked in the Library (`inspected`), else the selected
    /// node of `comp`, else the document settings if nothing (or a node
    /// that no longer exists) is selected. `name` is the document's display
    /// name and `prefs` the editor's; `at` is the playhead.
    pub fn build(
        project: &Project,
        name: &str,
        prefs: &EditorPrefs,
        comp: CompId,
        selection: Option<NodeId>,
        at: At,
        inspected: Option<&Item>,
    ) -> Self {
        let picked = inspected.and_then(|item| match item {
            Item::Material(id) => MaterialView::build(project, *id).map(PropertiesModel::Material),
            Item::Sound(id) => {
                SoundView::build(project, *id).map(|view| PropertiesModel::Sound(Box::new(view)))
            }
            Item::Instrument(id, row) => InstrumentView::build(project, *id, *row)
                .map(|view| PropertiesModel::Instrument(Box::new(view))),
            Item::Scene(id) => SceneView::build(project, *id).map(PropertiesModel::Scene),
            Item::Action(name) => ActionView::build(project, name).map(PropertiesModel::Action),
            Item::Clock(id) => ClockView::build(project, *id).map(PropertiesModel::Clock),
            _ => None,
        });
        if let Some(page) = picked {
            return page;
        }
        let document = || {
            PropertiesModel::Document(DocumentView {
                name: name.to_owned(),
                settings: project.settings,
                prefs: prefs.clone(),
                publish: project.publish.clone(),
                lighting: LightingView::build(project, comp),
            })
        };
        let comp_id = comp;
        let Some(comp) = project.compositions.get(&comp) else { return document() };
        let Some((id, node)) = selection.and_then(|id| Some((id, comp.nodes.get(&id)?))) else {
            return document();
        };
        let kind = match &node.kind {
            NodeKind::Group => "Group".to_owned(),
            NodeKind::Shape(_) => "Shape".to_owned(),
            NodeKind::Flipbook(_) => "Flipbook".to_owned(),
            NodeKind::Bitmap(_) => "Bitmap".to_owned(),
            NodeKind::Text(_) => "Text".to_owned(),
            NodeKind::Instance(i) => match project.compositions.get(&i.comp) {
                Some(c) => format!("Instance of {}", c.name),
                None => "Instance".to_owned(),
            },
            NodeKind::Mask => "Mask".to_owned(),
            NodeKind::Light(_) => "Light".to_owned(),
        };
        let Some(values) = Values::build(comp, at, id) else { return document() };
        PropertiesModel::Node(Box::new(NodeView {
            id,
            name: node.name.clone(),
            kind,
            rest: node.rest,
            values,
            fields: FIELDS.into_iter().filter(|p| p.applies_to(&node.kind)).collect(),
            animation: at.animation(comp).map(|(_, a)| a.name.clone()),
            drawings: match &node.kind {
                NodeKind::Flipbook(drawings) => drawings.len() as u32,
                _ => 0,
            },
            locked: backstage_core::editor::effective(comp).get(&id).is_some_and(|f| f.locked),
            material: MaterialSlot::build(project, &node.kind),
            paint: PaintSlot::build(&node.kind),
            relief: ReliefSlot::build(project, comp_id, &node.kind),
            text: TextSlot::build(project, &node.kind, |_| None),
            light: LightSlot::build(project, comp_id, &node.kind),
            plays: PlaySlot::build(project, node),
            tags: node.tags.join(", "),
            used_tags: project.used_tags(),
        }))
    }

    /// With the weights each font can draw, which are in the fonts' files.
    pub fn with_weights(mut self, weights: impl Fn(AssetId) -> Option<(f32, f32)>) -> Self {
        if let PropertiesModel::Node(view) = &mut self
            && let Some(slot) = &mut view.text
        {
            slot.fonts.iter_mut().for_each(|f| f.weights = weights(f.id));
        }
        self
    }
}

/// A colour transform's channels as the panel shows them: a colour, and how
/// many times brighter it is, for what a colour alone can't show.
fn split_color(value: [f32; 4]) -> (Color, f32) {
    let [r, g, b, _] = value;
    let strength = r.max(g).max(b).max(1.0);
    let part = |v: f32| (v / strength).clamp(0.0, 1.0);
    (Color { r: part(r), g: part(g), b: part(b), a: 1.0 }, strength)
}

/// `value` with this colour, as bright as it was. Its alpha stays.
fn with_color(value: [f32; 4], color: Color) -> [f32; 4] {
    let (_, strength) = split_color(value);
    [color.r * strength, color.g * strength, color.b * strength, value[3]]
}

/// `value` made brighter or darker, to this strength from the one shown. A
/// colour with every channel under 1 shows 1 until its brightest gets there,
/// and black has nothing to brighten.
fn with_strength(value: [f32; 4], strength: f32) -> [f32; 4] {
    let by = strength / split_color(value).1;
    let [r, g, b, a] = value;
    [r * by, g * by, b * by, a]
}

/// A `RenameNode`, or `None` if the name is empty or unchanged.
pub fn rename(project: &Project, comp: CompId, node: NodeId, name: &str) -> Option<Entry> {
    let current = &project.compositions.get(&comp)?.nodes.get(&node)?.name;
    let name = name.trim();
    (!name.is_empty() && name != current)
        .then(|| Entry::Do(Command::RenameNode { comp, node, name: name.to_owned() }))
}

/// `tags` with `tag` added if absent, or removed if present.
pub fn toggle_tag(tags: &[String], tag: &str) -> Vec<String> {
    let tag = tag.trim();
    if tag.is_empty() {
        return tags.to_vec();
    }
    if tags.iter().any(|existing| existing == tag) {
        tags.iter().filter(|existing| existing.as_str() != tag).cloned().collect()
    } else {
        let mut next = tags.to_vec();
        next.push(tag.to_owned());
        next
    }
}

/// A `SetNodeTags` from raw comma-separated input, or `None` if the
/// normalized tags match the node's current tags.
pub fn tags_edit(project: &Project, comp: CompId, node: NodeId, raw: &str) -> Option<Entry> {
    let current = &project.compositions.get(&comp)?.nodes.get(&node)?.tags;
    let tags = edit::normalize_tags(raw);
    (tags != *current).then_some(Entry::Do(Command::SetNodeTags { comp, node, tags }))
}

/// A `SetNodeTags` toggling `tag` on `node`, or `None` if unchanged.
pub fn toggle_tag_edit(project: &Project, comp: CompId, node: NodeId, tag: &str) -> Option<Entry> {
    let current = &project.compositions.get(&comp)?.nodes.get(&node)?.tags;
    let tags = toggle_tag(current, tag);
    (tags != *current).then_some(Entry::Do(Command::SetNodeTags { comp, node, tags }))
}

/// A `SetNodeTags` setting normalized `tags`, or `None` if unchanged.
pub fn set_tags_edit(project: &Project, comp: CompId, node: NodeId, tags: Vec<String>) -> Option<Entry> {
    let current = &project.compositions.get(&comp)?.nodes.get(&node)?.tags;
    (tags != *current).then_some(Entry::Do(Command::SetNodeTags { comp, node, tags }))
}

/// A `SetPublishSettings` for a new title and/or movie file (`None` keeps
/// the current one), or `None` if nothing changed. Both are trimmed, and
/// empty means the default.
pub fn publish_edit(project: &Project, title: Option<&str>, output: Option<&str>) -> Option<Entry> {
    let current = &project.publish;
    let publish = PublishSettings {
        title: title.map_or_else(|| current.title.clone(), |t| t.trim().to_owned()),
        output: match output.map(str::trim) {
            None => current.output.clone(),
            Some("") => None,
            Some(path) => Some(path.into()),
        },
    };
    (publish != *current).then_some(Entry::Do(Command::SetPublishSettings(publish)))
}

/// One of the document's settings, as its widget shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SettingsField {
    StageWidth(u32),
    StageHeight(u32),
    Background(Color),
    PixelArt(bool),
}

/// A `SetSettings` changing one field, or `None` if nothing changed.
pub fn settings_edit(project: &Project, field: SettingsField) -> Option<Entry> {
    let mut settings = project.settings;
    match field {
        SettingsField::StageWidth(w) => settings.stage_width = w,
        SettingsField::StageHeight(h) => settings.stage_height = h,
        SettingsField::Background(c) => settings.background = c,
        SettingsField::PixelArt(on) => settings.pixel_art = on,
    }
    (settings != project.settings).then_some(Entry::Do(Command::SetSettings(settings)))
}

/// What the publish entries show when empty: the defaults, the document's
/// name as the title and `<name>.bs2m` as the movie file.
pub fn publish_placeholders(name: &str) -> (String, String) {
    (name.to_owned(), format!("{name}.{}", backstage_core::MOVIE_EXTENSION))
}

// ---------------------------------------------------------------------------
// GTK

/// How a number field is edited.
struct NumberSpec {
    label: &'static str,
    min: f64,
    max: f64,
    step: f64,
    digits: u32,
}

pub(crate) fn label_of(p: Property) -> &'static str {
    match number_spec(p) {
        Some(spec) => spec.label,
        None => match p {
            Property::Visible => "Visible",
            Property::Blend => "Blend",
            Property::ColorMultiply => "Multiply",
            Property::ColorAdd => "Add",
            _ => "?",
        },
    }
}

fn number_spec(p: Property) -> Option<NumberSpec> {
    let (label, min, max, step, digits) = match p {
        Property::X => ("X", -1e5, 1e5, 1.0, 2),
        Property::Y => ("Y", -1e5, 1e5, 1.0, 2),
        Property::Rotation => ("Rotation °", -36000.0, 36000.0, 1.0, 1),
        Property::ScaleX => ("Scale X", -1000.0, 1000.0, 0.05, 3),
        Property::ScaleY => ("Scale Y", -1000.0, 1000.0, 0.05, 3),
        Property::SkewX => ("Skew X °", -36000.0, 36000.0, 1.0, 1),
        Property::SkewY => ("Skew Y °", -36000.0, 36000.0, 1.0, 1),
        Property::PivotX => ("Pivot X", -1e5, 1e5, 1.0, 2),
        Property::PivotY => ("Pivot Y", -1e5, 1e5, 1.0, 2),
        Property::Opacity => ("Opacity", 0.0, 1.0, 0.05, 2),
        Property::Drawing => ("Drawing", 0.0, 1e6, 1.0, 0),
        Property::TimeOffset => ("Offset s", -3600.0, 3600.0, 0.1, 3),
        _ => return None,
    };
    Some(NumberSpec { label, min, max, step, digits })
}

enum Field {
    Number(gtk::SpinButton),
    Switch(gtk::Switch),
    Blend(gtk::DropDown),
    /// A colour and its strength, side by side in `row`.
    Color {
        row: gtk::Box,
        color: gtk::ColorDialogButton,
        strength: gtk::SpinButton,
    },
}

impl Field {
    fn widget(&self) -> &gtk::Widget {
        match self {
            Field::Number(w) => w.upcast_ref(),
            Field::Switch(w) => w.upcast_ref(),
            Field::Blend(w) => w.upcast_ref(),
            Field::Color { row, .. } => row.upcast_ref(),
        }
    }
}

/// One row of the node page.
struct FieldRow {
    label: gtk::Label,
    field: Field,
    /// Adds or removes the property's key at the playhead.
    key: gtk::Button,
}

pub struct Properties {
    model: Rc<RefCell<PropertiesModel>>,
    /// The relief layer the fields edit: for which node, and its index
    /// (clamped to the layers it has when shown). Panel state, not saved.
    relief_layer: (Option<NodeId>, usize),
    /// The path and gradient stops the paint fields edit, and for which
    /// node. Panel state, as the relief layer is.
    chosen_paint: (Option<NodeId>, ChosenPaint),
    /// Set while the widgets are being set from the model, so lists that
    /// change their entries aren't taken for picks.
    quiet: Rc<Cell<bool>>,
    /// Only these properties' values changed, as they do on every frame of
    /// playback: the view leaves the rest of the page alone.
    values_only: Option<BTreeSet<Property>>,
    /// The next update puts the cursor in the text's words.
    edit_words: Cell<bool>,
}

/// A colour field's half that changed.
#[derive(Debug, Clone, Copy)]
pub enum ColorPart {
    Color(Color),
    Strength(f64),
}

#[derive(Debug)]
pub enum PropertiesMsg {
    /// Boxed: a model is far larger than any other message.
    SetModel(Box<PropertiesModel>),
    /// The playhead moved, showing this node.
    SetValues(NodeId, Values),
    /// A field's widget changed.
    Edited(Property, Value),
    ColorEdited(Property, ColorPart),
    /// A field took the focus, or was pressed.
    Focused(Property),
    /// A property's ◆ was pressed.
    KeyClicked(Property),
    /// The same with the secondary button, at this point of the window.
    KeyMenu(Property, (f32, f32)),
    Renamed(String),
    TagsEdited(String),
    TagToggled(String),
    /// One of the document's settings changed. This and the fields below
    /// travel alone, to be set on the document as it is then: the panel may
    /// not have been shown the last edit yet.
    SettingsEdited(SettingsField),
    GridEdited(GridEdit),
    /// The publish title or movie file entry was committed.
    PublishEdited {
        title: Option<String>,
        output: Option<String>,
    },
    /// One of the shown owner's lighting fields changed.
    LightingEdited(LightingField),
    /// The scene's lighting choice: its own (`true`) or the project's.
    OwnLighting(bool),
    /// The node's material dropdown picked this entry.
    MaterialPicked(u32),
    /// One of a material's fields changed.
    MaterialEdited(MaterialId, MaterialField),
    /// A paint field, button, or dropdown asked for this.
    Paint(PaintAsk),
    /// The relief dropdown chose this layer.
    ReliefLayer(u32),
    /// A relief field or button asked for this, for the chosen layer
    /// (`Add` names its own path).
    Relief(ReliefAsk),
    /// One of a text's fields changed.
    TextEdited(TextField),
    /// Put the cursor in the words of the text shown, to type over them.
    EditWords,
    /// One of a light's fields changed.
    LightEdited(LightField),
    /// The animation dropdown picked this entry.
    AnimationPicked(u32),
    /// The timing dropdown: in step with the parent (`true`), or on its own.
    InStep(bool),
    /// The clock dropdown picked this entry.
    ClockPicked(u32),
    /// The page of the sound shown asks for this.
    Sound(SoundAsk),
    /// The instrument shown.
    Instrument(InstrumentField),
    /// The scene shown changed.
    SceneEdited(SceneEdit),
    /// The action shown changed.
    ActionEdited(ActionEdit),
    /// One of the shown clock's fields changed.
    ClockEdited(ClockField),
}

/// What the paint section's fields edit: a path, and a stop of each of its
/// gradients.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
struct ChosenPaint {
    path: usize,
    fill_stop: usize,
    stroke_stop: usize,
}

impl ChosenPaint {
    fn stop(&self, part: Part) -> usize {
        match part {
            Part::Fill => self.fill_stop,
            Part::Stroke => self.stroke_stop,
        }
    }

    fn with_stop(mut self, part: Part, stop: usize) -> Self {
        match part {
            Part::Fill => self.fill_stop = stop,
            Part::Stroke => self.stroke_stop = stop,
        }
        self
    }

    /// Within what `slot` has.
    fn within(self, slot: &PaintSlot) -> Self {
        let path = self.path.min(slot.paths.len().saturating_sub(1));
        let last = |part| {
            let paint = slot.paths.get(path).and_then(|p| p.paint(part));
            paint.map_or(0, |p| paint::stops(p).len().saturating_sub(1))
        };
        Self {
            path,
            fill_stop: self.fill_stop.min(last(Part::Fill)),
            stroke_stop: self.stroke_stop.min(last(Part::Stroke)),
        }
    }
}

/// What a paint widget asks of the chosen path and stop.
#[derive(Debug, Clone, Copy)]
pub enum PaintAsk {
    Path(usize),
    Stop(Part, usize),
    Color(Part, Color),
    Offset(Part, f64),
    AddStop(Part),
    RemoveStop(Part),
    /// An edit that needs no stop.
    Edit(PaintEdit),
}

/// What a relief widget asks of the chosen layer.
#[derive(Debug, Clone, Copy)]
pub enum ReliefAsk {
    Add(usize, ReliefKind),
    Set(Measure, f64),
    Kind(u32),
    Move { earlier: bool },
    Remove,
}

/// A change to one of the document view's grid fields (editor prefs, not
/// an edit: `PropertiesOutput::EditGrid`). Only the field the widget shows
/// travels, so a stale copy of the other prefs (the timeline's,
/// changed meanwhile) can't be written back.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GridEdit {
    Spacing(f32),
    Snap(bool),
}

/// `prefs` with `edit` applied, or `None` if nothing would change.
pub fn grid_edit(prefs: &EditorPrefs, edit: GridEdit) -> Option<EditorPrefs> {
    let mut next = prefs.clone();
    match edit {
        GridEdit::Spacing(spacing) => next.spatial_grid = spacing,
        GridEdit::Snap(on) => next.spatial_snap = on,
    }
    (next != *prefs).then_some(next)
}

#[derive(Debug)]
pub enum PropertiesOutput {
    /// Set the property's key at the playhead, or its rest value if it has
    /// no keys. These three carry the playhead they were made at: it may have
    /// moved on since.
    EditValue {
        node: NodeId,
        property: Property,
        value: Value,
        at: At,
    },
    /// Add its key at the playhead (`on`), or remove the one there.
    SetKeyed {
        node: NodeId,
        property: Property,
        on: bool,
        at: At,
    },
    KeyMenu {
        node: NodeId,
        property: Property,
        at: At,
        place: (f32, f32),
    },
    /// A keyed value is about to be edited as it was at this playhead: stop
    /// playing there.
    Hold(At),
    Rename {
        node: NodeId,
        name: String,
    },
    SetTags {
        node: NodeId,
        tags: Vec<String>,
    },
    ToggleTag {
        node: NodeId,
        tag: String,
    },
    EditSettings(SettingsField),
    EditGrid(GridEdit),
    EditPublish {
        title: Option<String>,
        output: Option<String>,
    },
    EditLighting {
        owner: LightingOwner,
        field: LightingField,
    },
    OwnLighting {
        scene: StateId,
        own: bool,
    },
    AssignMaterial {
        node: NodeId,
        material: Option<MaterialId>,
    },
    NewMaterialFor {
        node: NodeId,
    },
    EditMaterial {
        id: MaterialId,
        field: MaterialField,
    },
    EditPaint {
        node: NodeId,
        path: usize,
        edit: PaintEdit,
    },
    EditRelief {
        node: NodeId,
        edit: ReliefEdit,
    },
    EditText {
        node: NodeId,
        field: TextField,
    },
    EditLight {
        node: NodeId,
        field: LightField,
    },
    EditPlay {
        node: NodeId,
        edit: PlayEdit,
    },
    EditSound {
        id: SoundId,
        field: SoundField,
    },
    EditSong(SoundId, SongEdit),
    /// Edit the notes of this song.
    OpenSong(SoundId),
    /// Play this, or stop (`None`).
    Listen(Option<Heard>),
    EditScene {
        id: StateId,
        edit: SceneEdit,
    },
    EditAction {
        name: String,
        edit: ActionEdit,
    },
    EditClock {
        id: ClockId,
        field: ClockField,
    },
}

pub struct PropertiesWidgets {
    stack: gtk::Stack,
    heading: gtk::Label,
    name: ShownEntry,
    kind: gtk::Label,
    tags: ShownEntry,
    tag_chips: gtk::FlowBox,
    tag_chip_buttons: RefCell<Vec<(String, gtk::ToggleButton)>>,
    rows: BTreeMap<Property, FieldRow>,
    doc_name: gtk::Label,
    width: gtk::SpinButton,
    height: gtk::SpinButton,
    background: gtk::ColorDialogButton,
    pixel_art: gtk::Switch,
    grid_spacing: gtk::SpinButton,
    grid_snap: gtk::Switch,
    publish_title: ShownEntry,
    movie_file: ShownEntry,
    lighting: LightingWidgets,
    plays: PlayWidgets,
    material_row: KeyRow,
    material_choices: gtk::StringList,
    material: gtk::DropDown,
    /// The node's material's fields.
    shared: MaterialFields,
    paint: PaintSection,
    relief: ReliefWidgets,
    text: TextWidgets,
    light: LightWidgets,
    /// The material page's.
    inspected: MaterialFields,
    sound: SoundPage,
    instrument: InstrumentPage,
    scene: ScenePage,
    action: ActionPage,
    clock: ClockPage,
}

/// A material's fields, on the material page or under a node's picker.
struct MaterialFields {
    name_row: KeyRow,
    name: ShownEntry,
    rows: Vec<KeyRow>,
    emission: gtk::SpinButton,
    gloss: gtk::SpinButton,
    shininess: gtk::SpinButton,
    glass: gtk::Switch,
    refraction_row: KeyRow,
    refraction: gtk::SpinButton,
    note: gtk::Label,
}

/// Builds a material's fields into `grid` from `row` on, for the material
/// `shown` picks out of the panel's model. Each field reports the whole
/// material with its change.
fn material_fields(
    grid: &gtk::Grid,
    row: &mut i32,
    model: &Rc<RefCell<PropertiesModel>>,
    sender: &ComponentSender<Properties>,
    quiet: &Rc<Cell<bool>>,
    shown: fn(&PropertiesModel) -> Option<&MaterialView>,
) -> MaterialFields {
    let mut attach = |key: &str, widget: &gtk::Widget| {
        let key = key_label(key);
        grid.attach(&key, 0, *row, 1, 1);
        grid.attach(widget, 1, *row, 1, 1);
        *row += 1;
        KeyRow { key, widget: widget.clone() }
    };
    let name = gtk::Entry::new();
    name.set_hexpand(true);
    let name_row = attach("Material", name.upcast_ref());
    let emission = spin(0.0, 64.0, 0.1, MATERIAL_DIGITS.emission);
    emission.set_tooltip_text(Some("Shines on its own at this many times its colour; past 1 it glows"));
    let emission_row = attach("Emission", emission.upcast_ref());
    let gloss = spin(0.0, 16.0, 0.05, MATERIAL_DIGITS.gloss);
    gloss.set_tooltip_text(Some("How strong its highlights are (0 is matte)"));
    let gloss_row = attach("Gloss", gloss.upcast_ref());
    let shininess = spin(0.0, 1024.0, 1.0, MATERIAL_DIGITS.shininess);
    shininess.set_tooltip_text(Some("How tight its highlights are: higher is a smaller, sharper spot"));
    let shininess_row = attach("Shininess", shininess.upcast_ref());
    let glass = switch();
    glass.set_halign(gtk::Align::Start);
    glass.set_tooltip_text(Some(
        "See-through: shows what's drawn behind, bent by relief and tinted by the fill",
    ));
    let glass_row = attach("Glass", glass.upcast_ref());
    let refraction = spin(0.0, Glass::MAX_REFRACTION as f64, 0.5, MATERIAL_DIGITS.refraction);
    refraction.set_tooltip_text(Some("How far a tilted surface bends what's behind it, in stage units"));
    let refraction_row = attach("Refraction", refraction.upcast_ref());
    let note = gtk::Label::new(None);
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.add_css_class("dim-label");
    grid.attach(&note, 1, *row, 1, 1);
    *row += 1;

    // Nothing while the panel shows the model: setting a widget isn't an
    // edit, even when it can't show the value exactly.
    let now = {
        let (model, quiet) = (model.clone(), quiet.clone());
        move || if quiet.get() { None } else { shown(&model.borrow()).cloned() }
    };
    // Each field sends only its own value.
    let report = {
        let sender = sender.clone();
        move |field: MaterialField| {
            if let Some(view) = now() {
                sender.input(PropertiesMsg::MaterialEdited(view.id, field));
            }
        }
    };
    let (f, e) = (report.clone(), name.clone());
    commit_on_leave(&name, move || f(MaterialField::Name(e.text().to_string())));
    for (w, field) in [
        (&emission, MaterialField::Emission as fn(f64) -> MaterialField),
        (&gloss, MaterialField::Gloss),
        (&shininess, MaterialField::Shininess),
        (&refraction, MaterialField::Refraction),
    ] {
        let f = report.clone();
        w.connect_value_changed(move |w| f(field(w.value())));
    }
    glass.connect_active_notify(move |w| report(MaterialField::Glass(w.is_active())));

    MaterialFields {
        name_row,
        name: name.into(),
        rows: vec![emission_row, gloss_row, shininess_row, glass_row],
        emission,
        gloss,
        shininess,
        glass,
        refraction_row,
        refraction,
        note,
    }
}

impl MaterialFields {
    fn show(&self, view: Option<&MaterialView>, editable: bool) {
        self.name_row.set_visible(view.is_some());
        for row in &self.rows {
            row.set_visible(view.is_some());
            row.widget.set_sensitive(editable);
        }
        self.name.set_sensitive(editable);
        self.note.set_visible(view.is_some());
        let Some(view) = view else {
            self.refraction_row.set_visible(false);
            return;
        };
        let m = &view.material;
        self.name.show(view.id, &m.name);
        show_number(&self.emission, m.emission as f64);
        show_number(&self.gloss, m.gloss as f64);
        show_number(&self.shininess, m.shininess as f64);
        show_switch(&self.glass, m.glass.is_some());
        self.refraction_row.set_visible(m.glass.is_some());
        self.refraction.set_sensitive(editable);
        if let Some(g) = m.glass {
            show_number(&self.refraction, g.refraction as f64);
        }
        self.note.set_label(&view.note());
    }
}

/// A key label and its field, shown or hidden together.
pub(crate) struct KeyRow {
    pub(crate) key: gtk::Label,
    pub(crate) widget: gtk::Widget,
}

impl KeyRow {
    pub(crate) fn set_visible(&self, visible: bool) {
        self.key.set_visible(visible);
        self.widget.set_visible(visible);
    }
}

/// The document page's lighting section.
struct LightingWidgets {
    owner_row: KeyRow,
    owner: gtk::DropDown,
    lit_row: KeyRow,
    lit: gtk::Switch,
    ambient_row: KeyRow,
    ambient: gtk::ColorDialogButton,
    exposure_row: KeyRow,
    exposure: gtk::SpinButton,
    bloom_row: KeyRow,
    bloom: gtk::Switch,
    threshold_row: KeyRow,
    threshold: gtk::SpinButton,
    strength_row: KeyRow,
    strength: gtk::SpinButton,
    radius_row: KeyRow,
    radius: gtk::SpinButton,
}

/// Whether a spin button showing `digits` decimals moved visibly from
/// `old`: setting one to a value it can't show exactly isn't an edit.
/// Compared as the text each shows (Rust rounds as GTK's printf does), so
/// leaving a field showing 11.2 for 11.25 doesn't count as a change.
pub(crate) fn moved(old: impl Into<f64>, new: f64, digits: u32) -> bool {
    decimals(old.into(), digits) != decimals(new, digits)
}

/// `value` with `digits` decimals, and no sign if that leaves zero: a field
/// showing -0.0 reads it back as 0.
fn decimals(value: f64, digits: u32) -> String {
    let text = format!("{value:.*}", digits as usize);
    match text.strip_prefix('-') {
        Some(zero) if zero.bytes().all(|b| matches!(b, b'0' | b'.')) => zero.to_owned(),
        _ => text,
    }
}

/// Shows `value` in `spin`, widening its range first if it lies outside:
/// the range is an editing aid, and clamping a valid value would change
/// the document just by showing it.
pub(crate) fn show_number(spin: &gtk::SpinButton, value: f64) {
    let range = spin.adjustment();
    if value > range.upper() {
        range.set_upper(value);
    }
    if value < range.lower() {
        range.set_lower(value);
    }
    spin.set_value(value);
}

fn to_rgba(c: Color) -> gdk::RGBA {
    gdk::RGBA::new(c.r, c.g, c.b, c.a)
}

pub(crate) fn from_rgba(c: gdk::RGBA) -> Color {
    Color { r: c.red(), g: c.green(), b: c.blue(), a: c.alpha() }
}

/// Sets a colour button without firing a change it doesn't need.
pub(crate) fn show_color(button: &gtk::ColorDialogButton, c: Color) {
    if button.rgba().to_str() != to_rgba(c).to_str() {
        button.set_rgba(&to_rgba(c));
    }
}

/// Builds the lighting section into `grid` from `row` on. Each field
/// reports its own value.
fn lighting_section(
    grid: &gtk::Grid,
    mut row: i32,
    model: &Rc<RefCell<PropertiesModel>>,
    sender: &ComponentSender<Properties>,
    quiet: &Rc<Cell<bool>>,
) -> LightingWidgets {
    let heading = gtk::Label::new(Some("Lighting"));
    heading.set_xalign(0.0);
    heading.add_css_class("heading");
    heading.set_margin_top(8);
    grid.attach(&heading, 0, row, 2, 1);
    row += 1;
    let mut attach = |key: &str, widget: &gtk::Widget| {
        let key = key_label(key);
        grid.attach(&key, 0, row, 1, 1);
        grid.attach(widget, 1, row, 1, 1);
        row += 1;
        KeyRow { key, widget: widget.clone() }
    };
    let owner = gtk::DropDown::from_strings(&["The project's", "Its own"]);
    owner.set_tooltip_text(Some(
        "A scene can have its own lighting, which replaces the project's while it runs",
    ));
    let owner_row = attach("Scene", owner.upcast_ref());
    let lit = switch();
    lit.set_halign(gtk::Align::Start);
    lit.set_tooltip_text(Some("Light the project: lights, materials, relief, and glow"));
    let lit_row = attach("Lit", lit.upcast_ref());
    // Ambient light has no alpha: the lighting pass reads only its colour.
    let ambient = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
    ambient.set_halign(gtk::Align::Start);
    ambient.set_tooltip_text(Some("The light everything gets, wherever it is"));
    let ambient_row = attach("Ambient", ambient.upcast_ref());
    let exposure = spin(0.0, 16.0, 0.05, LIGHTING_DIGITS);
    exposure.set_tooltip_text(Some("Scales all light before the tone map"));
    let exposure_row = attach("Exposure", exposure.upcast_ref());
    let bloom = switch();
    bloom.set_halign(gtk::Align::Start);
    bloom.set_tooltip_text(Some("A glow around what's brighter than white"));
    let bloom_row = attach("Bloom", bloom.upcast_ref());
    let threshold = spin(0.0, 16.0, 0.05, LIGHTING_DIGITS);
    threshold.set_tooltip_text(Some("How bright light must be to glow"));
    let threshold_row = attach("Threshold", threshold.upcast_ref());
    let strength = spin(0.0, 8.0, 0.05, LIGHTING_DIGITS);
    let strength_row = attach("Strength", strength.upcast_ref());
    let radius = spin(0.0, 256.0, 1.0, BLOOM_RADIUS_DIGITS);
    radius.set_tooltip_text(Some("How far the glow spreads, in stage units"));
    let radius_row = attach("Radius", radius.upcast_ref());

    // Nothing while the panel shows the model (see `material_fields`).
    let now = {
        let (model, quiet) = (model.clone(), quiet.clone());
        move || match &*model.borrow() {
            PropertiesModel::Document(doc) if !quiet.get() => Some(doc.lighting.clone()),
            _ => None,
        }
    };
    let (s, n) = (sender.clone(), now.clone());
    owner.connect_selected_notify(move |d| {
        if n().is_some() {
            s.input(PropertiesMsg::OwnLighting(d.selected() == 1));
        }
    });
    // Each field sends only its own value.
    let report = {
        let sender = sender.clone();
        move |field: LightingField| {
            if now().is_some() {
                sender.input(PropertiesMsg::LightingEdited(field));
            }
        }
    };
    for (w, field) in
        [(&lit, LightingField::Lit as fn(bool) -> LightingField), (&bloom, LightingField::Bloom)]
    {
        let f = report.clone();
        w.connect_active_notify(move |w| f(field(w.is_active())));
    }
    for (w, field) in [
        (&exposure, LightingField::Exposure as fn(f64) -> LightingField),
        (&threshold, LightingField::Threshold),
        (&strength, LightingField::Strength),
        (&radius, LightingField::Radius),
    ] {
        let f = report.clone();
        w.connect_value_changed(move |w| f(field(w.value())));
    }
    ambient.connect_rgba_notify(move |w| report(LightingField::Ambient(from_rgba(w.rgba()))));

    LightingWidgets {
        owner_row,
        owner,
        lit_row,
        lit,
        ambient_row,
        ambient,
        exposure_row,
        exposure,
        bloom_row,
        bloom,
        threshold_row,
        threshold,
        strength_row,
        strength,
        radius_row,
        radius,
    }
}

impl LightingWidgets {
    fn show(&self, view: &LightingView) {
        let scene = view.scene.as_ref();
        self.owner_row.set_visible(scene.is_some());
        if let Some((_, name)) = scene {
            self.owner_row.key.set_label(&format!("Scene “{name}”"));
        }
        let own = matches!(view.owner, LightingOwner::Scene(_));
        self.owner.set_selected(own as u32);
        // A scene's own lighting is always lit: the project's can be off.
        self.lit_row.set_visible(!own);
        show_switch(&self.lit, view.lighting.is_some());
        let lit = view.lighting.is_some();
        for row in [&self.ambient_row, &self.exposure_row, &self.bloom_row] {
            row.set_visible(lit);
        }
        let bloom = view.lighting.and_then(|l| l.bloom);
        for row in [&self.threshold_row, &self.strength_row, &self.radius_row] {
            row.set_visible(bloom.is_some());
        }
        if let Some(l) = view.lighting {
            show_color(&self.ambient, l.ambient);
            show_number(&self.exposure, l.exposure as f64);
            show_switch(&self.bloom, bloom.is_some());
        }
        if let Some(b) = bloom {
            show_number(&self.threshold, b.threshold as f64);
            show_number(&self.strength, b.strength as f64);
            show_number(&self.radius, b.radius as f64);
        }
    }
}

/// A light's fields (DE-40).
struct LightWidgets {
    heading: gtk::Label,
    rows: Vec<KeyRow>,
    color: gtk::ColorDialogButton,
    intensity: gtk::SpinButton,
    radius: gtk::SpinButton,
    height: gtk::SpinButton,
    note: gtk::Label,
}

/// Builds a light's section into `grid` from `row` on. Each field reports
/// the light's fields with its change.
fn light_section(
    grid: &gtk::Grid,
    mut row: i32,
    sender: &ComponentSender<Properties>,
    quiet: &Rc<Cell<bool>>,
) -> LightWidgets {
    let heading = gtk::Label::new(Some("Light"));
    heading.set_xalign(0.0);
    heading.add_css_class("heading");
    heading.set_margin_top(8);
    grid.attach(&heading, 0, row, 2, 1);
    row += 1;
    let mut rows = Vec::new();
    let mut attach = |key: &str, widget: &gtk::Widget| {
        let key = key_label(key);
        grid.attach(&key, 0, row, 1, 1);
        grid.attach(widget, 1, row, 1, 1);
        row += 1;
        rows.push(KeyRow { key, widget: widget.clone() });
    };
    // A light's colour has no alpha: the lighting pass reads only its colour.
    let color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
    color.set_halign(gtk::Align::Start);
    color.set_tooltip_text(Some("The light's colour; the node's colour transform tints it"));
    attach("Colour", color.upcast_ref());
    let intensity = spin(0.0, 16.0, 0.05, LIGHT_DIGITS.0);
    intensity.set_tooltip_text(Some("How bright: past 1 is brighter than white, which bloom shows"));
    attach("Intensity", intensity.upcast_ref());
    let radius = spin(1.0, 4096.0, 1.0, LIGHT_DIGITS.1);
    radius.set_tooltip_text(Some("Where it has dimmed to half, in the node's units (the outer ring)"));
    attach("Radius", radius.upcast_ref());
    let height = spin(0.0, 4096.0, 1.0, LIGHT_DIGITS.1);
    height.set_tooltip_text(Some(
        "How far above the stage it hangs (the dashed ring): low lights rake across relief",
    ));
    attach("Height", height.upcast_ref());
    let note = gtk::Label::new(Some("Lights show only when the scene is lit (the document's Lighting)"));
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.add_css_class("dim-label");
    grid.attach(&note, 1, row, 1, 1);

    // Each field sends only its own value, and nothing while shown.
    let (s, q) = (sender.clone(), quiet.clone());
    color.connect_rgba_notify(move |w| {
        if !q.get() {
            s.input(PropertiesMsg::LightEdited(LightField::Color(from_rgba(w.rgba()))));
        }
    });
    for (w, field) in [
        (&intensity, LightField::Intensity as fn(f64) -> LightField),
        (&radius, LightField::Radius),
        (&height, LightField::Height),
    ] {
        let (s, q) = (sender.clone(), quiet.clone());
        w.connect_value_changed(move |w| {
            if !q.get() {
                s.input(PropertiesMsg::LightEdited(field(w.value())));
            }
        });
    }
    LightWidgets { heading, rows, color, intensity, radius, height, note }
}

impl LightWidgets {
    fn show(&self, slot: Option<&LightSlot>, editable: bool) {
        self.heading.set_visible(slot.is_some());
        for row in &self.rows {
            row.set_visible(slot.is_some());
            row.widget.set_sensitive(editable);
        }
        self.note.set_visible(slot.is_some_and(|s| !s.lit));
        let Some(slot) = slot else { return };
        let l = slot.light;
        show_color(&self.color, Color { a: 1.0, ..l.color });
        show_number(&self.intensity, l.intensity as f64);
        show_number(&self.radius, l.radius as f64);
        show_number(&self.height, l.height as f64);
    }
}

/// An instance's animation, timing, and clock.
struct PlayWidgets {
    animation_row: KeyRow,
    choices: gtk::StringList,
    animation: gtk::DropDown,
    timing_row: KeyRow,
    timing: gtk::DropDown,
    clock_row: KeyRow,
    clocks: gtk::StringList,
    clock: gtk::DropDown,
}

/// The rows of an instance's dropdowns.
const PLAY_ROWS: i32 = 3;

/// Builds an instance's dropdowns into `grid` from `row` on.
fn play_section(
    grid: &gtk::Grid,
    row: i32,
    sender: &ComponentSender<Properties>,
    quiet: &Rc<Cell<bool>>,
) -> PlayWidgets {
    let attach = |name: &str, row: i32, drop: &gtk::DropDown, picked: fn(u32) -> PropertiesMsg| {
        let key = key_label(name);
        grid.attach(&key, 0, row, 1, 1);
        grid.attach(drop, 1, row, 1, 1);
        let (s, q) = (sender.clone(), quiet.clone());
        drop.connect_selected_notify(move |d| {
            if !q.get() && d.selected() != gtk::INVALID_LIST_POSITION {
                s.input(picked(d.selected()));
            }
        });
        KeyRow { key, widget: drop.clone().upcast() }
    };
    let choices = gtk::StringList::new(&[]);
    let animation = gtk::DropDown::new(Some(choices.clone()), None::<gtk::Expression>);
    animation.set_hexpand(true);
    animation.set_tooltip_text(Some("Which of its composition's animations it plays"));
    let animation_row = attach("Plays", row, &animation, PropertiesMsg::AnimationPicked);
    let timing = gtk::DropDown::from_strings(&["On its own", "In step"]);
    timing.set_tooltip_text(Some(
        "On its own: from when it appears, whatever the animation around it does.\n\
         In step: at the time of the animation around it, plus the offset",
    ));
    let timing_row = attach("Timing", row + 1, &timing, |i| PropertiesMsg::InStep(i == 1));
    let clocks = gtk::StringList::new(&[]);
    let clock = gtk::DropDown::new(Some(clocks.clone()), None::<gtk::Expression>);
    clock.set_tooltip_text(Some(
        "The clock it and everything in it runs on. Game code can slow or stop a clock, and what's on it",
    ));
    let clock_row = attach("Clock", row + 2, &clock, PropertiesMsg::ClockPicked);
    PlayWidgets { animation_row, choices, animation, timing_row, timing, clock_row, clocks, clock }
}

impl PlayWidgets {
    fn show(&self, slot: Option<&PlaySlot>, editable: bool) {
        self.animation_row.set_visible(slot.is_some());
        self.timing_row.set_visible(slot.is_some());
        // Without clocks there's nothing to choose.
        self.clock_row.set_visible(slot.is_some_and(|slot| !slot.clocks.is_empty()));
        let Some(slot) = slot else { return };
        show_choices(&self.choices, &slot.choices());
        self.animation.set_selected(slot.choice().unwrap_or(gtk::INVALID_LIST_POSITION));
        self.animation.set_sensitive(editable && !slot.animations.is_empty());
        self.timing.set_selected(slot.offset.is_some() as u32);
        self.timing.set_sensitive(editable && slot.can_sync());
        show_choices(&self.clocks, &slot.clock_choices());
        self.clock.set_selected(slot.clock_choice());
        self.clock.set_sensitive(editable);
    }
}

/// Lists `choices` in a dropdown, if it doesn't already.
pub(crate) fn show_choices(list: &gtk::StringList, choices: &[String]) {
    let current: Vec<String> = (0..list.n_items()).filter_map(|i| list.string(i).map(Into::into)).collect();
    if current != choices {
        let refs: Vec<&str> = choices.iter().map(String::as_str).collect();
        list.splice(0, list.n_items(), &refs);
    }
}

/// A shape's relief section: which layer, its kind and measures, and
/// buttons to add, reorder, and remove layers.
struct ReliefWidgets {
    layer_row: KeyRow,
    layers: gtk::StringList,
    layer: gtk::DropDown,
    none: gtk::Label,
    earlier: gtk::Button,
    later: gtk::Button,
    remove: gtk::Button,
    add: gtk::MenuButton,
    add_list: gtk::Box,
    /// The layers `add_list` offers: from which path, and of what kind.
    adds: RefCell<Vec<(usize, ReliefKind)>>,
    kind_row: KeyRow,
    kind: gtk::DropDown,
    line: gtk::Label,
    measures: Vec<(Measure, KeyRow, gtk::SpinButton)>,
    note: gtk::Label,
    sender: ComponentSender<Properties>,
}

/// Decimals the relief fields show.
const RELIEF_DIGITS: u32 = 2;

/// Builds the relief section into `grid` from `row` on.
fn relief_section(
    grid: &gtk::Grid,
    row: &mut i32,
    sender: &ComponentSender<Properties>,
    quiet: &Rc<Cell<bool>>,
) -> ReliefWidgets {
    let mut attach = |key: &str, widget: &gtk::Widget| {
        let key = key_label(key);
        grid.attach(&key, 0, *row, 1, 1);
        grid.attach(widget, 1, *row, 1, 1);
        *row += 1;
        KeyRow { key, widget: widget.clone() }
    };
    let ask = |a: ReliefAsk| {
        let (s, q) = (sender.clone(), quiet.clone());
        move || {
            if !q.get() {
                s.input(PropertiesMsg::Relief(a));
            }
        }
    };

    let layers = gtk::StringList::new(&[]);
    let layer = gtk::DropDown::new(Some(layers.clone()), None::<gtk::Expression>);
    layer.set_hexpand(true);
    layer.set_tooltip_text(Some(
        "The layer the fields below edit. Layers apply in order, each over the ones before it",
    ));
    let (s, q) = (sender.clone(), quiet.clone());
    layer.connect_selected_notify(move |d| {
        if !q.get() && d.selected() != gtk::INVALID_LIST_POSITION {
            s.input(PropertiesMsg::ReliefLayer(d.selected()));
        }
    });
    let none = gtk::Label::new(Some("None"));
    none.set_xalign(0.0);
    none.set_hexpand(true);
    none.add_css_class("dim-label");
    let button = |icon: &str, tip: &str, a: ReliefAsk| {
        let b = gtk::Button::from_icon_name(icon);
        b.set_tooltip_text(Some(tip));
        b.add_css_class("flat");
        let f = ask(a);
        b.connect_clicked(move |_| f());
        b
    };
    let earlier = button(
        "go-up-symbolic",
        "Apply earlier, under the layer before it",
        ReliefAsk::Move { earlier: true },
    );
    let later = button(
        "go-down-symbolic",
        "Apply later, over the layer after it",
        ReliefAsk::Move { earlier: false },
    );
    let remove = button("list-remove-symbolic", "Remove this layer", ReliefAsk::Remove);
    let add_list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let add_scroll = gtk::ScrolledWindow::new();
    add_scroll.set_hscrollbar_policy(gtk::PolicyType::Never);
    add_scroll.set_propagate_natural_height(true);
    add_scroll.set_propagate_natural_width(true);
    add_scroll.set_max_content_height(320);
    add_scroll.set_child(Some(&add_list));
    let popover = gtk::Popover::new();
    popover.set_child(Some(&add_scroll));
    let add = gtk::MenuButton::new();
    add.set_icon_name("list-add-symbolic");
    add.set_tooltip_text(Some("Add a layer on top, from one of the shape's paths"));
    add.add_css_class("flat");
    add.set_popover(Some(&popover));
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bar.append(&layer);
    bar.append(&none);
    bar.append(&earlier);
    bar.append(&later);
    bar.append(&remove);
    bar.append(&add);
    let layer_row = attach("Relief", bar.upcast_ref());

    let names: Vec<&str> = ReliefKind::OUTLINED.iter().map(|k| k.name()).collect();
    let kind = gtk::DropDown::from_strings(&names);
    kind.set_hexpand(true);
    let (s, q) = (sender.clone(), quiet.clone());
    kind.connect_selected_notify(move |d| {
        if !q.get() && d.selected() != gtk::INVALID_LIST_POSITION {
            s.input(PropertiesMsg::Relief(ReliefAsk::Kind(d.selected())));
        }
    });
    let line = gtk::Label::new(Some(ReliefKind::Line.name()));
    line.set_xalign(0.0);
    line.set_tooltip_text(Some(ReliefKind::Line.tooltip()));
    let kinds = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    kinds.append(&kind);
    kinds.append(&line);
    let kind_row = attach("Layer kind", kinds.upcast_ref());

    let measures = Measure::ALL
        .into_iter()
        .map(|m| {
            let (min, max) = m.range();
            let spin = spin(min, max, 0.5, RELIEF_DIGITS);
            spin.set_tooltip_text(Some(m.tooltip()));
            let (s, q) = (sender.clone(), quiet.clone());
            spin.connect_value_changed(move |w| {
                if !q.get() {
                    s.input(PropertiesMsg::Relief(ReliefAsk::Set(m, w.value())));
                }
            });
            let key_row = attach(m.label(), spin.upcast_ref());
            (m, key_row, spin)
        })
        .collect();
    let note = gtk::Label::new(Some(
        "Relief shows when the project is lit (Lighting, in the document's properties)",
    ));
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.add_css_class("dim-label");
    grid.attach(&note, 1, *row, 1, 1);
    *row += 1;

    ReliefWidgets {
        layer_row,
        layers,
        layer,
        none,
        earlier,
        later,
        remove,
        add,
        add_list,
        adds: RefCell::default(),
        kind_row,
        kind,
        line,
        measures,
        note,
        sender: sender.clone(),
    }
}

impl ReliefWidgets {
    /// Shows `slot` (hiding the section with none), with its layer
    /// `chosen` (already clamped) in the fields.
    fn show(&self, slot: Option<&ReliefSlot>, chosen: usize, editable: bool) {
        self.layer_row.set_visible(slot.is_some());
        let layer = slot.and_then(|s| s.layers.get(chosen));
        self.note.set_visible(slot.is_some_and(|s| !s.lit));
        self.kind_row.set_visible(layer.is_some());
        for (m, row, spin) in &self.measures {
            let value = layer.and_then(|l| l.measures.iter().find(|(lm, _)| lm == m)).map(|&(_, v)| v);
            row.set_visible(value.is_some());
            spin.set_sensitive(editable);
            if let Some(v) = value {
                show_number(spin, v as f64);
            }
        }
        let Some(slot) = slot else { return };

        let labels: Vec<&str> = slot.layers.iter().map(|l| l.label.as_str()).collect();
        let current: Vec<String> =
            (0..self.layers.n_items()).filter_map(|i| self.layers.string(i).map(Into::into)).collect();
        if current != labels {
            self.layers.splice(0, self.layers.n_items(), &labels);
        }
        let any = !slot.layers.is_empty();
        self.layer.set_visible(any);
        self.none.set_visible(!any);
        if any {
            self.layer.set_selected(chosen as u32);
        }
        self.earlier.set_sensitive(editable && any && chosen > 0);
        self.later.set_sensitive(editable && chosen + 1 < slot.layers.len());
        self.remove.set_sensitive(editable && any);
        self.add.set_sensitive(editable);
        let swells = (0..slot.paths).map(|path| (path, ReliefKind::Soft));
        let grooves = slot.stroked.iter().map(|&path| (path, ReliefKind::Line));
        let adds: Vec<_> = swells.chain(grooves).collect();
        if *self.adds.borrow() != adds {
            while let Some(child) = self.add_list.first_child() {
                self.add_list.remove(&child);
            }
            for &(path, kind) in &adds {
                let what = if kind == ReliefKind::Line { "Groove" } else { "Soft swell" };
                let item = gtk::Button::with_label(&format!("{what} from path {}", path + 1));
                item.add_css_class("flat");
                if let Some(label) = item.child() {
                    label.set_halign(gtk::Align::Start);
                }
                let (s, add) = (self.sender.clone(), self.add.clone());
                item.connect_clicked(move |_| {
                    add.popdown();
                    s.input(PropertiesMsg::Relief(ReliefAsk::Add(path, kind)));
                });
                self.add_list.append(&item);
            }
            *self.adds.borrow_mut() = adds;
        }

        if let Some(layer) = layer {
            let outlined = ReliefKind::OUTLINED.iter().position(|&k| k == layer.kind);
            self.kind.set_visible(outlined.is_some());
            self.line.set_visible(outlined.is_none());
            self.kind.set_sensitive(editable);
            if let Some(i) = outlined {
                self.kind.set_selected(i as u32);
                self.kind.set_tooltip_text(Some(layer.kind.tooltip()));
            }
        }
    }
}

/// One paint's rows in the paint section: a path's fill, or its stroke's.
struct PaintWidgets {
    part: Part,
    row: KeyRow,
    kind: gtk::DropDown,
    color: gtk::ColorDialogButton,
    stop_row: KeyRow,
    stop_names: gtk::StringList,
    stop: gtk::DropDown,
    add: gtk::Button,
    remove: gtk::Button,
    offset_row: KeyRow,
    offset: gtk::SpinButton,
    ends: Vec<(End, KeyRow, gtk::SpinButton)>,
}

/// The paint section: a shape's paths, and the chosen one's paints.
struct PaintSection {
    path_row: KeyRow,
    path_names: gtk::StringList,
    path: gtk::DropDown,
    fill: PaintWidgets,
    stroke: PaintWidgets,
    width_row: KeyRow,
    width: gtk::SpinButton,
    cap_row: KeyRow,
    cap: gtk::DropDown,
    join_row: KeyRow,
    join: gtk::DropDown,
    miter_row: KeyRow,
    miter: gtk::SpinButton,
}

/// Attaches `key` and `widget` as `grid`'s row `row`, and moves it on.
fn attach_row(grid: &gtk::Grid, row: &mut i32, key: &str, widget: &impl IsA<gtk::Widget>) -> KeyRow {
    let key = key_label(key);
    grid.attach(&key, 0, *row, 1, 1);
    grid.attach(widget, 1, *row, 1, 1);
    *row += 1;
    KeyRow { key, widget: widget.clone().upcast() }
}

/// Makes `list` hold `names`, touching it only if they differ.
fn show_names(list: &gtk::StringList, names: &[String]) {
    let current: Vec<String> = (0..list.n_items()).filter_map(|i| list.string(i).map(Into::into)).collect();
    if current != names {
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        list.splice(0, list.n_items(), &refs);
    }
}

/// Reports a paint section's changes, unless the panel is only showing.
#[derive(Clone)]
struct PaintReport {
    sender: ComponentSender<Properties>,
    quiet: Rc<Cell<bool>>,
}

impl PaintReport {
    fn ask(&self, ask: PaintAsk) {
        if !self.quiet.get() {
            self.sender.input(PropertiesMsg::Paint(ask));
        }
    }

    fn picks(&self, drop: &gtk::DropDown, ask: impl Fn(usize) -> Option<PaintAsk> + 'static) {
        let report = self.clone();
        drop.connect_selected_notify(move |d| {
            if d.selected() != gtk::INVALID_LIST_POSITION
                && let Some(ask) = ask(d.selected() as usize)
            {
                report.ask(ask);
            }
        });
    }

    fn numbers(&self, spin: &gtk::SpinButton, ask: impl Fn(f64) -> PaintAsk + 'static) {
        let report = self.clone();
        spin.connect_value_changed(move |w| report.ask(ask(w.value())));
    }
}

fn paint_widgets(grid: &gtk::Grid, row: &mut i32, part: Part, report: &PaintReport) -> PaintWidgets {
    let names = PaintKind::ALL.map(PaintKind::name);
    let kind = gtk::DropDown::from_strings(&names);
    kind.set_hexpand(true);
    report.picks(&kind, move |i| PaintKind::ALL.get(i).map(|&k| PaintAsk::Edit(PaintEdit::Kind(part, k))));
    let color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
    let r = report.clone();
    color.connect_rgba_notify(move |b| r.ask(PaintAsk::Color(part, from_rgba(b.rgba()))));
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    bar.append(&kind);
    bar.append(&color);
    let title = match part {
        Part::Fill => "Fill",
        Part::Stroke => "Stroke",
    };
    let main = attach_row(grid, row, title, &bar);

    let stop_names = gtk::StringList::new(&[]);
    let stop = gtk::DropDown::new(Some(stop_names.clone()), None::<gtk::Expression>);
    stop.set_hexpand(true);
    stop.set_tooltip_text(Some("The gradient's stop whose colour and offset are edited"));
    report.picks(&stop, move |i| Some(PaintAsk::Stop(part, i)));
    let button = |icon: &str, tip: &str, ask: fn(Part) -> PaintAsk| {
        let b = gtk::Button::from_icon_name(icon);
        b.set_tooltip_text(Some(tip));
        b.add_css_class("flat");
        let r = report.clone();
        b.connect_clicked(move |_| r.ask(ask(part)));
        b
    };
    let remove = button("list-remove-symbolic", "Remove this stop", PaintAsk::RemoveStop);
    let add = button("list-add-symbolic", "Add a stop halfway to the next", PaintAsk::AddStop);
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    bar.append(&stop);
    bar.append(&remove);
    bar.append(&add);
    let stop_row = attach_row(grid, row, "Stop", &bar);
    let offset = spin(0.0, 1.0, 0.01, OFFSET_DIGITS);
    offset.set_tooltip_text(Some("Where the stop is along the gradient, from 0 to 1"));
    report.numbers(&offset, move |v| PaintAsk::Offset(part, v));
    let offset_row = attach_row(grid, row, "Offset", &offset);
    let ends = End::ALL
        .into_iter()
        .map(|end| {
            let min = if end == End::Radius { 0.1 } else { -1e5 };
            let spin = spin(min, 1e5, 1.0, END_DIGITS);
            report.numbers(&spin, move |v| PaintAsk::Edit(PaintEdit::End(part, end, v)));
            (end, attach_row(grid, row, end.label(), &spin), spin)
        })
        .collect();
    PaintWidgets {
        part,
        row: main,
        kind,
        color,
        stop_row,
        stop_names,
        stop,
        add,
        remove,
        offset_row,
        offset,
        ends,
    }
}

impl PaintWidgets {
    fn show(&self, path: Option<&PathView>, stop: usize, editable: bool) {
        self.row.set_visible(path.is_some());
        let paint = path.and_then(|p| p.paint(self.part));
        let stops = paint.map_or(&[][..], paint::stops);
        let kind = PaintKind::of(paint);
        self.kind.set_selected(PaintKind::ALL.iter().position(|&k| k == kind).unwrap_or(0) as u32);
        let color = paint.and_then(|p| paint::color(p, stop));
        self.color.set_visible(color.is_some());
        if let Some(color) = color {
            show_color(&self.color, color);
        }
        self.stop_row.set_visible(!stops.is_empty());
        self.offset_row.set_visible(!stops.is_empty());
        if let Some(shown) = stops.get(stop) {
            let names: Vec<String> = (1..=stops.len()).map(|i| format!("{i} of {}", stops.len())).collect();
            show_names(&self.stop_names, &names);
            self.stop.set_selected(stop as u32);
            // The field's range is where the stop can go, so what's typed
            // past a neighbour shows where it stopped.
            let (lo, hi) = paint::offset_range(stops, stop);
            self.offset.set_range(lo as f64, hi as f64);
            self.offset.set_value(shown.offset as f64);
        }
        self.add.set_sensitive(editable && paint::can_add(stops));
        self.remove.set_sensitive(editable && paint::can_remove(stops));
        for (end, row, spin) in &self.ends {
            let value = paint.and_then(|p| end.get(p));
            row.set_visible(value.is_some());
            row.widget.set_sensitive(editable);
            if let Some(v) = value {
                show_number(spin, v as f64);
            }
        }
        self.kind.set_sensitive(editable);
        self.color.set_sensitive(editable);
        self.offset.set_sensitive(editable);
    }
}

/// Builds the paint section into `grid` from `row` on.
fn paint_section(grid: &gtk::Grid, row: &mut i32, report: &PaintReport) -> PaintSection {
    let path_names = gtk::StringList::new(&[]);
    let path = gtk::DropDown::new(Some(path_names.clone()), None::<gtk::Expression>);
    path.set_hexpand(true);
    path.set_tooltip_text(Some("The path whose fill and stroke are edited"));
    report.picks(&path, |i| Some(PaintAsk::Path(i)));
    let path_row = attach_row(grid, row, "Path", &path);
    let fill = paint_widgets(grid, row, Part::Fill, report);
    let stroke = paint_widgets(grid, row, Part::Stroke, report);
    let width = spin(0.0, 1000.0, 0.5, STROKE_DIGITS);
    report.numbers(&width, |v| PaintAsk::Edit(PaintEdit::Width(v)));
    let width_row = attach_row(grid, row, "Width", &width);
    let cap = gtk::DropDown::from_strings(&CAPS.map(|c| format!("{c:?}")).each_ref().map(String::as_str));
    cap.set_tooltip_text(Some("How the ends of an open line look"));
    report.picks(&cap, |i| CAPS.get(i).map(|&c| PaintAsk::Edit(PaintEdit::Cap(c))));
    let cap_row = attach_row(grid, row, "Cap", &cap);
    let join = gtk::DropDown::from_strings(&JOINS.map(|j| format!("{j:?}")).each_ref().map(String::as_str));
    join.set_tooltip_text(Some("How corners look"));
    report.picks(&join, |i| JOINS.get(i).map(|&j| PaintAsk::Edit(PaintEdit::Join(j))));
    let join_row = attach_row(grid, row, "Join", &join);
    let miter = spin(1.0, 100.0, 0.5, STROKE_DIGITS);
    miter.set_tooltip_text(Some("How many times the width a corner's point may reach before it's cut off"));
    report.numbers(&miter, |v| PaintAsk::Edit(PaintEdit::MiterLimit(v)));
    let miter_row = attach_row(grid, row, "Miter limit", &miter);
    PaintSection {
        path_row,
        path_names,
        path,
        fill,
        stroke,
        width_row,
        width,
        cap_row,
        cap,
        join_row,
        join,
        miter_row,
        miter,
    }
}

impl PaintSection {
    /// Shows `slot` (hiding the section with none), with what `chosen`
    /// (already clamped) names in the fields.
    fn show(&self, slot: Option<&PaintSlot>, chosen: ChosenPaint, editable: bool) {
        self.path_row.set_visible(slot.is_some_and(|s| s.paths.len() > 1));
        if let Some(slot) = slot {
            let names: Vec<String> = slot.paths.iter().map(|p| p.label.clone()).collect();
            show_names(&self.path_names, &names);
            self.path.set_selected(chosen.path as u32);
        }
        let path = slot.and_then(|s| s.paths.get(chosen.path));
        self.fill.show(path, chosen.fill_stop, editable);
        self.stroke.show(path, chosen.stroke_stop, editable);
        let stroke = path.and_then(|p| p.stroke.as_ref());
        for row in [&self.width_row, &self.cap_row, &self.join_row, &self.miter_row] {
            row.set_visible(stroke.is_some());
            row.widget.set_sensitive(editable);
        }
        let Some(stroke) = stroke else { return };
        show_number(&self.width, stroke.width as f64);
        self.cap.set_selected(CAPS.iter().position(|&c| c == stroke.cap).unwrap_or(0) as u32);
        self.join.set_selected(JOINS.iter().position(|&j| j == stroke.join).unwrap_or(0) as u32);
        self.miter_row.set_visible(stroke.join == LineJoin::Miter);
        show_number(&self.miter, stroke.miter_limit as f64);
    }
}

pub(crate) fn key_label(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.set_xalign(1.0);
    label.add_css_class("dim-label");
    label
}

fn grid() -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.set_row_spacing(6);
    grid.set_column_spacing(10);
    grid.set_margin_start(8);
    grid.set_margin_end(8);
    grid.set_margin_top(4);
    grid.set_margin_bottom(8);
    grid
}

pub(crate) fn spin(min: f64, max: f64, step: f64, digits: u32) -> gtk::SpinButton {
    let spin = gtk::SpinButton::with_range(min, max, step);
    spin.set_digits(digits);
    spin.set_hexpand(true);
    // Enter goes to the text inside; the spin button's own `activate` isn't
    // emitted for it.
    if let Some(text) = spin.delegate().and_downcast::<gtk::Text>() {
        text.connect_activate(leave_field);
    }
    wheel_needs_focus(&spin);
    spin
}

/// Gives the stage the focus: a field left commits what was typed, and
/// plain keys are shortcuts again. In a menu that takes the focus, the menu
/// gets it instead: it's still open.
fn leave_field(field: &impl IsA<gtk::Widget>) {
    let menu = field.ancestor(gtk::Popover::static_type()).filter(|menu| menu.is_focusable());
    if menu.is_some_and(|menu| menu.grab_focus()) {
        return;
    }
    let _ = field.activate_action(crate::app::FOCUS_STAGE, None);
}

/// Has `entry` call `commit` when it's left, which Enter does too. Only
/// then: committing on Enter as well would send the edit twice, before the
/// stage has answered the first.
pub(crate) fn commit_on_leave(entry: &gtk::Entry, commit: impl Fn() + 'static) {
    entry.connect_activate(leave_field);
    let focus = gtk::EventControllerFocus::new();
    focus.connect_leave(move |_| commit());
    entry.add_controller(focus);
}

/// Turns off the spin button's own wheel handling unless it has the focus,
/// so scrolling the panel with the pointer over a field scrolls the panel.
fn wheel_needs_focus(spin: &gtk::SpinButton) {
    let wheels: Vec<gtk::EventControllerScroll> =
        spin.observe_controllers().iter::<glib::Object>().filter_map(|c| c.ok()?.downcast().ok()).collect();
    let set = move |on: bool| {
        let phase = if on { gtk::PropagationPhase::Bubble } else { gtk::PropagationPhase::None };
        wheels.iter().for_each(|w| w.set_propagation_phase(phase));
    };
    set(false);
    let focus = gtk::EventControllerFocus::new();
    focus.connect_contains_focus_notify(move |f| set(f.contains_focus()));
    spin.add_controller(focus);
}

/// Escape leaves a text field or spin button, as Enter does. Not in the
/// capture phase: an input method composing text gets the key first.
pub(crate) fn escape_leaves_fields() -> gtk::EventControllerKey {
    let keys = gtk::EventControllerKey::new();
    keys.connect_key_pressed(|c, key, _, _| {
        let typing =
            c.widget().and_then(|w| w.root()).and_then(|r| r.focus()).filter(|focus| focus.is::<gtk::Text>());
        match typing {
            Some(text) if key == gdk::Key::Escape => {
                leave_field(&text);
                glib::Propagation::Stop
            }
            _ => glib::Propagation::Proceed,
        }
    });
    keys
}

/// A switch. Pressing one doesn't take the focus, so a number being typed in
/// another field would be shown over when the switch's edit comes back.
pub(crate) fn switch() -> gtk::Switch {
    let switch = gtk::Switch::new();
    on_press(&switch, commit_typing);
    switch
}

/// Shows `on`. A click takes effect only once the switch has slid across, and
/// setting it, even to what it is, would stop it on the way.
pub(crate) fn show_switch(switch: &gtk::Switch, on: bool) {
    if switch.is_active() != on {
        switch.set_active(on);
    }
}

/// Calls `f` when `widget`, or anything in it, is pressed, before it hears of
/// the press itself.
pub(crate) fn on_press<W: IsA<gtk::Widget>>(widget: &W, f: impl Fn(&gtk::Widget) + 'static) {
    let press = gtk::GestureClick::new();
    press.set_propagation_phase(gtk::PropagationPhase::Capture);
    press.connect_pressed(move |g, _, _, _| {
        if let Some(widget) = g.widget() {
            f(&widget);
        }
    });
    widget.add_controller(press);
}

/// Commits a number or name being typed before what `widget` is pressed for:
/// it was typed for the playhead and the node as they were.
pub(crate) fn commit_typing(widget: &impl IsA<gtk::Widget>) {
    if widget.root().and_then(|r| r.focus()).is_some_and(|focus| focus.is::<gtk::Text>()) {
        leave_field(widget);
    }
}

/// An entry the panel shows a value in, and what that was last, and whose.
pub(crate) struct ShownEntry {
    entry: gtk::Entry,
    shown: RefCell<(String, String)>,
}

impl From<gtk::Entry> for ShownEntry {
    fn from(entry: gtk::Entry) -> Self {
        Self { entry, shown: RefCell::default() }
    }
}

impl std::ops::Deref for ShownEntry {
    type Target = gtk::Entry;

    fn deref(&self) -> &gtk::Entry {
        &self.entry
    }
}

impl ShownEntry {
    /// Shows `value`, which belongs to `of` (a node's ID, say), unless
    /// something else is being typed for it: the panel can be shown again
    /// before the stage has what was typed before a save, or for another
    /// reason.
    pub(crate) fn show(&self, of: impl std::fmt::Display, value: &str) {
        let (text, of) = (self.entry.text(), of.to_string());
        let focus = self.entry.root().and_then(|root| root.focus());
        let typing = focus.is_some_and(|focus| focus.is_ancestor(&self.entry))
            && matches!(&*self.shown.borrow(), (whose, shown) if *whose == of && text != *shown);
        if text == value || !typing {
            self.shown.replace((of, value.to_owned()));
        }
        if text != value && !typing {
            self.entry.set_text(value);
        }
    }
}

/// A field that was left only to commit it: what was typed there, and where
/// its cursor was.
pub(crate) struct LeftField {
    text: gtk::Text,
    typed: glib::GString,
    selected: Option<(i32, i32)>,
    cursor: i32,
}

impl LeftField {
    /// Goes on typing there, if it's still shown: a row's name isn't, once
    /// it's committed.
    pub(crate) fn resume(&self) {
        if !self.text.is_mapped() {
            return;
        }
        // Its panel shows the old value again until the stage has the new one,
        // and showing that then would lose the cursor.
        if self.text.text() != self.typed {
            self.text.set_text(&self.typed);
        }
        self.text.grab_focus_without_selecting();
        match self.selected {
            Some((from, to)) => self.text.select_region(from, to),
            None => self.text.set_position(self.cursor),
        }
    }
}

/// Commits the field being typed in, wherever in `window` it is, by leaving
/// it.
pub(crate) fn commit_focused(window: &impl IsA<gtk::Root>) -> Option<LeftField> {
    let text = window.as_ref().focus()?.downcast::<gtk::Text>().ok()?;
    let (typed, selected, cursor) = (text.text(), text.selection_bounds(), text.position());
    leave_field(&text);
    Some(LeftField { text, typed, selected, cursor })
}

/// Decimals a colour's strength shows.
const STRENGTH_DIGITS: u32 = 2;

/// A colour transform's field: Multiply or Add.
fn color_field(p: Property, sender: &ComponentSender<Properties>, quiet: &Rc<Cell<bool>>) -> Field {
    let color = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::builder().with_alpha(false).build()));
    color.set_tooltip_text(Some(if p == Property::ColorAdd {
        "Added to the art's colours"
    } else {
        "Multiplies the art's colours: white leaves them as they are"
    }));
    let (s, q) = (sender.clone(), quiet.clone());
    color.connect_rgba_notify(move |b| {
        if !q.get() {
            s.input(PropertiesMsg::ColorEdited(p, ColorPart::Color(from_rgba(b.rgba()))));
        }
    });
    let strength = spin(1.0, 100.0, 0.05, STRENGTH_DIGITS);
    strength.set_tooltip_text(Some("Strength: over 1 is brighter than a colour can be"));
    let (s, q) = (sender.clone(), quiet.clone());
    strength.connect_value_changed(move |w| {
        if !q.get() {
            s.input(PropertiesMsg::ColorEdited(p, ColorPart::Strength(w.value())));
        }
    });
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    row.append(&color);
    row.append(&strength);
    Field::Color { row, color, strength }
}

/// A property's ◆ button.
fn key_button(p: Property, sender: &ComponentSender<Properties>) -> gtk::Button {
    let key = gtk::Button::with_label("◇");
    key.add_css_class("flat");
    key.add_css_class("backstage-key");
    key.set_valign(gtk::Align::Center);
    // Enter still plays after a click.
    key.set_focus_on_click(false);
    let s = sender.clone();
    key.connect_clicked(move |b| {
        commit_typing(b);
        s.input(PropertiesMsg::KeyClicked(p));
    });
    let (s, b) = (sender.clone(), key.clone());
    context_menu::on_right_click(&key, move |x, y| {
        commit_typing(&b);
        s.input(PropertiesMsg::KeyMenu(p, context_menu::in_window(&b, x, y)));
    });
    key
}

/// What `p`'s ◆ says it's for.
fn key_tooltip(p: Property, view: &NodeView) -> String {
    let Some(anim) = &view.animation else {
        return "Nothing to key: this composition has no animation".to_owned();
    };
    let press = match view.values.key(p) {
        KeyMark::None => return format!("Key it here in “{anim}”"),
        KeyMark::Elsewhere => "press to add a key here",
        KeyMark::Here => "press to remove the key here",
    };
    let rest = value_text(p, view.rest(p));
    format!("Keyed in “{anim}”: {press}.\nRest value, when no animation keys it: {rest}")
}

/// A value as the fields show it.
fn value_text(p: Property, value: Value) -> String {
    match value {
        Value::Number(v) => {
            let digits = number_spec(p).map_or(2, |s| s.digits) as usize;
            format!("{v:.digits$}")
        }
        Value::Bool(on) => if on { "on" } else { "off" }.to_owned(),
        Value::Blend(b) => format!("{b:?}"),
        Value::Index(i) => i.to_string(),
        Value::Rgba(v) => {
            let (color, strength) = split_color(v);
            let [r, g, b, _] = color.to_rgba8();
            format!("#{r:02x}{g:02x}{b:02x} × {strength:.2}")
        }
        Value::Time(t) => format!("{} s", decimals(t.as_secs_f64(), 3)),
    }
}

/// Shows those of a node's properties that `which` picks, and their keys.
fn show_fields(rows: &BTreeMap<Property, FieldRow>, view: &NodeView, which: impl Fn(Property) -> bool) {
    for (&p, row) in rows.iter().filter(|(p, _)| which(**p)) {
        let shown = view.fields.contains(&p);
        row.label.set_visible(shown);
        let widget = row.field.widget();
        widget.set_visible(shown);
        widget.set_sensitive(!view.locked);
        row.key.set_visible(shown);
        if !shown {
            continue;
        }
        row.key.set_sensitive(!view.locked && view.animation.is_some());
        let mark = view.values.key(p);
        row.key.set_label(if mark == KeyMark::Here { "◆" } else { "◇" });
        // Always there to press, but only a keyed property's stands out.
        row.key.set_opacity(if mark == KeyMark::None { 0.35 } else { 1.0 });
        row.key.set_tooltip_text(Some(&key_tooltip(p, view)));
        match (&row.field, view.values.get(p)) {
            (Field::Number(spin), value) => {
                if p == Property::Drawing {
                    spin.set_range(0.0, view.drawings.saturating_sub(1) as f64);
                }
                let v = match value {
                    Value::Number(v) => v as f64,
                    Value::Index(i) => i as f64,
                    Value::Time(t) => t.as_secs_f64(),
                    _ => 0.0,
                };
                show_number(spin, v);
            }
            (Field::Switch(switch), Value::Bool(on)) => show_switch(switch, on),
            (Field::Blend(drop), Value::Blend(b)) => drop.set_selected(blend_index(b) as u32),
            (Field::Color { color, strength, .. }, Value::Rgba(v)) => {
                let (shown, by) = split_color(v);
                show_color(color, shown);
                show_number(strength, by as f64);
                strength.set_sensitive(v[..3].iter().any(|&c| c > 0.0));
            }
            _ => {}
        }
    }
}

impl Properties {
    /// What the paint fields show for `node`: what was chosen for it,
    /// within what it has, else its first path and stops.
    fn chosen_paint(&self, node: NodeId, slot: &PaintSlot) -> ChosenPaint {
        let (chosen_for, chosen) = self.chosen_paint;
        if chosen_for == Some(node) { chosen.within(slot) } else { ChosenPaint::default() }
    }

    /// The relief layer the fields show for `node`: the one chosen for it,
    /// within the layers it has, else the first.
    fn chosen_layer(&self, node: NodeId, slot: &ReliefSlot) -> usize {
        match self.relief_layer {
            (Some(n), i) if n == node => i.min(slot.layers.len().saturating_sub(1)),
            _ => 0,
        }
    }
}

/// The node being shown, if any.
fn shown_node(model: &PropertiesModel) -> Option<&NodeView> {
    match model {
        PropertiesModel::Node(view) => Some(view),
        _ => None,
    }
}

/// The material shown on the material page.
fn inspected_material(model: &PropertiesModel) -> Option<&MaterialView> {
    match model {
        PropertiesModel::Material(view) => Some(view),
        _ => None,
    }
}

/// The shown node's material.
fn node_material(model: &PropertiesModel) -> Option<&MaterialView> {
    shown_node(model)?.material.as_ref()?.shared.as_ref()
}

fn sync_flow_chips(
    flow: &gtk::FlowBox,
    buttons: &RefCell<Vec<(String, gtk::ToggleButton)>>,
    used_tags: &[String],
    active_tags: &[String],
    sensitive: bool,
    quiet: &Rc<Cell<bool>>,
    sender: &ComponentSender<Properties>,
) {
    flow.set_visible(!used_tags.is_empty());
    let mut current = buttons.borrow_mut();
    let same_tags =
        current.len() == used_tags.len() && current.iter().zip(used_tags).all(|((a, _), b)| a == b);
    if !same_tags {
        flow.remove_all();
        current.clear();
        for tag in used_tags {
            let chip = gtk::ToggleButton::with_label(tag);
            chip.set_focus_on_click(false);
            chip.add_css_class("backstage-tag-chip");
            let (s, q, t) = (sender.clone(), quiet.clone(), tag.clone());
            on_press(&chip, commit_typing);
            chip.connect_toggled(move |_| {
                if !q.get() {
                    s.input(PropertiesMsg::TagToggled(t.clone()));
                }
            });
            flow.append(&chip);
            if let Some(child) = chip.parent().and_downcast::<gtk::FlowBoxChild>() {
                child.set_focusable(false);
            }
            current.push((tag.clone(), chip));
        }
    }
    for (tag, chip) in current.iter() {
        chip.set_active(active_tags.iter().any(|active| active == tag));
        chip.set_sensitive(sensitive);
    }
}

impl SimpleComponent for Properties {
    type Init = ();
    type Input = PropertiesMsg;
    type Output = PropertiesOutput;
    type Root = gtk::Box;
    type Widgets = PropertiesWidgets;

    fn init_root() -> Self::Root {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
        root.add_css_class("backstage-panel");
        root
    }

    fn init(_: (), root: Self::Root, sender: ComponentSender<Self>) -> ComponentParts<Self> {
        let model = Properties {
            model: Rc::new(RefCell::new(PropertiesModel::default())),
            relief_layer: (None, 0),
            chosen_paint: Default::default(),
            quiet: Rc::default(),
            values_only: None,
            edit_words: Cell::new(false),
        };

        let heading = gtk::Label::new(Some("Properties"));
        heading.set_xalign(0.0);
        heading.add_css_class("backstage-panel-title");
        root.append(&heading);

        // Node page.
        let node_grid = grid();
        let name = gtk::Entry::new();
        name.set_hexpand(true);
        let (s, entry) = (sender.clone(), name.clone());
        commit_on_leave(&name, move || s.input(PropertiesMsg::Renamed(entry.text().to_string())));
        let kind = gtk::Label::new(None);
        kind.set_xalign(0.0);
        node_grid.attach(&key_label("Name"), 0, 0, 1, 1);
        node_grid.attach(&name, 1, 0, 1, 1);
        node_grid.attach(&key_label("Kind"), 0, 1, 1, 1);
        node_grid.attach(&kind, 1, 1, 1, 1);

        let tags_entry = gtk::Entry::new();
        tags_entry.set_hexpand(true);
        tags_entry.set_placeholder_text(Some("comma-separated tags"));
        tags_entry.set_tooltip_text(Some("Semantic tags for cx.has_tag / cx.tags, separated by commas"));
        let (s, entry) = (sender.clone(), tags_entry.clone());
        commit_on_leave(&tags_entry, move || s.input(PropertiesMsg::TagsEdited(entry.text().to_string())));
        let tag_chips = gtk::FlowBox::new();
        tag_chips.set_selection_mode(gtk::SelectionMode::None);
        tag_chips.set_homogeneous(false);
        tag_chips.set_row_spacing(4);
        tag_chips.set_column_spacing(4);
        tag_chips.set_max_children_per_line(8);
        tag_chips.set_min_children_per_line(1);
        tag_chips.set_visible(false);
        let tags_box = gtk::Box::new(gtk::Orientation::Vertical, 4);
        tags_box.append(&tags_entry);
        tags_box.append(&tag_chips);
        let tags_label = key_label("Tags");
        tags_label.set_valign(gtk::Align::Start);
        tags_label.set_margin_top(6);
        node_grid.attach(&tags_label, 0, 2, 1, 1);
        node_grid.attach(&tags_box, 1, 2, 1, 1);

        let (s, quiet) = (sender.clone(), model.quiet.clone());
        let text = text_section(&node_grid, 3, move |field| {
            if !quiet.get() {
                s.input(PropertiesMsg::TextEdited(field));
            }
        });
        let plays = play_section(&node_grid, 3 + text::ROWS, &sender, &model.quiet);
        let mut rows = BTreeMap::new();
        for (i, p) in FIELDS.into_iter().enumerate() {
            let field = match p {
                Property::Visible => {
                    let switch = switch();
                    switch.set_halign(gtk::Align::Start);
                    let (s, q) = (sender.clone(), model.quiet.clone());
                    switch.connect_active_notify(move |w| {
                        if !q.get() {
                            s.input(PropertiesMsg::Edited(Property::Visible, Value::Bool(w.is_active())));
                        }
                    });
                    Field::Switch(switch)
                }
                Property::Blend => {
                    let names: Vec<String> = BLEND_MODES.iter().map(|b| format!("{b:?}")).collect();
                    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
                    let drop = gtk::DropDown::from_strings(&refs);
                    let (s, q) = (sender.clone(), model.quiet.clone());
                    drop.connect_selected_notify(move |d| {
                        if !q.get()
                            && let Some(&b) = BLEND_MODES.get(d.selected() as usize)
                        {
                            s.input(PropertiesMsg::Edited(Property::Blend, Value::Blend(b)));
                        }
                    });
                    Field::Blend(drop)
                }
                Property::ColorMultiply | Property::ColorAdd => color_field(p, &sender, &model.quiet),
                _ => {
                    let spec = number_spec(p).expect("every other field is a number");
                    let spin = spin(spec.min, spec.max, spec.step, spec.digits);
                    // Only what the user changes: a value being shown, handled
                    // once another node is, would be written into that one.
                    let (s, q) = (sender.clone(), model.quiet.clone());
                    spin.connect_value_changed(move |w| {
                        if q.get() {
                            return;
                        }
                        let value = match p {
                            Property::Drawing => Value::Index(w.value().round().max(0.0) as u32),
                            // Exactly what it shows, in milliseconds.
                            Property::TimeOffset => {
                                Value::Time(Time::from_ratio((w.value() * 1000.0).round() as i64, 1000))
                            }
                            _ => Value::Number(w.value() as f32),
                        };
                        s.input(PropertiesMsg::Edited(p, value));
                    });
                    Field::Number(spin)
                }
            };
            let label = key_label(label_of(p));
            let key = key_button(p, &sender);
            let focus = gtk::EventControllerFocus::new();
            let s = sender.clone();
            focus.connect_enter(move |_| s.input(PropertiesMsg::Focused(p)));
            field.widget().add_controller(focus);
            // It may have the focus already, and a switch doesn't take it.
            let s = sender.clone();
            on_press(field.widget(), move |_| s.input(PropertiesMsg::Focused(p)));
            let row = i as i32 + 3 + PLAY_ROWS + text::ROWS;
            node_grid.attach(&label, 0, row, 1, 1);
            node_grid.attach(field.widget(), 1, row, 1, 1);
            node_grid.attach(&key, 2, row, 1, 1);
            rows.insert(p, FieldRow { label, field, key });
        }

        // The node's material: a dropdown of the palette, then its fields.
        let row = FIELDS.len() as i32 + 3 + PLAY_ROWS + text::ROWS;
        let material_choices = gtk::StringList::new(&[]);
        let material = gtk::DropDown::new(Some(material_choices.clone()), None::<gtk::Expression>);
        material.set_hexpand(true);
        material.set_tooltip_text(Some("How the art answers light, from the project's materials"));
        let (s, quiet) = (sender.clone(), model.quiet.clone());
        material.connect_selected_notify(move |d| {
            if !quiet.get() && d.selected() != gtk::INVALID_LIST_POSITION {
                s.input(PropertiesMsg::MaterialPicked(d.selected()));
            }
        });
        let material_key = key_label("Material");
        node_grid.attach(&material_key, 0, row, 1, 1);
        node_grid.attach(&material, 1, row, 1, 1);
        let material_row = KeyRow { key: material_key, widget: material.clone().upcast() };
        let mut next = row + 1;
        let shared =
            material_fields(&node_grid, &mut next, &model.model, &sender, &model.quiet, node_material);
        // The shared material's name is edited here, beside the picker's.
        shared.name_row.key.set_label("Name");
        let report = PaintReport { sender: sender.clone(), quiet: model.quiet.clone() };
        let paint = paint_section(&node_grid, &mut next, &report);
        let relief = relief_section(&node_grid, &mut next, &sender, &model.quiet);
        let light = light_section(&node_grid, next, &sender, &model.quiet);

        // Material page.
        let material_grid = grid();
        let inspected =
            material_fields(&material_grid, &mut 0, &model.model, &sender, &model.quiet, inspected_material);

        let s = sender.clone();
        let sound =
            SoundPage::new(grid(), grid(), &model.quiet, move |ask| s.input(PropertiesMsg::Sound(ask)));
        let s = sender.clone();
        let instrument = InstrumentPage::new(grid(), grid(), &model.quiet, move |field| {
            s.input(PropertiesMsg::Instrument(field))
        });
        let s = sender.clone();
        let scene =
            ScenePage::new(grid(), &model.quiet, move |edit| s.input(PropertiesMsg::SceneEdited(edit)));
        let s = sender.clone();
        let action = ActionPage::new(grid(), move |edit| s.input(PropertiesMsg::ActionEdited(edit)));
        let s = sender.clone();
        let clock =
            ClockPage::new(grid(), &model.quiet, move |field| s.input(PropertiesMsg::ClockEdited(field)));

        // Document page.
        let doc_grid = grid();
        let doc_name = gtk::Label::new(None);
        doc_name.set_xalign(0.0);
        let width = spin(1.0, 8192.0, 1.0, 0);
        let height = spin(1.0, 8192.0, 1.0, 0);
        let background = gtk::ColorDialogButton::new(Some(gtk::ColorDialog::new()));
        background.set_halign(gtk::Align::Start);
        let pixel_art = switch();
        pixel_art.set_halign(gtk::Align::Start);
        let grid_spacing = spin(1.0, 200.0, 1.0, 0);
        let grid_snap = switch();
        grid_snap.set_halign(gtk::Align::Start);
        grid_snap.set_tooltip_text(Some(&format!(
            "Snap to grid, and show it ({})",
            crate::app::primary_shortcut(false, "'")
        )));
        // Publish settings: the entries commit on Enter or leaving them.
        let commit_entry = |entry: &gtk::Entry, msg: fn(String) -> PropertiesMsg| {
            entry.set_hexpand(true);
            let (s, e) = (sender.clone(), entry.clone());
            commit_on_leave(entry, move || s.input(msg(e.text().to_string())));
        };
        let publish_title = gtk::Entry::new();
        publish_title.set_tooltip_text(Some("The game window's title"));
        commit_entry(&publish_title, |t| PropertiesMsg::PublishEdited { title: Some(t), output: None });
        let movie_file = gtk::Entry::new();
        movie_file.set_tooltip_text(Some(
            "Where File → Publish (Shift+F12) writes the game (a .bs2m movie, or for a project with code a folder named after it), relative to the folder holding the project",
        ));
        commit_entry(&movie_file, |o| PropertiesMsg::PublishEdited { title: None, output: Some(o) });
        for (row, (key, widget)) in [
            ("Document", doc_name.upcast_ref::<gtk::Widget>()),
            ("Stage width", width.upcast_ref()),
            ("Stage height", height.upcast_ref()),
            ("Background", background.upcast_ref()),
            ("Pixel art", pixel_art.upcast_ref()),
            ("Grid", grid_spacing.upcast_ref()),
            ("Snap to grid", grid_snap.upcast_ref()),
            ("Game title", publish_title.upcast_ref()),
            ("Game file", movie_file.upcast_ref()),
        ]
        .into_iter()
        .enumerate()
        {
            doc_grid.attach(&key_label(key), 0, row as i32, 1, 1);
            doc_grid.attach(widget, 1, row as i32, 1, 1);
        }
        let lighting = lighting_section(&doc_grid, 9, &model.model, &sender, &model.quiet);
        // Each settings widget reports its own value, and nothing while the
        // view shows the settings.
        let setting = {
            let (s, quiet) = (sender.clone(), model.quiet.clone());
            move |field: SettingsField| {
                if !quiet.get() {
                    s.input(PropertiesMsg::SettingsEdited(field));
                }
            }
        };
        let f = setting.clone();
        width.connect_value_changed(move |w| f(SettingsField::StageWidth(w.value().round() as u32)));
        let f = setting.clone();
        height.connect_value_changed(move |w| f(SettingsField::StageHeight(w.value().round() as u32)));
        let f = setting.clone();
        background.connect_rgba_notify(move |b| f(SettingsField::Background(from_rgba(b.rgba()))));
        pixel_art.connect_active_notify(move |w| setting(SettingsField::PixelArt(w.is_active())));

        // The grid's two fields are editor prefs, not settings: each reports
        // only its own field, and never while the view shows the prefs (a
        // fractional spacing shown in a whole-number field mustn't round).
        let prefs_now = {
            let (model, quiet) = (model.model.clone(), model.quiet.clone());
            move || match &*model.borrow() {
                PropertiesModel::Document(doc) if !quiet.get() => Some(doc.prefs.clone()),
                _ => None,
            }
        };
        let (s, now) = (sender.clone(), prefs_now.clone());
        grid_spacing.connect_value_changed(move |w| {
            if let Some(prefs) = now()
                && moved(prefs.spatial_grid, w.value(), 0)
            {
                s.input(PropertiesMsg::GridEdited(GridEdit::Spacing(w.value().round() as f32)));
            }
        });
        let (s, now) = (sender.clone(), prefs_now);
        grid_snap.connect_active_notify(move |w| {
            if now().is_some_and(|prefs| prefs.spatial_snap != w.is_active()) {
                s.input(PropertiesMsg::GridEdited(GridEdit::Snap(w.is_active())));
            }
        });

        let stack = gtk::Stack::new();
        // Each page as tall as itself: a short page under a long one's
        // scroll position would otherwise show as blank.
        stack.set_vhomogeneous(false);
        stack.add_named(&doc_grid, Some("document"));
        stack.add_named(&node_grid, Some("node"));
        stack.add_named(&material_grid, Some("material"));
        stack.add_named(&sound.page, Some("sound"));
        stack.add_named(&instrument.page, Some("instrument"));
        stack.add_named(&scene.grid, Some("scene"));
        stack.add_named(&action.grid, Some("action"));
        stack.add_named(&clock.grid, Some("clock"));
        let scroller = gtk::ScrolledWindow::new();
        scroller.set_hscrollbar_policy(gtk::PolicyType::Never);
        scroller.set_vexpand(true);
        scroller.set_child(Some(&stack));
        root.append(&sound.hear);
        root.append(&scroller);
        root.add_controller(escape_leaves_fields());

        let widgets = PropertiesWidgets {
            stack,
            heading,
            name: name.into(),
            kind,
            tags: tags_entry.into(),
            tag_chips,
            tag_chip_buttons: RefCell::default(),
            rows,
            doc_name,
            width,
            height,
            background,
            pixel_art,
            grid_spacing,
            grid_snap,
            publish_title: publish_title.into(),
            movie_file: movie_file.into(),
            lighting,
            material_row,
            plays,
            material_choices,
            material,
            shared,
            paint,
            relief,
            text,
            light,
            inspected,
            sound,
            instrument,
            scene,
            action,
            clock,
        };
        ComponentParts { model, widgets }
    }

    fn update(&mut self, msg: PropertiesMsg, sender: ComponentSender<Self>) {
        self.values_only = None;
        let model = self.model.borrow();
        match msg {
            PropertiesMsg::SetModel(new) => {
                drop(model);
                *self.model.borrow_mut() = *new;
            }
            PropertiesMsg::SetValues(node, values) => {
                drop(model);
                self.values_only = Some(BTreeSet::new());
                if let PropertiesModel::Node(view) = &mut *self.model.borrow_mut()
                    && view.id == node
                {
                    self.values_only = Some(values.moved_from(&view.values));
                    view.values = values;
                }
            }
            PropertiesMsg::ColorEdited(property, part) => {
                let Some(view) = shown_node(&model) else { return };
                let Value::Rgba(old) = view.values.props.get(property) else { return };
                let new = match part {
                    ColorPart::Color(color) => with_color(old, color),
                    ColorPart::Strength(s) if moved(split_color(old).1, s, STRENGTH_DIGITS) => {
                        with_strength(old, s as f32)
                    }
                    ColorPart::Strength(_) => old,
                };
                if new != old {
                    let (node, value, at) = (view.id, Value::Rgba(new), view.values.at);
                    if view.values.keyed.contains_key(&property) {
                        let _ = sender.output(PropertiesOutput::Hold(at));
                    }
                    let _ = sender.output(PropertiesOutput::EditValue { node, property, value, at });
                }
            }
            PropertiesMsg::Focused(property) => {
                if let Some(view) = shown_node(&model)
                    && view.values.keyed.contains_key(&property)
                {
                    let _ = sender.output(PropertiesOutput::Hold(view.values.at));
                }
            }
            PropertiesMsg::KeyClicked(property) => {
                let Some(view) = shown_node(&model) else { return };
                let (node, at) = (view.id, view.values.at);
                // What the button showed when it was pressed, so an edit
                // that keys the property first can't turn it round.
                let on = view.values.key(property) != KeyMark::Here;
                let _ = sender.output(PropertiesOutput::Hold(at));
                let _ = sender.output(PropertiesOutput::SetKeyed { node, property, on, at });
            }
            PropertiesMsg::KeyMenu(property, place) => {
                let Some(view) = shown_node(&model) else { return };
                if view.values.keyed.contains_key(&property) {
                    let (node, at) = (view.id, view.values.at);
                    let _ = sender.output(PropertiesOutput::Hold(at));
                    let _ = sender.output(PropertiesOutput::KeyMenu { node, property, at, place });
                }
            }
            PropertiesMsg::Edited(property, value) => {
                let Some(view) = shown_node(&model) else { return };
                // Spin buttons round to what they show; only a visible change
                // counts, so focusing a field never edits it.
                let changed = match (view.values.get(property), value, number_spec(property)) {
                    (Value::Time(old), Value::Time(new), _) => {
                        value_text(property, Value::Time(old)) != value_text(property, Value::Time(new))
                    }
                    (Value::Number(old), Value::Number(new), Some(spec)) => {
                        moved(old, new as f64, spec.digits)
                    }
                    (old, new, _) => old != new,
                };
                if changed {
                    let (node, at) = (view.id, view.values.at);
                    if view.values.keyed.contains_key(&property) {
                        let _ = sender.output(PropertiesOutput::Hold(at));
                    }
                    let _ = sender.output(PropertiesOutput::EditValue { node, property, value, at });
                }
            }
            PropertiesMsg::Renamed(name) => {
                let Some(view) = shown_node(&model) else { return };
                if name.trim() != view.name && !name.trim().is_empty() {
                    let _ = sender.output(PropertiesOutput::Rename { node: view.id, name });
                }
            }
            PropertiesMsg::TagsEdited(raw) => {
                let Some(view) = shown_node(&model) else { return };
                if view.locked {
                    return;
                }
                let next = edit::normalize_tags(&raw);
                let current = edit::normalize_tags(&view.tags);
                if next != current {
                    let _ = sender.output(PropertiesOutput::SetTags { node: view.id, tags: next });
                }
            }
            PropertiesMsg::TagToggled(tag) => {
                let Some(view) = shown_node(&model) else { return };
                if view.locked {
                    return;
                }
                if !tag.trim().is_empty() {
                    let _ = sender.output(PropertiesOutput::ToggleTag { node: view.id, tag });
                }
            }
            PropertiesMsg::SettingsEdited(field) => {
                if matches!(&*model, PropertiesModel::Document(_)) {
                    let _ = sender.output(PropertiesOutput::EditSettings(field));
                }
            }
            PropertiesMsg::GridEdited(edit) => {
                if matches!(&*model, PropertiesModel::Document(_)) {
                    let _ = sender.output(PropertiesOutput::EditGrid(edit));
                }
            }
            PropertiesMsg::PublishEdited { title, output } => {
                if matches!(&*model, PropertiesModel::Document(_)) {
                    let _ = sender.output(PropertiesOutput::EditPublish { title, output });
                }
            }
            PropertiesMsg::LightingEdited(field) => {
                if let PropertiesModel::Document(doc) = &*model {
                    let owner = doc.lighting.owner.clone();
                    let _ = sender.output(PropertiesOutput::EditLighting { owner, field });
                }
            }
            PropertiesMsg::MaterialPicked(index) => {
                let Some(view) = shown_node(&model) else { return };
                let Some(slot) = &view.material else { return };
                if view.locked || slot.choice() == Some(index) {
                    return;
                }
                let node = view.id;
                let out = match slot.chosen(index) {
                    Some(MaterialChoice::Use(material)) => {
                        PropertiesOutput::AssignMaterial { node, material }
                    }
                    Some(MaterialChoice::New) => PropertiesOutput::NewMaterialFor { node },
                    None => return,
                };
                let _ = sender.output(out);
            }
            PropertiesMsg::MaterialEdited(id, field) => {
                let shown = inspected_material(&model).or_else(|| node_material(&model));
                if shown.is_some_and(|v| v.id == id) {
                    let _ = sender.output(PropertiesOutput::EditMaterial { id, field });
                }
            }
            PropertiesMsg::Paint(ask) => {
                let Some(view) = shown_node(&model) else { return };
                let Some(slot) = &view.paint else { return };
                let chosen = self.chosen_paint(view.id, slot);
                let stops = |part| slot.paths[chosen.path].paint(part).map_or(&[][..], paint::stops);
                // The fields follow the stop an edit adds, or the one before
                // the one it removes.
                let (edit, then) = match ask {
                    PaintAsk::Path(path) if path == chosen.path => return,
                    PaintAsk::Path(path) => (None, ChosenPaint { path, ..Default::default() }),
                    PaintAsk::Stop(part, stop) => (None, chosen.with_stop(part, stop)),
                    PaintAsk::Color(part, color) => {
                        (Some(PaintEdit::Color(part, chosen.stop(part), color)), chosen)
                    }
                    PaintAsk::Offset(part, offset) => {
                        (Some(PaintEdit::Offset(part, chosen.stop(part), offset)), chosen)
                    }
                    PaintAsk::AddStop(part) => {
                        let stop = chosen.stop(part);
                        let added = paint::added_at(stops(part), stop);
                        (Some(PaintEdit::AddStop(part, stop)), chosen.with_stop(part, added))
                    }
                    PaintAsk::RemoveStop(part) => {
                        let stop = chosen.stop(part);
                        let before = chosen.with_stop(part, stop.saturating_sub(1));
                        (Some(PaintEdit::RemoveStop(part, stop)), before)
                    }
                    PaintAsk::Edit(edit) => (Some(edit), chosen),
                };
                let (node, locked) = (view.id, view.locked);
                drop(model);
                if edit.is_some() && locked {
                    return;
                }
                self.chosen_paint = (Some(node), then);
                if let Some(edit) = edit {
                    let _ = sender.output(PropertiesOutput::EditPaint { node, path: chosen.path, edit });
                }
            }
            PropertiesMsg::ReliefLayer(index) => {
                let node = shown_node(&model).map(|v| v.id);
                drop(model);
                self.relief_layer = (node, index as usize);
            }
            PropertiesMsg::Relief(ask) => {
                let Some(view) = shown_node(&model) else { return };
                let Some(slot) = &view.relief else { return };
                if view.locked {
                    return;
                }
                let index = self.chosen_layer(view.id, slot);
                let layer = slot.layers.get(index);
                let (edit, then) = match ask {
                    ReliefAsk::Add(path, kind) => (ReliefEdit::Add { path, kind }, slot.layers.len()),
                    ReliefAsk::Set(measure, value) => {
                        let Some(&(_, old)) =
                            layer.and_then(|l| l.measures.iter().find(|(m, _)| *m == measure))
                        else {
                            return;
                        };
                        // Only a visible change: focusing a field never edits it.
                        if !moved(old, value, RELIEF_DIGITS) {
                            return;
                        }
                        (ReliefEdit::Set { index, measure, value: value as f32 }, index)
                    }
                    ReliefAsk::Kind(i) => {
                        let Some(&kind) = ReliefKind::OUTLINED.get(i as usize) else { return };
                        if layer.is_none_or(|l| l.kind == kind) {
                            return;
                        }
                        (ReliefEdit::Kind { index, kind }, index)
                    }
                    ReliefAsk::Move { earlier } => {
                        let to = if earlier { index.checked_sub(1) } else { Some(index + 1) };
                        let Some(to) = to.filter(|&t| t < slot.layers.len() && layer.is_some()) else {
                            return;
                        };
                        (ReliefEdit::Move { index, earlier }, to)
                    }
                    ReliefAsk::Remove => {
                        if layer.is_none() {
                            return;
                        }
                        (ReliefEdit::Remove { index }, index.saturating_sub(1))
                    }
                };
                let node = view.id;
                drop(model);
                // The fields follow the layer the edit made or moved.
                self.relief_layer = (Some(node), then);
                let _ = sender.output(PropertiesOutput::EditRelief { node, edit });
            }
            PropertiesMsg::EditWords => self.edit_words.set(true),
            PropertiesMsg::TextEdited(field) => {
                if let Some(view) = shown_node(&model)
                    && !view.locked
                    && view.text.is_some()
                {
                    let _ = sender.output(PropertiesOutput::EditText { node: view.id, field });
                }
            }
            PropertiesMsg::LightEdited(field) => {
                if let Some(view) = shown_node(&model)
                    && !view.locked
                    && view.light.is_some()
                {
                    let _ = sender.output(PropertiesOutput::EditLight { node: view.id, field });
                }
            }
            PropertiesMsg::AnimationPicked(i) => {
                if let Some(view) = shown_node(&model)
                    && let Some(edit) = view.plays.as_ref().and_then(|slot| slot.chosen(i))
                {
                    let _ = sender.output(PropertiesOutput::EditPlay { node: view.id, edit });
                }
            }
            PropertiesMsg::InStep(on) => {
                if let Some(view) = shown_node(&model) {
                    let edit = PlayEdit::InStep(on);
                    let _ = sender.output(PropertiesOutput::EditPlay { node: view.id, edit });
                }
            }
            PropertiesMsg::ClockPicked(i) => {
                if let Some(view) = shown_node(&model)
                    && let Some(edit) = view.plays.as_ref().and_then(|slot| slot.chosen_clock(i))
                {
                    let _ = sender.output(PropertiesOutput::EditPlay { node: view.id, edit });
                }
            }
            PropertiesMsg::Sound(ask) => {
                let asked = ask.clone();
                if let PropertiesModel::Sound(view) = &*model {
                    let id = view.id;
                    let _ = sender.output(match ask {
                        SoundAsk::Edit(field) => PropertiesOutput::EditSound { id, field },
                        SoundAsk::Listen(on) => PropertiesOutput::Listen(on.then_some(Heard::Sound(id))),
                        SoundAsk::Open => PropertiesOutput::OpenSong(id),
                    });
                }
                if let (PropertiesModel::Instrument(view), SoundAsk::Listen(on)) = (&*model, asked) {
                    let instrument = view.row.instrument as u32;
                    let note = Heard::Note { song: view.song, instrument, note: view.instrument.root };
                    let _ = sender.output(PropertiesOutput::Listen(on.then_some(note)));
                }
            }
            PropertiesMsg::Instrument(field) => {
                if let PropertiesModel::Instrument(view) = &*model {
                    let edit = SongEdit::Instrument(view.row, field);
                    let _ = sender.output(PropertiesOutput::EditSong(view.song, edit));
                }
            }
            PropertiesMsg::SceneEdited(edit) => {
                if let PropertiesModel::Scene(view) = &*model {
                    let _ = sender.output(PropertiesOutput::EditScene { id: view.id, edit });
                }
            }
            PropertiesMsg::ActionEdited(edit) => {
                if let PropertiesModel::Action(view) = &*model {
                    let _ = sender.output(PropertiesOutput::EditAction { name: view.name.clone(), edit });
                }
            }
            PropertiesMsg::ClockEdited(field) => {
                if let PropertiesModel::Clock(view) = &*model {
                    let _ = sender.output(PropertiesOutput::EditClock { id: view.id, field });
                }
            }
            PropertiesMsg::OwnLighting(own) => {
                if let PropertiesModel::Document(doc) = &*model
                    && let Some((scene, _)) = doc.lighting.scene
                    && own != matches!(doc.lighting.owner, LightingOwner::Scene(_))
                {
                    let _ = sender.output(PropertiesOutput::OwnLighting { scene, own });
                }
            }
        }
    }

    fn update_view(&self, w: &mut Self::Widgets, sender: ComponentSender<Self>) {
        if let Some(changed) = &self.values_only {
            if let Some(view) = shown_node(&self.model.borrow()) {
                self.quiet.set(true);
                show_fields(&w.rows, view, |p| changed.contains(&p));
                self.quiet.set(false);
            }
            return;
        }
        // Setting a widget to the model's value fires its change signal;
        // `update` sees no change and sends nothing.
        let model = self.model.borrow().clone();
        self.quiet.set(true);
        w.sound.hear.set_visible(matches!(model, PropertiesModel::Sound(_) | PropertiesModel::Instrument(_)));
        match &model {
            PropertiesModel::Document(DocumentView { name, settings, prefs, publish, lighting }) => {
                w.stack.set_visible_child_name("document");
                w.heading.set_label("Properties · Document");
                w.doc_name.set_label(name);
                show_number(&w.width, settings.stage_width as f64);
                show_number(&w.height, settings.stage_height as f64);
                show_color(&w.background, settings.background);
                show_switch(&w.pixel_art, settings.pixel_art);
                show_number(&w.grid_spacing, prefs.spatial_grid as f64);
                show_switch(&w.grid_snap, prefs.spatial_snap);
                let (title, placeholders) = (&publish.title, publish_placeholders(name));
                w.publish_title.show("", title);
                w.publish_title.set_placeholder_text(Some(&placeholders.0));
                let output =
                    publish.output.as_ref().map(|o| o.to_string_lossy().into_owned()).unwrap_or_default();
                w.movie_file.show("", &output);
                w.movie_file.set_placeholder_text(Some(&placeholders.1));
                w.lighting.show(lighting);
            }
            PropertiesModel::Node(view) => {
                w.stack.set_visible_child_name("node");
                w.heading.set_label(&format!("Properties · {}", view.name));
                w.name.show(view.id, &view.name);
                w.kind.set_label(&if view.locked {
                    format!("{} · Locked", view.kind)
                } else {
                    view.kind.clone()
                });
                w.tags.show(view.id, &view.tags);
                w.tags.set_sensitive(!view.locked);
                let active_tags = edit::normalize_tags(&view.tags);
                sync_flow_chips(
                    &w.tag_chips,
                    &w.tag_chip_buttons,
                    &view.used_tags,
                    &active_tags,
                    !view.locked,
                    &self.quiet,
                    &sender,
                );
                w.plays.show(view.plays.as_ref(), !view.locked);
                show_fields(&w.rows, view, |_| true);
                let slot = view.material.as_ref();
                w.material_row.set_visible(slot.is_some());
                w.material.set_sensitive(!view.locked);
                if let Some(slot) = slot {
                    let choices = slot.choices();
                    show_choices(&w.material_choices, &choices);
                    w.material.set_selected(slot.choice().unwrap_or(gtk::INVALID_LIST_POSITION));
                }
                w.shared.show(slot.and_then(|s| s.shared.as_ref()), !view.locked);
                let paint = view.paint.as_ref();
                let chosen = paint.map_or_else(ChosenPaint::default, |p| self.chosen_paint(view.id, p));
                w.paint.show(paint, chosen, !view.locked);
                let relief = view.relief.as_ref();
                let chosen = relief.map_or(0, |r| self.chosen_layer(view.id, r));
                w.relief.show(relief, chosen, !view.locked);
                w.text.show(view.id, view.text.as_ref(), !view.locked);
                w.light.show(view.light.as_ref(), !view.locked);
            }
            PropertiesModel::Material(view) => {
                w.stack.set_visible_child_name("material");
                w.heading.set_label(&format!("Properties · {} (material)", view.material.name));
                w.inspected.show(Some(view), true);
            }
            PropertiesModel::Instrument(view) => {
                w.stack.set_visible_child_name("instrument");
                w.heading.set_label(&format!("Properties · {} (instrument)", view.instrument.name));
                w.sound.show_open(false);
                w.instrument.show(view);
            }
            PropertiesModel::Sound(view) => {
                w.stack.set_visible_child_name("sound");
                let what = if view.is_song() { "song" } else { "sound" };
                w.heading.set_label(&format!("Properties · {} ({what})", view.sound.name));
                w.sound.show(view);
            }
            PropertiesModel::Scene(view) => {
                w.stack.set_visible_child_name("scene");
                w.heading.set_label(&format!("Properties · {} (scene)", view.name));
                w.scene.show(view);
            }
            PropertiesModel::Action(view) => {
                w.stack.set_visible_child_name("action");
                w.heading.set_label(&format!("Properties · {} (action)", view.name));
                w.action.show(view);
            }
            PropertiesModel::Clock(view) => {
                w.stack.set_visible_child_name("clock");
                w.heading.set_label(&format!("Properties · {} (clock)", view.clock.name));
                w.clock.show(view);
            }
        }
        self.quiet.set(false);
        if self.edit_words.take()
            && let PropertiesModel::Node(view) = &model
            && view.text.is_some()
        {
            w.text.edit_words();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backstage_core::Bloom;
    use backstage_core::sample::{self, ids::*};

    /// The composition's default animation, at its start.
    const START: At = At { anim: None, clock: Time::ZERO };

    fn playhead(anim: AnimId, tenths: i64) -> At {
        At { anim: Some(anim), clock: Time::from_ratio(tenths, 10) }
    }

    fn node(model: PropertiesModel) -> NodeView {
        match model {
            PropertiesModel::Node(view) => *view,
            other => panic!("expected a node, got {other:?}"),
        }
    }

    /// The lit sample's lamp, inside the ball.
    fn lamp(project: &Project) -> NodeView {
        let prefs = EditorPrefs::default();
        node(PropertiesModel::build(project, "lit", &prefs, BALL, Some(LIT_LAMP), START, None))
    }

    #[test]
    fn a_light_shows_its_fields_and_only_lights_do() {
        let project = sample::lit();
        let view = lamp(&project);
        assert_eq!(view.kind, "Light");
        let slot = view.light.unwrap();
        assert_eq!(slot.light, Light::new(Color::rgb8(0xff, 0xb0, 0x60), 3.0, 150.0, 50.0));
        assert!(slot.lit);
        assert_eq!(view.material, None);
        assert_eq!(view.relief, None);
        let prefs = EditorPrefs::default();
        let body = node(PropertiesModel::build(&project, "lit", &prefs, BALL, Some(BALL_BODY), START, None));
        assert_eq!(body.light, None, "a shape");

        let mut unlit = project.clone();
        unlit.settings.lighting = None;
        assert!(!lamp(&unlit).light.unwrap().lit, "the note says lights need lighting");
    }

    #[test]
    fn a_light_field_changes_only_itself_and_only_when_it_shows_a_change() {
        let light = Light::new(Color::WHITE, 1.0, 33.333, 12.25);
        let radius = light_with(light, LightField::Radius(40.0)).unwrap();
        assert_eq!(radius, Light { radius: 40.0, ..light }, "the others keep their exact values");
        assert_eq!(light_with(light, LightField::Radius(33.3)), None, "what the field shows of 33.333");
        assert_eq!(
            light_with(light, LightField::Height(12.2)),
            None,
            "12.25 shows as 12.2, as printf rounds"
        );
        assert_eq!(light_with(light, LightField::Intensity(1.0)), None);
        assert_eq!(light_with(light, LightField::Intensity(2.5)), Some(Light { intensity: 2.5, ..light }));
        let red = Color::rgb8(0xff, 0, 0);
        assert_eq!(light_with(light, LightField::Color(red)), Some(Light { color: red, ..light }));
        assert_eq!(light_with(light, LightField::Color(Color::WHITE)), None);
    }

    #[test]
    fn light_edits_set_the_nodes_light_and_undo_exactly() {
        let project = sample::lit();
        let old = lamp(&project).light.unwrap().light;
        let intensity = |v| LightField::Intensity(v);
        assert_eq!(light_edit(&project, BALL, LIT_LAMP, intensity(old.intensity as f64)), None, "no change");
        assert_eq!(light_edit(&project, BALL, BALL_BODY, intensity(5.0)), None, "not a light");
        let brighter = Light { intensity: 5.0, ..old };
        let Some(Entry::Do(command)) = light_edit(&project, BALL, LIT_LAMP, intensity(5.0)) else { panic!() };
        let mut edited = project.clone();
        let undo = command.apply(&mut edited).unwrap();
        assert_eq!(lamp(&edited).light.unwrap().light, brighter);
        undo.apply(&mut edited).unwrap();
        assert_eq!(edited, project);
    }

    #[test]
    fn edits_made_before_the_panel_shows_the_last_one_all_count() {
        // The panel's fields ask in turn; each is set on what the one before
        // left, whatever the panel shows.
        let mut p = sample::lit();
        let before = p.clone();
        for field in [LightField::Intensity(5.0), LightField::Radius(77.0)] {
            p = apply(&p, light_edit(&p, BALL, LIT_LAMP, field));
        }
        for field in [MaterialField::Refraction(9.0), MaterialField::Gloss(3.0)] {
            p = apply(&p, material_edit(&p, GLASS, field));
        }
        for field in [LightingField::Exposure(0.5), LightingField::Ambient(Color::WHITE)] {
            p = apply(&p, lighting_edit(&p, &LightingOwner::Project, field));
        }
        for field in [SettingsField::StageWidth(640), SettingsField::PixelArt(true)] {
            p = apply(&p, settings_edit(&p, field));
        }
        let light = lamp(&p).light.unwrap().light;
        assert_eq!((light.intensity, light.radius), (5.0, 77.0));
        let glass = &p.materials[&GLASS];
        assert_eq!((glass.glass.unwrap().refraction, glass.gloss), (9.0, 3.0));
        let lighting = Lighting { exposure: 0.5, ambient: Color::WHITE, ..before.settings.lighting.unwrap() };
        assert_eq!(
            p.settings,
            ProjectSettings {
                stage_width: 640,
                pixel_art: true,
                lighting: Some(lighting),
                ..before.settings
            }
        );
        // Back to what the panel still shows is an edit too.
        let old = before.materials[&GLASS].gloss as f64;
        assert!(material_edit(&p, GLASS, MaterialField::Gloss(old)).is_some());
    }

    #[test]
    fn chosen_paint_stays_within_the_paths_and_stops_there_are() {
        let stop = backstage_core::GradientStop { offset: 0.0, color: Color::WHITE };
        let gradient = backstage_core::Paint::RadialGradient {
            center: backstage_core::Vec2::ZERO,
            radius: 1.0,
            stops: vec![stop; 3],
        };
        let path = |fill| PathView { label: String::new(), fill, stroke: None };
        let solid = backstage_core::Paint::Solid(Color::WHITE);
        let slot = PaintSlot { paths: vec![path(Some(solid)), path(Some(gradient))] };
        let far = ChosenPaint { path: 9, fill_stop: 9, stroke_stop: 9 };
        assert_eq!(far.within(&slot), ChosenPaint { path: 1, fill_stop: 2, stroke_stop: 0 });
        assert_eq!(ChosenPaint { path: 0, ..far }.within(&slot), ChosenPaint::default(), "a solid has none");
        assert_eq!(far.with_stop(Part::Fill, 1).stop(Part::Fill), 1);
    }

    #[test]
    fn an_instance_shows_what_it_plays_and_when() {
        let project = sample::bounce();
        let prefs = EditorPrefs::default();
        let view =
            |p: &Project, id| node(PropertiesModel::build(p, "b", &prefs, STAGE, Some(id), START, None));
        let synced = view(&project, SYNCED_BALL);
        let slot = synced.plays.as_ref().unwrap();
        assert_eq!(slot.choices(), ["bounce", "squash"], "in step it names one");
        let picked = slot.choices()[slot.choice().unwrap() as usize].clone();
        assert_eq!(project.compositions[&BALL].animations[&slot.animation.unwrap()].name, picked);
        assert_eq!(slot.chosen(1), Some(PlayEdit::Animation(Some(BALL_SQUASH))));
        assert!(synced.fields.contains(&Property::TimeOffset));
        let offset = Value::Time(slot.offset.unwrap());
        assert_eq!(
            (synced.values.get(Property::TimeOffset), synced.rest(Property::TimeOffset)),
            (offset, offset)
        );

        let free = view(&project, FREE_BALL);
        assert!(!free.fields.contains(&Property::TimeOffset));
        let slot = free.plays.unwrap();
        assert_eq!(slot.choices(), ["Default (bounce)", "bounce", "squash"]);
        assert_eq!(slot.chosen(0), Some(PlayEdit::Animation(None)));
        assert!(slot.can_sync());
        assert_eq!(view(&project, GROUND).plays, None);

        // With nothing to play, there's nothing to keep in step.
        let mut still = project.clone();
        let ball = still.compositions.get_mut(&BALL).unwrap();
        ball.default_animation = None;
        let slot = PlaySlot { animation: None, ..view(&still, FREE_BALL).plays.unwrap() };
        assert_eq!((slot.choices()[0].as_str(), slot.can_sync()), ("Default (none)", false));
    }

    #[test]
    fn an_instance_offers_the_projects_clocks() {
        let mut project = sample::bounce();
        let [slow, play] = [1, 2].map(ClockId::from_raw);
        project.clocks.insert(slow, backstage_core::ClockDef::new("slow"));
        project.clocks.insert(play, backstage_core::ClockDef::new("play"));
        let prefs = EditorPrefs::default();
        let slot = |p: &Project| {
            let model = PropertiesModel::build(p, "b", &prefs, STAGE, Some(FREE_BALL), START, None);
            node(model).plays.unwrap()
        };
        assert_eq!(slot(&project).clock_choices(), ["Its parent's", "play", "slow"]);
        assert_eq!(slot(&project).clock_choice(), 0);
        let edit = slot(&project).chosen_clock(2).unwrap();
        assert_eq!(edit, PlayEdit::Clock(Some(slow)));
        edit::play_edit(&project, STAGE, FREE_BALL, edit).unwrap().apply(&mut project).unwrap();
        assert_eq!(slot(&project).clock_choice(), 2);
        assert_eq!(slot(&project).chosen_clock(0), Some(PlayEdit::Clock(None)));
        assert_eq!(slot(&project).chosen_clock(3), None);
    }

    #[test]
    fn scenes_actions_and_clocks_have_pages() {
        let mut project = sample::bounce();
        let play = ClockId::from_raw(1);
        project.clocks.insert(play, backstage_core::ClockDef::new("play"));
        project.actions.insert("launch".into(), vec![]);
        let prefs = EditorPrefs::default();
        let page = |item: Item| {
            PropertiesModel::build(&project, "b", &prefs, STAGE, Some(FREE_BALL), START, Some(&item))
        };
        assert!(
            matches!(page(Item::Action("launch".into())), PropertiesModel::Action(v) if v.name == "launch")
        );
        let start = project.director.start;
        assert!(matches!(page(Item::Scene(start)), PropertiesModel::Scene(v) if v.id == start));
        assert!(matches!(page(Item::Clock(play)), PropertiesModel::Clock(v) if v.id == play));
        assert!(matches!(page(Item::Action("gone".into())), PropertiesModel::Node(_)));
    }

    #[test]
    fn publish_edits_trim_default_and_skip_no_ops() {
        let mut project = sample::bounce();
        let set = |title: &str, output: Option<&str>| {
            Some(Entry::Do(Command::SetPublishSettings(PublishSettings {
                title: title.into(),
                output: output.map(Into::into),
            })))
        };
        assert_eq!(publish_edit(&project, Some(""), None), None, "the default already");
        assert_eq!(publish_edit(&project, Some("   "), Some(" ")), None, "blank means the default");
        assert_eq!(publish_edit(&project, None, None), None);
        assert_eq!(publish_edit(&project, Some(" Bounce! "), None), set("Bounce!", None));
        assert_eq!(publish_edit(&project, None, Some(" out/b.bs2m ")), set("", Some("out/b.bs2m")));

        project.publish = PublishSettings { title: "Bounce!".into(), output: Some("out/b.bs2m".into()) };
        assert_eq!(publish_edit(&project, Some("Bounce!"), None), None);
        assert_eq!(publish_edit(&project, None, Some("out/b.bs2m")), None);
        assert_eq!(publish_edit(&project, None, Some("")), set("Bounce!", None), "back to the default file");
        assert_eq!(publish_edit(&project, Some(""), None), set("", Some("out/b.bs2m")), "keeps the file");
    }

    #[test]
    fn publish_placeholders_are_the_defaults() {
        assert_eq!(publish_placeholders("bounce"), ("bounce".to_owned(), "bounce.bs2m".to_owned()));
    }

    #[test]
    fn nothing_selected_shows_the_document() {
        let project = sample::bounce();
        assert_eq!(
            PropertiesModel::build(
                &project,
                "bounce",
                &EditorPrefs::default(),
                STAGE,
                None,
                playhead(STAGE_MAIN, 0),
                None
            ),
            PropertiesModel::Document(DocumentView {
                name: "bounce".into(),
                settings: project.settings,
                prefs: EditorPrefs::default(),
                publish: project.publish.clone(),
                lighting: LightingView::build(&project, STAGE),
            })
        );
        let gone = backstage_core::NodeId::from_raw(1);
        assert!(matches!(
            PropertiesModel::build(
                &project,
                "bounce",
                &EditorPrefs::default(),
                STAGE,
                Some(gone),
                START,
                None
            ),
            PropertiesModel::Document(_)
        ));
    }

    #[test]
    fn a_node_shows_its_rest_values_and_what_the_animation_keys() {
        let project = sample::bounce();
        let ground = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(GROUND),
            playhead(STAGE_MAIN, 0),
            None,
        ));
        assert_eq!((ground.name.as_str(), ground.kind.as_str()), ("ground", "Shape"));
        assert_eq!(ground.values.props, project.compositions[&STAGE].nodes[&GROUND].rest);
        assert!(!ground.fields.contains(&Property::Drawing), "not a flipbook");
        assert_eq!(ground.fields.len(), FIELDS.len() - 2);
        assert!(ground.values.keyed.is_empty());

        let synced = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(SYNCED_BALL),
            playhead(STAGE_MAIN, 0),
            None,
        ));
        assert_eq!(synced.values.keyed.keys().collect::<Vec<_>>(), [&Property::X]);
        assert_eq!(synced.animation.as_deref(), Some("main"));
        assert_eq!(synced.kind, "Instance of Ball");
        let mut still = project.clone();
        still.compositions.get_mut(&STAGE).unwrap().animations.clear();
        let unanimated = node(PropertiesModel::build(
            &still,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(SYNCED_BALL),
            START,
            None,
        ));
        assert!(unanimated.values.keyed.is_empty());
        assert_eq!(unanimated.animation, None);

        let eye = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            BLINKER,
            Some(BLINKER_EYE),
            START,
            None,
        ));
        assert_eq!(eye.kind, "Flipbook");
        assert!(eye.fields.contains(&Property::Drawing));
        assert!(eye.drawings > 1);
    }

    #[test]
    fn a_locked_node_or_a_child_of_one_is_locked() {
        let mut project = sample::bounce();
        let open = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(GROUND),
            START,
            None,
        ));
        assert!(!open.locked);
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        stage.nodes.get_mut(&STAGE_ROOT).unwrap().editor.locked = true;
        let inherited = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(GROUND),
            START,
            None,
        ));
        assert!(inherited.locked, "locked through the root group");
    }

    #[test]
    fn a_keyed_field_shows_its_value_at_the_playhead() {
        let project = sample::bounce();
        let comp = &project.compositions[&STAGE];
        let rest = comp.nodes[&SYNCED_BALL].rest;
        let values = |tenths| Values::build(comp, playhead(STAGE_MAIN, tenths), SYNCED_BALL).unwrap();
        let track = comp.animations[&STAGE_MAIN].track(SYNCED_BALL, Property::X).unwrap();
        let (start, between) = (values(0), values(15));
        assert_eq!(start.props.get(Property::X), track.keys[0].value);
        assert_ne!(between.props.get(Property::X), start.props.get(Property::X));
        for p in FIELDS.into_iter().filter(|&p| p != Property::X) {
            assert_eq!(between.props.get(p), rest.get(p), "{p:?} isn't keyed");
            assert_eq!(between.key(p), KeyMark::None);
        }
        assert_eq!((start.key(Property::X), between.key(Property::X)), (KeyMark::Here, KeyMark::Elsewhere));
    }

    #[test]
    fn the_playhead_moves_only_keyed_fields() {
        let project = sample::bounce();
        let mut still = project.compositions[&STAGE].clone();
        let values = |comp: &Composition, tenths| {
            Values::build(comp, playhead(STAGE_MAIN, tenths), SYNCED_BALL).unwrap()
        };
        let (start, later) = (values(&still, 0), values(&still, 15));
        assert_eq!(later.moved_from(&start), BTreeSet::from([Property::X]), "the rest may be being typed in");
        still.animations.clear();
        assert_eq!(
            values(&still, 0).moved_from(&start),
            BTreeSet::from([Property::X]),
            "its rest value's back"
        );
    }

    #[test]
    fn a_colour_and_its_strength_make_up_the_value() {
        for value in [[1.0; 4], [0.0; 4], [2.4, 1.2, 0.0, 1.0], [0.25, 0.5, 0.5, 0.75]] {
            let (color, strength) = split_color(value);
            assert_eq!(with_color(value, color), value, "showing it changes nothing");
            assert!(strength >= 1.0);
        }
        assert_eq!(split_color([2.4, 1.2, 0.0, 1.0]).1, 2.4);
        let red = Color { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
        assert_eq!(with_color([2.0, 2.0, 2.0, 0.5], red), [2.0, 0.0, 0.0, 0.5], "as bright; alpha stays");
        assert_eq!(with_strength([2.0, 1.0, 0.0, 1.0], 3.0), [3.0, 1.5, 0.0, 1.0], "it shows what's typed");
        assert_eq!(with_strength([0.5, 0.25, 0.0, 1.0], 1.5), [0.75, 0.375, 0.0, 1.0], "a dim one, no jump");
        assert_eq!(with_strength([0.0, 0.0, 0.0, 1.0], 2.0), [0.0, 0.0, 0.0, 1.0], "black stays");
    }

    #[test]
    fn renames_skip_empty_and_unchanged_names() {
        let project = sample::bounce();
        assert_eq!(rename(&project, STAGE, GROUND, "ground"), None);
        assert_eq!(rename(&project, STAGE, GROUND, "   "), None);
        let Some(Entry::Do(cmd)) = rename(&project, STAGE, GROUND, " floor ") else { panic!() };
        let mut edited = project.clone();
        cmd.apply(&mut edited).unwrap();
        assert_eq!(edited.compositions[&STAGE].nodes[&GROUND].name, "floor");
    }

    #[test]
    fn grid_edits_change_only_their_field() {
        // The timeline hid its keys and changed the time grid since
        // Properties last showed the prefs: a grid edit keeps both.
        let now = EditorPrefs {
            hide_keys: true,
            time_grid: backstage_core::TimeGrid::new(24),
            ..Default::default()
        };
        let spaced = grid_edit(&now, GridEdit::Spacing(25.0)).unwrap();
        assert_eq!(spaced, EditorPrefs { spatial_grid: 25.0, ..now.clone() });
        let snapped = grid_edit(&now, GridEdit::Snap(true)).unwrap();
        assert_eq!(snapped, EditorPrefs { spatial_snap: true, ..now.clone() });
        assert_eq!(grid_edit(&now, GridEdit::Spacing(now.spatial_grid)), None, "unchanged");
        assert_eq!(grid_edit(&now, GridEdit::Snap(now.spatial_snap)), None, "unchanged");
    }

    #[test]
    fn settings_edits_apply_and_skip_no_ops() {
        let project = sample::bounce();
        let width = SettingsField::StageWidth;
        assert_eq!(settings_edit(&project, width(project.settings.stage_width)), None);
        let background = Color::rgb8(10, 20, 30);
        let wide = apply(&project, settings_edit(&project, width(640)));
        let edited = apply(&wide, settings_edit(&wide, SettingsField::Background(background)));
        assert_eq!(edited.settings, ProjectSettings { background, stage_width: 640, ..project.settings });
    }

    #[test]
    fn a_field_moves_only_when_what_it_shows_changes() {
        // 11.25 shows as 11.2 (rounded half to even, as GTK's printf does);
        // leaving the field sets it to 11.2, which isn't an edit.
        assert!(!moved(11.25, 11.2, 1));
        assert!(!moved(0.35, 0.3, 1), "0.35 is a little under, so it shows 0.3");
        assert!(!moved(14.0, 14.0, 1));
        assert!(moved(11.25, 11.3, 1));
        assert!(moved(14.0, 14.1, 1));
        assert!(!moved(48.4, 48.0, 0), "whole numbers");
        // A little under zero shows as -0.0, which the field reads back as 0.
        assert!(!moved(-0.04, 0.0, 1));
        assert!(moved(-0.06, 0.0, 1));
        let offset = |flicks| value_text(Property::TimeOffset, Value::Time(Time::from_flicks(flicks)));
        assert_eq!(offset(-100_000), offset(0));
        assert_eq!(offset(-705_600), "-0.001 s");
        assert!(moved(48.6, 48.0, 0));
    }

    #[test]
    fn every_blend_mode_is_offered_in_order() {
        for (i, mode) in BLEND_MODES.into_iter().enumerate() {
            assert_eq!(blend_index(mode), i, "{mode:?}");
        }
    }

    fn apply(project: &Project, entry: Option<Entry>) -> Project {
        let Some(Entry::Do(cmd)) = entry else { panic!("expected an edit") };
        let mut edited = project.clone();
        cmd.apply(&mut edited).unwrap();
        edited
    }

    #[test]
    fn the_document_edits_the_project_lighting_unless_the_scene_has_its_own() {
        let project = sample::scenes();
        let play = LightingView::build(&project, STAGE);
        assert_eq!(
            play,
            LightingView {
                owner: LightingOwner::Project,
                lighting: None,
                scene: Some((PLAY_SCENE, "Play".into()))
            }
        );
        assert_eq!(LightingView::build(&project, BALL).scene, None, "no scene shows the ball");

        // Turning the project's lighting on.
        let lit = apply(&project, lighting_edit(&project, &play.owner, LightingField::Lit(true)));
        assert_eq!(lit.settings.lighting, Some(default_lighting()));
        assert_eq!(lighting_edit(&lit, &play.owner, LightingField::Lit(true)), None, "unchanged");

        // The Play scene gets its own, a copy of the project's to start.
        let own = apply(&lit, scene_lighting_edit(&lit, PLAY_SCENE, true));
        assert_eq!(own.director.states[&PLAY_SCENE].lighting, Some(default_lighting()));
        assert_eq!(scene_lighting_edit(&own, PLAY_SCENE, true), None, "already its own");
        let view = LightingView::build(&own, STAGE);
        assert_eq!(view.owner, LightingOwner::Scene(PLAY_SCENE));

        // Editing now changes the scene's, not the project's.
        let dim = Lighting { exposure: 0.5, ..default_lighting() };
        let edited = apply(&own, lighting_edit(&own, &view.owner, LightingField::Exposure(0.5)));
        assert_eq!(edited.director.states[&PLAY_SCENE].lighting, Some(dim));
        assert_eq!(edited.settings.lighting, Some(default_lighting()));
        assert_eq!(LightingView::build(&edited, STAGE).lighting, Some(dim));

        // And back to the project's.
        let back = apply(&edited, scene_lighting_edit(&edited, PLAY_SCENE, false));
        assert_eq!(back.director.states[&PLAY_SCENE].lighting, None);
        assert_eq!(LightingView::build(&back, STAGE).owner, LightingOwner::Project);
        assert_eq!(scene_lighting_edit(&project, backstage_core::StateId::from_raw(1), true), None);
    }

    #[test]
    fn a_material_field_changes_only_itself_and_only_when_it_shows_a_change() {
        let old = Material { shininess: 20.4, ..Material::glossy("Chrome", 1.234, 20.4) };
        let with = |field| material_with(&old, field);
        assert_eq!(with(MaterialField::Gloss(1.23)), None, "what the field shows of 1.234");
        assert_eq!(with(MaterialField::Shininess(20.0)), None);
        assert_eq!(with(MaterialField::Emission(2.0)), Some(Material { emission: 2.0, ..old.clone() }));
        assert_eq!(with(MaterialField::Refraction(3.0)), None, "it isn't glass");
        let glass = with(MaterialField::Glass(true)).unwrap();
        assert_eq!(glass, Material { glass: Some(Glass::default()), ..old.clone() });
        let bent = material_with(&glass, MaterialField::Refraction(3.0)).unwrap();
        assert_eq!(bent.glass.unwrap().refraction, 3.0);
        assert_eq!(material_with(&bent, MaterialField::Glass(true)), None, "its refraction stays");
        assert_eq!(material_with(&bent, MaterialField::Glass(false)), Some(old));
    }

    #[test]
    fn a_lighting_field_changes_only_itself_and_only_when_it_shows_a_change() {
        let old = Lighting { exposure: 1.234, bloom: Some(Bloom::default()), ..default_lighting() };
        let with = |field| lighting_with(Some(old), field);
        assert_eq!(with(LightingField::Lit(true)), None, "it keeps what it has");
        assert_eq!(with(LightingField::Lit(false)), Some(None));
        assert_eq!(with(LightingField::Exposure(1.23)), None, "what the field shows of 1.234");
        let bloom = Bloom { radius: 7.0, ..Bloom::default() };
        assert_eq!(with(LightingField::Radius(7.0)), Some(Some(Lighting { bloom: Some(bloom), ..old })));
        assert_eq!(with(LightingField::Bloom(true)), None);
        let flat = with(LightingField::Bloom(false)).unwrap();
        assert_eq!(flat, Some(Lighting { bloom: None, ..old }));
        assert_eq!(lighting_with(flat, LightingField::Radius(7.0)), None, "nothing glows");
        assert_eq!(lighting_with(None, LightingField::Exposure(2.0)), None, "unlit");
    }

    #[test]
    fn a_scene_with_no_project_lighting_starts_from_the_default() {
        let project = sample::scenes();
        let own = apply(&project, scene_lighting_edit(&project, TITLE_SCENE, true));
        assert_eq!(own.director.states[&TITLE_SCENE].lighting, Some(default_lighting()));
        assert_eq!(own.settings.lighting, None, "the project stays unlit");
    }

    #[test]
    fn a_shape_or_text_picks_from_the_palette() {
        let project = sample::lit();
        let ground = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(GROUND),
            START,
            None,
        ));
        let slot = ground.material.expect("a shape has a material slot");
        assert_eq!(slot.pick, MaterialPick::One(GLOSS));
        assert_eq!(slot.choices(), ["None", "glass", "gloss", "glow", "New material…"]);
        assert_eq!(slot.choice(), Some(2));
        assert_eq!(slot.chosen(0), Some(MaterialChoice::Use(None)));
        assert_eq!(slot.chosen(1), Some(MaterialChoice::Use(Some(GLASS))));
        assert_eq!(slot.chosen(4), Some(MaterialChoice::New));
        assert_eq!(slot.chosen(5), None);
        let shared = slot.shared.expect("its material's fields");
        assert_eq!((shared.id, shared.users), (GLOSS, 1));
        assert_eq!(shared.note(), "Used by 1 path or text");

        let ball = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(SYNCED_BALL),
            START,
            None,
        ));
        assert_eq!(ball.material, None, "an instance's material is its art's, inside it");

        // The stripes all glow: one pick, shared with the ball's body.
        let stripes = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(LIT_STRIPES),
            START,
            None,
        ));
        let slot = stripes.material.unwrap();
        assert_eq!(slot.pick, MaterialPick::One(GLOW));
        assert_eq!(slot.shared.unwrap().note(), "Shared by 5 paths and texts: editing changes them all");
    }

    #[test]
    fn paths_that_disagree_are_mixed() {
        let mut project = sample::lit();
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        let NodeKind::Shape(stripes) = &mut stage.nodes.get_mut(&LIT_STRIPES).unwrap().kind else { panic!() };
        stripes.paths[1].material = None;
        let slot = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(LIT_STRIPES),
            START,
            None,
        ))
        .material
        .unwrap();
        assert_eq!((slot.pick, slot.choice(), slot.shared), (MaterialPick::Mixed, None, None));

        // Assigning gives every path the same one.
        let edited = apply(&project, material_assign(&project, STAGE, LIT_STRIPES, Some(GLASS)));
        let slot = node(PropertiesModel::build(
            &edited,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(LIT_STRIPES),
            START,
            None,
        ))
        .material
        .unwrap();
        assert_eq!(slot.pick, MaterialPick::One(GLASS));
        assert_eq!(material_assign(&edited, STAGE, LIT_STRIPES, Some(GLASS)), None, "unchanged");
        assert_eq!(material_assign(&edited, STAGE, SYNCED_BALL, Some(GLASS)), None, "an instance has none");
    }

    #[test]
    fn a_material_picked_in_the_library_shows_over_the_selection() {
        let project = sample::lit();
        let PropertiesModel::Material(view) = PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(GROUND),
            START,
            Some(&Item::Material(GLASS)),
        ) else {
            panic!("expected the material")
        };
        assert_eq!((view.id, view.material.name.as_str(), view.users), (GLASS, "glass", 2));
        let gone = MaterialId::from_raw(1);
        assert!(matches!(
            PropertiesModel::build(
                &project,
                "",
                &EditorPrefs::default(),
                STAGE,
                Some(GROUND),
                START,
                Some(&Item::Material(gone))
            ),
            PropertiesModel::Node(_)
        ));
    }

    #[test]
    fn materials_are_added_edited_and_removed() {
        let project = sample::lit();
        let id = MaterialId::from_raw(0x9100_00ff);
        let added = apply(&project, Some(add_material(&project, id)));
        assert_eq!(added.materials[&id], Material::new("Material"));
        let second = apply(&added, Some(add_material(&added, MaterialId::from_raw(0x9100_00fe))));
        assert!(second.materials.values().any(|m| m.name == "Material 2"), "a free name");

        let glossy = apply(&added, material_edit(&added, id, MaterialField::Gloss(2.0)));
        let edited = apply(&glossy, material_edit(&glossy, id, MaterialField::Name("  Chrome ".into())));
        assert_eq!(edited.materials[&id], Material::glossy("Chrome", 2.0, Material::DEFAULT_SHININESS));
        let unnamed = MaterialField::Name(" ".into());
        assert_eq!(material_edit(&edited, id, unnamed), None, "a blank name keeps the old one");

        let removed = apply(&edited, remove_material(&edited, id).ok());
        assert!(!removed.materials.contains_key(&id));
        assert_eq!(
            remove_material(&project, GLASS),
            Err("“glass” is used by 2 paths and texts: give them another material first".into())
        );
        assert!(remove_material(&project, id).is_err(), "already gone");
    }

    #[test]
    fn a_new_material_for_a_node_is_one_undoable_entry() {
        let project = sample::lit();
        let id = MaterialId::from_raw(0x9100_00ff);
        let Some(Entry::Do(cmd)) = assign_new_material(&project, STAGE, GROUND, id) else { panic!() };
        let mut edited = project.clone();
        let inverse = cmd.apply(&mut edited).unwrap();
        let slot = node(PropertiesModel::build(
            &edited,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(GROUND),
            START,
            None,
        ))
        .material
        .unwrap();
        assert_eq!(slot.pick, MaterialPick::One(id));
        assert_eq!(edited.materials[&id].name, "Material");
        inverse.apply(&mut edited).unwrap();
        assert_eq!(edited, project);
    }

    #[test]
    fn a_shape_with_no_paths_has_no_material() {
        let mut project = sample::lit();
        let stage = project.compositions.get_mut(&STAGE).unwrap();
        let NodeKind::Shape(ground) = &mut stage.nodes.get_mut(&GROUND).unwrap().kind else { panic!() };
        ground.paths.clear();
        project.validate().unwrap();
        let view = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(GROUND),
            START,
            None,
        ));
        assert_eq!(view.material, None, "nothing to paint");
        assert_eq!(material_assign(&project, STAGE, GROUND, Some(GLASS)), None);
        let id = MaterialId::from_raw(0x9100_00ff);
        assert_eq!(assign_new_material(&project, STAGE, GROUND, id), None, "no material made for nothing");
    }

    #[test]
    fn node_view_shows_comma_joined_tags_and_project_used_tags() {
        let mut project = sample::bounce();
        project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap().tags =
            vec!["solid".into(), "floor".into()];
        project.compositions.get_mut(&BALL).unwrap().nodes.get_mut(&BALL_BODY).unwrap().tags =
            vec!["bouncy".into(), "solid".into()];

        let ground = node(PropertiesModel::build(
            &project,
            "",
            &EditorPrefs::default(),
            STAGE,
            Some(GROUND),
            START,
            None,
        ));
        assert_eq!(ground.tags, "solid, floor");
        assert_eq!(ground.used_tags, ["bouncy", "floor", "solid"]);
    }

    #[test]
    fn tag_edits_and_toggles_return_none_when_unchanged_and_command_when_changed() {
        let mut project = sample::bounce();
        project.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&GROUND).unwrap().tags =
            vec!["solid".into(), "floor".into()];

        assert_eq!(tags_edit(&project, STAGE, GROUND, " solid , floor , solid "), None);
        assert_eq!(toggle_tag_edit(&project, STAGE, GROUND, "  "), None);
        assert_eq!(set_tags_edit(&project, STAGE, GROUND, vec!["solid".into(), "floor".into()]), None);

        assert_eq!(
            tags_edit(&project, STAGE, GROUND, " hazard , solid , hazard "),
            Some(Entry::Do(Command::SetNodeTags {
                comp: STAGE,
                node: GROUND,
                tags: vec!["hazard".into(), "solid".into()],
            }))
        );
        assert_eq!(
            toggle_tag_edit(&project, STAGE, GROUND, "solid"),
            Some(Entry::Do(Command::SetNodeTags { comp: STAGE, node: GROUND, tags: vec!["floor".into()] }))
        );
        assert_eq!(
            toggle_tag_edit(&project, STAGE, GROUND, "hazard"),
            Some(Entry::Do(Command::SetNodeTags {
                comp: STAGE,
                node: GROUND,
                tags: vec!["solid".into(), "floor".into(), "hazard".into()],
            }))
        );

        let edited = apply(&project, tags_edit(&project, STAGE, GROUND, "wall, solid"));
        assert_eq!(edited.compositions[&STAGE].nodes[&GROUND].tags, ["wall", "solid"]);
    }
}
