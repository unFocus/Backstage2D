//! Projects and compositions.

use crate::animation::{Animation, LoopMode};
use crate::geom::Color;
use crate::graph::Graph;
use crate::id::{AnimId, AssetId, ClockId, CompId, MaterialId, NodeId, SoundId, StateId};
use crate::input::Binding;
use crate::lighting::{Lighting, Material};
use crate::node::{Node, NodeKind};
use crate::rate::Rate;
use crate::sound::Sound;
use crate::time::{Time, TimeGrid};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Current version of the on-disk project format.
/// 2: `director` replaced `root` (version 1 files still load).
pub const FORMAT_VERSION: u32 = 2;

/// The document: a library of compositions and assets.
#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub settings: ProjectSettings,
    pub publish: PublishSettings,
    /// The entry point: a graph of scenes, starting at `director.start`
    /// (ADR 0008). Its start scene's composition is the project's home.
    pub director: Graph<Scene>,
    pub compositions: BTreeMap<CompId, Composition>,
    pub assets: BTreeMap<AssetId, Asset>,
    /// Named clocks instances can run on (ADR 0008's addendum). Instances
    /// on no clock run on real time.
    pub clocks: BTreeMap<ClockId, ClockDef>,
    /// Named input actions game code asks about (`input.held(project,
    /// "left")`), each listening to any of its bindings.
    pub actions: BTreeMap<String, Vec<Binding>>,
    /// Named sounds game code plays (ADR 0012).
    pub sounds: BTreeMap<SoundId, Sound>,
    /// The palette of materials paths can use (ADR 0011).
    pub materials: BTreeMap<MaterialId, Material>,
}

impl Project {
    /// A new, empty project (File → New): one composition, the stage, with
    /// an empty root group and a looping one-second `main` animation. Its
    /// IDs are random, like any new content's.
    pub fn blank() -> Self {
        let (comp, root, main) = (CompId::new(), NodeId::new(), AnimId::new());
        let stage = Composition {
            id: comp,
            name: "Stage".into(),
            root,
            nodes: BTreeMap::from([(root, Node::new("stage", NodeKind::Group))]),
            animations: BTreeMap::from([(main, Animation::new("main", Time::from_secs(1), LoopMode::Loop))]),
            default_animation: Some(main),
            source: None,
        };
        Self {
            settings: ProjectSettings::default(),
            publish: PublishSettings::default(),
            director: Graph::single(StateId::new(), Scene::new("Main", comp)),
            compositions: BTreeMap::from([(comp, stage)]),
            assets: BTreeMap::new(),
            clocks: BTreeMap::new(),
            actions: BTreeMap::new(),
            sounds: BTreeMap::new(),
            materials: BTreeMap::new(),
        }
    }

    /// One logic tick: how far each `step` moves the world.
    pub fn tick(&self) -> Time {
        self.settings.tick()
    }

    /// The clock named `name`, for game code that finds clocks by name.
    pub fn clock_named(&self, name: &str) -> Option<ClockId> {
        self.clocks.iter().find(|(_, c)| c.name == name).map(|(&id, _)| id)
    }

    /// The sound named `name`.
    pub fn sound_named(&self, name: &str) -> Option<SoundId> {
        self.sounds.iter().find(|(_, s)| s.name == name).map(|(&id, _)| id)
    }

    /// The composition the project starts on (its start scene's) and the
    /// editor opens: what `root` used to be.
    pub fn home(&self) -> CompId {
        self.director.states.get(&self.director.start).map_or(CompId::from_raw(0), |s| s.comp)
    }

    pub fn home_composition(&self) -> Option<&Composition> {
        self.compositions.get(&self.home())
    }

    /// How fast `clock` starts out against real time, its parents counted.
    /// `None` is real time itself. The clocks must be valid: none under itself.
    pub fn clock_speed(&self, clock: Option<ClockId>) -> f64 {
        let first = clock.and_then(|id| self.clocks.get(&id));
        let up = |c: &&ClockDef| c.parent.and_then(|id| self.clocks.get(&id));
        std::iter::successors(first, up).map(|c| c.rate.as_f64()).product()
    }

    /// The scene named `name`.
    pub fn scene_named(&self, name: &str) -> Option<StateId> {
        self.director.states.iter().find(|(_, s)| s.name == name).map(|(&id, _)| id)
    }

    /// The lighting to draw composition `root` in, while the director is
    /// in `scene` (ADR 0010, per-scene lighting): that scene's own, if it
    /// shows `root` and has some; else the first scene showing `root` that
    /// has some (the editor shows a composition with no scene running);
    /// else the project's. A scene's lighting replaces the project's whole.
    pub fn lighting_for(&self, scene: Option<StateId>, root: CompId) -> Option<Lighting> {
        let current = scene.and_then(|id| self.director.states.get(&id)).filter(|s| s.comp == root);
        current
            .and_then(|s| s.lighting)
            .or_else(|| self.director.states.values().filter(|s| s.comp == root).find_map(|s| s.lighting))
            .or(self.settings.lighting)
    }

    /// A director of one scene on `comp`, named after it: what a project
    /// from before the director (format 1) had. The scene's ID comes from
    /// the composition's, so converting the same file twice gives the same
    /// project.
    pub fn director_for(comp: CompId, compositions: &BTreeMap<CompId, Composition>) -> Graph<Scene> {
        let name = compositions.get(&comp).map_or_else(|| "Main".into(), |c| c.name.clone());
        Graph::single(StateId::from_raw(comp.raw()), Scene::new(name, comp))
    }

    /// All unique tags used on any node across all compositions, sorted
    /// alphabetically.
    pub fn used_tags(&self) -> Vec<String> {
        let mut tags = BTreeSet::new();
        for comp in self.compositions.values() {
            for node in comp.nodes.values() {
                for tag in &node.tags {
                    tags.insert(tag.clone());
                }
            }
        }
        tags.into_iter().collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProjectSettings {
    pub stage_width: u32,
    pub stage_height: u32,
    pub background: Color,
    /// Whole-pixel positions and nearest-neighbor bitmap sampling.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pixel_art: bool,
    /// Logic ticks per second: how often `step` runs (ADR 0008). Must
    /// divide a second into a whole number of flicks.
    #[serde(default = "default_tick_rate", skip_serializing_if = "is_default_tick_rate")]
    pub tick_rate: u32,
    /// Lights, relief, materials, and glow (ADR 0010). `None`: unlit, every
    /// colour as authored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting: Option<Lighting>,
}

/// The logic tick rate a project gets unless it sets one.
pub const DEFAULT_TICK_RATE: u32 = 60;

fn default_tick_rate() -> u32 {
    DEFAULT_TICK_RATE
}

fn is_default_tick_rate(rate: &u32) -> bool {
    *rate == DEFAULT_TICK_RATE
}

impl Default for ProjectSettings {
    fn default() -> Self {
        Self {
            stage_width: 550,
            stage_height: 400,
            background: Color::WHITE,
            pixel_art: false,
            tick_rate: DEFAULT_TICK_RATE,
            lighting: None,
        }
    }
}

impl ProjectSettings {
    /// One logic tick. Exact for a valid tick rate.
    pub fn tick(&self) -> Time {
        Time::from_flicks(crate::time::FLICKS_PER_SECOND / self.tick_rate.max(1) as i64)
    }
}

/// Grid settings for level layout stamping in the editor.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelGrid {
    pub cell_w: f32,
    pub cell_h: f32,
    pub origin_x: f32,
    pub origin_y: f32,
    pub prefix: String,
    pub group: String,
}

impl Default for LevelGrid {
    fn default() -> Self {
        Self {
            cell_w: 32.0,
            cell_h: 32.0,
            origin_x: 0.0,
            origin_y: 0.0,
            prefix: "tile".into(),
            group: String::new(),
        }
    }
}

impl LevelGrid {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// Editing aids saved in `project.ron` but not part of the [`Project`]:
/// editor view state (ADR 0005), so changing them is never an edit. None
/// of these affect playback.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditorPrefs {
    /// Keys snap to this many ticks per second.
    pub time_grid: TimeGrid,
    pub time_snap: bool,
    /// Spatial grid spacing in stage pixels.
    pub spatial_grid: f32,
    pub spatial_snap: bool,
    /// The timeline shows only its outliner, without the key area.
    #[serde(skip_serializing_if = "is_false")]
    pub hide_keys: bool,
    /// What the stage shows of a lit project (DE-51).
    #[serde(skip_serializing_if = "ViewMode::is_lit")]
    pub view: ViewMode,
    /// A light follows the pointer over a lit stage (DE-50), besides the
    /// scene's own.
    #[serde(skip_serializing_if = "is_false")]
    pub preview_light: bool,
    /// Grid settings for level layout stamping.
    #[serde(default, skip_serializing_if = "LevelGrid::is_default")]
    pub level_grid: LevelGrid,
}

/// What the editor's stage shows of a lit project (DE-51). The player always
/// shows `Lit`; an unlit project draws its art as `Unlit` in every mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ViewMode {
    /// As it plays.
    #[default]
    Lit,
    /// The art's own colours, without light.
    Unlit,
    /// The height field, as grey: higher is lighter.
    Height,
    /// The surface's normals, as a normal map's colours.
    Normals,
    /// The materials: emission red, gloss green, glass blue, over the art in
    /// grey.
    Materials,
}

impl ViewMode {
    /// Every mode, in the order one key steps through them.
    pub const ALL: [ViewMode; 5] =
        [ViewMode::Lit, ViewMode::Unlit, ViewMode::Height, ViewMode::Normals, ViewMode::Materials];

    /// The next mode, wrapping around.
    pub fn next(self) -> ViewMode {
        let i = Self::ALL.iter().position(|&m| m == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    /// A name for menus and the status line.
    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Lit => "Lit",
            ViewMode::Unlit => "Unlit",
            ViewMode::Height => "Height",
            ViewMode::Normals => "Normals",
            ViewMode::Materials => "Materials",
        }
    }

    fn is_lit(&self) -> bool {
        *self == ViewMode::Lit
    }
}

impl Default for EditorPrefs {
    fn default() -> Self {
        Self {
            time_grid: TimeGrid::new(60),
            time_snap: true,
            spatial_grid: 10.0,
            spatial_snap: false,
            hide_keys: false,
            view: ViewMode::Lit,
            preview_light: false,
            level_grid: LevelGrid::default(),
        }
    }
}

/// How File → Publish writes the movie.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PublishSettings {
    /// The player's window title. Empty: the project's name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    /// Where Publish writes the movie. A relative path is resolved against
    /// the folder that holds the project folder. `None`: `<name>.bs2m`
    /// beside the project. Editor-only: movies leave it out.
    #[serde(skip_serializing_if = "Option::is_none", with = "crate::portable_path::option")]
    pub output: Option<PathBuf>,
}

impl PublishSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A director state: a composition to load as the world's root, and its
/// world settings: so far its lighting; later camera and bounds (ADR 0008).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene {
    pub name: String,
    pub comp: CompId,
    /// How this scene is lit, in place of the project's
    /// [`ProjectSettings::lighting`] (see [`Project::lighting_for`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lighting: Option<Lighting>,
}

impl Scene {
    pub fn new(name: impl Into<String>, comp: CompId) -> Self {
        Self { name: name.into(), comp, lighting: None }
    }

    pub fn lit(self, lighting: Lighting) -> Self {
        Self { lighting: Some(lighting), ..self }
    }
}

/// A named clock: how fast it runs relative to its parent clock, or to real
/// time if it has none. Game code can change the rate while playing; this
/// is where it starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClockDef {
    pub name: String,
    #[serde(default, skip_serializing_if = "is_one")]
    pub rate: Rate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<ClockId>,
}

impl ClockDef {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), rate: Rate::ONE, parent: None }
    }

    pub fn with_rate(self, rate: Rate) -> Self {
        Self { rate, ..self }
    }

    pub fn under(self, parent: ClockId) -> Self {
        Self { parent: Some(parent), ..self }
    }
}

fn is_one(rate: &Rate) -> bool {
    *rate == Rate::ONE
}

/// A reusable unit: a fixed node tree plus named animations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Composition {
    pub id: CompId,
    pub name: String,
    pub root: NodeId,
    pub nodes: BTreeMap<NodeId, Node>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub animations: BTreeMap<AnimId, Animation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_animation: Option<AnimId>,
    /// The source asset (an SVG) it was imported from, for the editor; a
    /// re-import can find it. Publishing clears it, as it drops the source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<AssetId>,
}

impl Composition {
    /// An empty composition: a root group named `name`, and no animations.
    pub fn new(id: CompId, name: impl Into<String>, root: NodeId) -> Self {
        let name = name.into();
        Self {
            id,
            root,
            nodes: BTreeMap::from([(root, Node::new(name.clone(), NodeKind::Group))]),
            name,
            animations: BTreeMap::new(),
            default_animation: None,
            source: None,
        }
    }

    pub fn root_node(&self) -> Option<&Node> {
        self.nodes.get(&self.root)
    }

    /// The first node named `name` in tree order (depth first from the
    /// root, children in z-order). Names needn't be unique, so this is the
    /// deterministic choice game code gets.
    pub fn node_named(&self, name: &str) -> Option<NodeId> {
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            let Some(node) = self.nodes.get(&id) else { continue };
            if node.name == name {
                return Some(id);
            }
            stack.extend(node.children.iter().rev());
        }
        None
    }

    /// The animation named `name` (the first by ID, if names repeat).
    pub fn animation_named(&self, name: &str) -> Option<AnimId> {
        self.animations.iter().find(|(_, a)| a.name == name).map(|(&id, _)| id)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    pub name: String,
    /// Relative to the project directory, e.g. `assets/logo.png`. Saved with
    /// `/` on every OS.
    #[serde(with = "crate::portable_path")]
    pub path: PathBuf,
    pub kind: AssetKind,
}

/// Whether an asset path is relative and stays inside the project folder
/// (no `..`, no root): where saving may write it. A name holding `\` or
/// `:` is refused too: on Windows those are a separator and a drive, so the
/// project would mean something else there.
pub fn asset_path_is_inside(path: &std::path::Path) -> bool {
    use std::path::Component;
    let mut parts = path.components().peekable();
    parts.peek().is_some()
        && parts.all(|c| match c {
            Component::Normal(name) => !name.as_encoded_bytes().iter().any(|b| matches!(b, b'\\' | b':')),
            Component::CurDir => true,
            _ => false,
        })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssetKind {
    Bitmap,
    Font,
    Audio,
    /// An SVG a composition was imported from (`Composition::source`): kept
    /// for the editor, never published.
    Svg,
}

impl AssetKind {
    /// Whether published movies carry it. Sources stay with the project.
    pub fn ships(self) -> bool {
        !matches!(self, AssetKind::Svg)
    }
}

fn is_false(v: &bool) -> bool {
    !*v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blank_project_is_valid_and_empty() {
        let project = Project::blank();
        project.validate().unwrap();
        let stage = project.home_composition().unwrap();
        assert_eq!(project.compositions.len(), 1);
        assert_eq!(stage.nodes.len(), 1, "just the root group");
        assert!(stage.root_node().unwrap().children.is_empty());
        let main = &stage.animations[&stage.default_animation.unwrap()];
        assert_eq!((main.name.as_str(), main.duration), ("main", Time::from_secs(1)));
        assert!(project.assets.is_empty());
    }

    #[test]
    fn a_clocks_speed_counts_its_parents() {
        let [play, slow] = [1, 2].map(ClockId::from_raw);
        let mut project = Project::blank();
        project.clocks.insert(play, ClockDef::new("play").with_rate(Rate::new(3, 2).unwrap()));
        project.clocks.insert(slow, ClockDef::new("slow").with_rate(Rate::new(1, 2).unwrap()).under(play));
        assert_eq!([Some(slow), Some(play), None].map(|c| project.clock_speed(c)), [0.75, 1.5, 1.0]);
    }

    #[test]
    fn blank_projects_get_their_own_ids() {
        let (a, b) = (Project::blank(), Project::blank());
        assert_ne!(a.home(), b.home());
        assert_ne!(a.home_composition().unwrap().root, b.home_composition().unwrap().root);
    }

    #[test]
    fn a_blank_project_survives_saving() {
        let project = Project::blank();
        let files = crate::to_files(&project).unwrap();
        assert_eq!(crate::from_files(&files).unwrap(), project);
    }

    #[test]
    fn used_tags_deduplicates_and_sorts_across_compositions() {
        let mut project = crate::sample::bounce();
        assert!(project.used_tags().is_empty());
        let stage = project.compositions.get_mut(&crate::sample::ids::STAGE).unwrap();
        stage.nodes.get_mut(&crate::sample::ids::FREE_BALL).unwrap().tags =
            vec!["zeta".into(), "alpha".into()];
        stage.nodes.get_mut(&crate::sample::ids::GROUND).unwrap().tags = vec!["alpha".into(), "mid".into()];
        let ball = project.compositions.get_mut(&crate::sample::ids::BALL).unwrap();
        ball.nodes.get_mut(&crate::sample::ids::BALL_BODY).unwrap().tags = vec!["beta".into(), "zeta".into()];
        assert_eq!(project.used_tags(), ["alpha", "beta", "mid", "zeta"]);
    }
}
