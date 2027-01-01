//! Edit commands: every change to a [`Project`] is one of these.
//!
//! Applying a command returns its *inverse*, built from the state it
//! replaced, so undo is just applying the inverse. A command that fails
//! leaves the project untouched. Commands address everything by ID, and new
//! objects get their IDs from whoever builds the command, never from
//! `apply`, so replaying the same commands always gives the same project.
//! See `docs/adr/0002-stage-process-isolation.md`.

use backstage_core::animation::{Animation, Key, LoopMode, Property, Track};
use backstage_core::graph::{Transition, Trigger};
use backstage_core::id::{AnimId, AssetId, ClockId, CompId, MaterialId, NodeId, SoundId, StateId};
use backstage_core::input::Binding;
use backstage_core::lighting::{Lighting, Material};
use backstage_core::node::{Node, NodeFlags, NodeKind, Props, TimeMode};
use backstage_core::project::{
    Asset, ClockDef, Composition, Project, ProjectSettings, PublishSettings, Scene,
};
use backstage_core::sound::{Sound, SoundSource};
use backstage_core::time::Time;
use backstage_core::validate::ValidationError;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Replaces a node's rest properties.
    SetRest {
        comp: CompId,
        node: NodeId,
        rest: Props,
    },
    /// Sets the key at `key.at`, replacing one already there. Creates the
    /// track (at the end) if the animation has none for this property.
    SetKey {
        comp: CompId,
        anim: AnimId,
        node: NodeId,
        property: Property,
        key: Key,
    },
    /// Removes the key at `at`. Removing a track's last key removes the
    /// track.
    RemoveKey {
        comp: CompId,
        anim: AnimId,
        node: NodeId,
        property: Property,
        at: Time,
    },
    InsertTrack {
        comp: CompId,
        anim: AnimId,
        index: usize,
        track: Track,
    },
    RemoveTrack {
        comp: CompId,
        anim: AnimId,
        node: NodeId,
        property: Property,
    },
    /// Adds a node under `parent` at `index` in its children. The node must
    /// have no children yet; add those with more `AddNode`s.
    AddNode {
        comp: CompId,
        parent: NodeId,
        index: usize,
        id: NodeId,
        /// Boxed: a node is by far the largest thing a command carries.
        node: Box<Node>,
    },
    /// Removes a node, its subtree, and every track that targets them.
    RemoveNode {
        comp: CompId,
        node: NodeId,
    },
    /// Moves a node to `parent` at `index`, counted after it has been taken
    /// out of its old place.
    MoveNode {
        comp: CompId,
        node: NodeId,
        parent: NodeId,
        index: usize,
    },
    RenameNode {
        comp: CompId,
        node: NodeId,
        name: String,
    },
    /// Replaces a node's editor-only flags (hide, lock, outline).
    SetNodeFlags {
        comp: CompId,
        node: NodeId,
        flags: NodeFlags,
    },
    /// Replaces a node's semantic tags.
    SetNodeTags {
        comp: CompId,
        node: NodeId,
        tags: Vec<String>,
    },
    RenameAnimation {
        comp: CompId,
        anim: AnimId,
        name: String,
    },
    SetAnimationTiming {
        comp: CompId,
        anim: AnimId,
        duration: Time,
        looping: LoopMode,
        step: Option<Time>,
    },
    AddAnimation {
        comp: CompId,
        id: AnimId,
        animation: Box<Animation>,
    },
    /// Removes an animation that no instance names and that isn't its
    /// composition's default.
    RemoveAnimation {
        comp: CompId,
        anim: AnimId,
    },
    /// Chooses the animation that plays on instances that name none (`None`:
    /// they stand still).
    SetDefaultAnimation {
        comp: CompId,
        anim: Option<AnimId>,
    },
    SetSettings(ProjectSettings),
    SetPublishSettings(PublishSettings),
    /// Adds a composition to the library. Its `id` is the key.
    AddComposition(Box<Composition>),
    /// Names a composition. Its root node and its instances keep theirs.
    RenameComposition {
        comp: CompId,
        name: String,
    },
    /// Removes a composition that no scene and no other composition's
    /// instance refers to.
    RemoveComposition(CompId),
    /// Declares an asset. Its bytes never travel in a command: they go to
    /// the stage beforehand (`ToStage::PutAssets`, ADR 0004's addendum), and
    /// an ID always names the same bytes.
    AddAsset {
        id: AssetId,
        asset: Asset,
    },
    /// Removes an asset that nothing refers to. Its bytes stay where they
    /// were kept, so undoing needs nothing sent again.
    RemoveAsset(AssetId),
    /// Replaces a node's art: a shape's paths and relief, a text's string,
    /// font, and material, a light's settings. The node stays the same kind
    /// (a shape stays a shape), so its tracks and children stay valid.
    SetNodeKind {
        comp: CompId,
        node: NodeId,
        kind: Box<NodeKind>,
    },
    /// Adds or replaces a material in the palette (`Some`), or removes one
    /// that no path or text uses (`None`).
    SetMaterial {
        id: MaterialId,
        material: Option<Material>,
    },
    /// Gives a director scene its own lighting, replacing the project's
    /// while it runs (`Some`), or makes it use the project's (`None`).
    SetSceneLighting {
        scene: StateId,
        lighting: Option<Lighting>,
    },
    /// Adds an input action or replaces what it listens to (`Some`), or
    /// removes one that no scene transition listens to (`None`).
    SetAction {
        name: String,
        bindings: Option<Vec<Binding>>,
    },
    /// Renames an input action, also in the scene transitions that listen to
    /// it. Game code finds actions by name, and isn't changed.
    RenameAction {
        name: String,
        to: String,
    },
    /// Adds or replaces a clock (`Some`), or removes one that no clock,
    /// instance, or sound runs on (`None`).
    SetClock {
        id: ClockId,
        clock: Option<ClockDef>,
    },
    /// Adds or replaces a scene (`Some`), or removes one that the game doesn't
    /// start with and no transition goes from or to (`None`).
    SetScene {
        id: StateId,
        scene: Option<Scene>,
    },
    /// Which scene the game starts with.
    SetStartScene(StateId),
    /// Every way from one scene to another. In priority order, so what
    /// changes one of them gives them all.
    SetTransitions(Vec<Transition>),
    /// Adds or replaces a sound (`Some`), or removes it (`None`). Game code
    /// finds sounds by name, and isn't changed.
    SetSound {
        id: SoundId,
        sound: Option<Box<Sound>>,
    },
    /// Applies all or nothing, in order. Its inverse undoes them in reverse.
    Batch(Vec<Command>),
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum CommandError {
    #[error("composition {0} does not exist")]
    MissingComposition(CompId),
    #[error("{comp}: node {node} does not exist")]
    MissingNode { comp: CompId, node: NodeId },
    #[error("{comp}: animation {anim} does not exist")]
    MissingAnimation { comp: CompId, anim: AnimId },
    #[error("{comp}: animation {anim} already exists")]
    AnimationExists { comp: CompId, anim: AnimId },
    #[error("{comp}: animation {anim} is in use by {by}")]
    AnimationInUse { comp: CompId, anim: AnimId, by: String },
    #[error("{comp}/{anim}: no {property:?} track for {node}")]
    MissingTrack { comp: CompId, anim: AnimId, node: NodeId, property: Property },
    #[error("{comp}/{anim}: no {property:?} key for {node} at {at}")]
    MissingKey { comp: CompId, anim: AnimId, node: NodeId, property: Property, at: Time },
    #[error("{comp}: node {node} already exists")]
    NodeExists { comp: CompId, node: NodeId },
    #[error("{comp}/{anim}: {property:?} track for {node} already exists")]
    TrackExists { comp: CompId, anim: AnimId, node: NodeId, property: Property },
    #[error("{comp}: new node {node} must not list children")]
    NodeHasChildren { comp: CompId, node: NodeId },
    #[error("{comp}: root node {node} cannot be removed or moved")]
    RootNode { comp: CompId, node: NodeId },
    #[error("{comp}: cannot move {node} into its own subtree")]
    MoveIntoOwnSubtree { comp: CompId, node: NodeId },
    #[error("index {index} is past the end ({len})")]
    IndexOutOfRange { index: usize, len: usize },
    #[error("composition {0} already exists")]
    CompositionExists(CompId),
    #[error("composition {comp} is in use by {by}")]
    CompositionInUse { comp: CompId, by: String },
    #[error("asset {0} does not exist")]
    MissingAsset(AssetId),
    #[error("asset {0} already exists")]
    AssetExists(AssetId),
    #[error("asset {asset}'s path {path:?} must be relative and stay inside the project")]
    AssetPath { asset: AssetId, path: PathBuf },
    #[error("asset {asset}'s path {path:?} is already asset {other}'s")]
    AssetPathTaken { asset: AssetId, path: PathBuf, other: AssetId },
    #[error("asset {asset} is in use by {by}")]
    AssetInUse { asset: AssetId, by: String },
    #[error("{comp}: node {node} cannot change kind")]
    KindChange { comp: CompId, node: NodeId },
    #[error("material {material} is in use by {by}")]
    MaterialInUse { material: MaterialId, by: String },
    #[error("material {0} does not exist")]
    MissingMaterial(MaterialId),
    #[error("scene {0} does not exist")]
    MissingScene(StateId),
    #[error("scene {0:?} is where the game starts")]
    StartScene(String),
    #[error("scene {scene:?} is in use by {by}")]
    SceneInUse { scene: String, by: String },
    #[error("action {0:?} does not exist")]
    MissingAction(String),
    #[error("action {0:?} already exists")]
    ActionExists(String),
    #[error("action {action:?} is in use by {by}")]
    ActionInUse { action: String, by: String },
    #[error("clock {0} does not exist")]
    MissingClock(ClockId),
    #[error("sound {0} does not exist")]
    MissingSound(SoundId),
    #[error("clock {clock} is in use by {by}")]
    ClockInUse { clock: ClockId, by: String },
    #[error("the change would make the project invalid:\n{}", .0.iter().map(|e| format!("  - {e}")).collect::<Vec<_>>().join("\n"))]
    Invalid(Vec<ValidationError>),
    #[error("command {index} of the batch failed: {source}")]
    InBatch { index: usize, source: Box<CommandError> },
}

/// Whether a command makes a new change or takes one back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Going {
    /// It's refused if it breaks a reference: removing what's in use, say.
    Forward,
    /// Every state on the way was there before. Partway through a batch, those
    /// may have broken references (a node added before the asset it shows), so
    /// that's no reason to refuse.
    Back,
}

impl Command {
    /// Applies the command and returns its inverse. On error the project is
    /// unchanged. Assumes the project was valid, and keeps it valid.
    pub fn apply(&self, project: &mut Project) -> Result<Command, CommandError> {
        self.apply_going(project, Going::Forward)
    }

    /// Applies an inverse to the state the command it came from left, and
    /// returns the inverse of that, for the redo. Unlike [`Command::apply`],
    /// it always works there, whatever order a batch did things in.
    pub fn revert(&self, project: &mut Project) -> Result<Command, CommandError> {
        self.apply_going(project, Going::Back)
    }

    fn apply_going(&self, project: &mut Project, going: Going) -> Result<Command, CommandError> {
        let mut touched = Touched::default();
        let inverse = self.apply_touching(project, &mut touched, going)?;
        if let Err(errors) = touched.validate(project) {
            undo(project, &inverse);
            return Err(CommandError::Invalid(errors));
        }
        Ok(inverse)
    }

    /// Applies the command, leaving what's to validate in `touched`: once
    /// for a whole batch, or a big one would take the square of its size.
    fn apply_touching(
        &self,
        project: &mut Project,
        touched: &mut Touched,
        going: Going,
    ) -> Result<Command, CommandError> {
        let Command::Batch(commands) = self else {
            let inverse = self.apply_unchecked(project, going)?;
            touched.add(self);
            return Ok(inverse);
        };
        let mut inverses = Vec::with_capacity(commands.len());
        for (index, command) in commands.iter().enumerate() {
            match command.apply_touching(project, touched, going) {
                Ok(inverse) => inverses.push(inverse),
                Err(e) => {
                    inverses.iter().rev().for_each(|inverse| undo(project, inverse));
                    return Err(CommandError::InBatch { index, source: Box::new(e) });
                }
            }
        }
        inverses.reverse();
        Ok(Command::Batch(inverses))
    }

    /// Makes the change without validating the result. Checks everything it
    /// needs to look up *before* changing anything, so errors leave the
    /// project untouched.
    fn apply_unchecked(&self, project: &mut Project, going: Going) -> Result<Command, CommandError> {
        use Command::*;
        let forward = going == Going::Forward;
        Ok(match self {
            SetRest { comp, node, rest } => {
                let n = node_mut(composition_mut(project, *comp)?, *node)?;
                SetRest { comp: *comp, node: *node, rest: std::mem::replace(&mut n.rest, *rest) }
            }
            SetKey { comp, anim, node, property, key } => {
                let (comp, anim, node, property) = (*comp, *anim, *node, *property);
                let c = composition_mut(project, comp)?;
                if !c.nodes.contains_key(&node) {
                    return Err(CommandError::MissingNode { comp, node });
                }
                let a = animation_mut(c, anim)?;
                let Some(track) = a.tracks.iter_mut().find(|t| t.node == node && t.property == property)
                else {
                    a.tracks.push(Track { node, property, keys: vec![*key] });
                    return Ok(RemoveTrack { comp, anim, node, property });
                };
                match track.keys.binary_search_by_key(&key.at, |k| k.at) {
                    Ok(i) => {
                        let old = std::mem::replace(&mut track.keys[i], *key);
                        SetKey { comp, anim, node, property, key: old }
                    }
                    Err(i) => {
                        track.keys.insert(i, *key);
                        RemoveKey { comp, anim, node, property, at: key.at }
                    }
                }
            }
            RemoveKey { comp, anim, node, property, at } => {
                let (comp, anim, node, property, at) = (*comp, *anim, *node, *property, *at);
                let a = animation_mut(composition_mut(project, comp)?, anim)?;
                let index = track_index(a, node, property).ok_or(CommandError::MissingTrack {
                    comp,
                    anim,
                    node,
                    property,
                })?;
                let keys = &mut a.tracks[index].keys;
                let i = keys.binary_search_by_key(&at, |k| k.at).map_err(|_| CommandError::MissingKey {
                    comp,
                    anim,
                    node,
                    property,
                    at,
                })?;
                if keys.len() == 1 {
                    InsertTrack { comp, anim, index, track: a.tracks.remove(index) }
                } else {
                    SetKey { comp, anim, node, property, key: keys.remove(i) }
                }
            }
            InsertTrack { comp, anim, index, track } => {
                let (comp, anim, node, property) = (*comp, *anim, track.node, track.property);
                let c = composition_mut(project, comp)?;
                if forward && !c.nodes.contains_key(&node) {
                    return Err(CommandError::MissingNode { comp, node });
                }
                let a = animation_mut(c, anim)?;
                if track_index(a, node, property).is_some() {
                    return Err(CommandError::TrackExists { comp, anim, node, property });
                }
                check_index(*index, a.tracks.len())?;
                a.tracks.insert(*index, track.clone());
                RemoveTrack { comp, anim, node, property }
            }
            RemoveTrack { comp, anim, node, property } => {
                let (comp, anim, node, property) = (*comp, *anim, *node, *property);
                let a = animation_mut(composition_mut(project, comp)?, anim)?;
                let index = track_index(a, node, property).ok_or(CommandError::MissingTrack {
                    comp,
                    anim,
                    node,
                    property,
                })?;
                InsertTrack { comp, anim, index, track: a.tracks.remove(index) }
            }
            AddNode { comp, parent, index, id, node } => {
                let (comp, id) = (*comp, *id);
                let c = composition_mut(project, comp)?;
                if c.nodes.contains_key(&id) {
                    return Err(CommandError::NodeExists { comp, node: id });
                }
                if !node.children.is_empty() {
                    return Err(CommandError::NodeHasChildren { comp, node: id });
                }
                let p = node_mut(c, *parent)?;
                check_index(*index, p.children.len())?;
                p.children.insert(*index, id);
                c.nodes.insert(id, Node::clone(node));
                RemoveNode { comp, node: id }
            }
            RemoveNode { comp, node } => {
                let (comp, node) = (*comp, *node);
                let c = composition_mut(project, comp)?;
                let (parent, index) = place_of(c, node)?;
                // The inverse re-adds the subtree top-down, then puts the
                // tracks back at their old indices (ascending, so each index
                // is right when it's inserted).
                let mut restore = Vec::new();
                readd(c, node, parent, index, &mut restore);
                let removed: BTreeSet<NodeId> = restore
                    .iter()
                    .map(|cmd| match cmd {
                        AddNode { id, .. } => *id,
                        _ => unreachable!(),
                    })
                    .collect();
                for (&anim, a) in &mut c.animations {
                    let mut index = 0;
                    a.tracks.retain(|track| {
                        let keep = !removed.contains(&track.node);
                        if !keep {
                            restore.push(InsertTrack { comp, anim, index, track: track.clone() });
                        }
                        index += 1;
                        keep
                    });
                }
                c.nodes.get_mut(&parent).expect("parent exists").children.remove(index);
                for id in &removed {
                    c.nodes.remove(id);
                }
                Command::batch(restore)
            }
            MoveNode { comp, node, parent, index } => {
                let (comp, node, parent) = (*comp, *node, *parent);
                let c = composition_mut(project, comp)?;
                let (old_parent, old_index) = place_of(c, node)?;
                let new_parent =
                    c.nodes.get(&parent).ok_or(CommandError::MissingNode { comp, node: parent })?;
                if subtree(c, node).contains(&parent) {
                    return Err(CommandError::MoveIntoOwnSubtree { comp, node });
                }
                let len = new_parent.children.len() - usize::from(parent == old_parent);
                check_index(*index, len)?;
                c.nodes.get_mut(&old_parent).expect("parent exists").children.remove(old_index);
                c.nodes.get_mut(&parent).expect("checked above").children.insert(*index, node);
                MoveNode { comp, node, parent: old_parent, index: old_index }
            }
            RenameNode { comp, node, name } => {
                let n = node_mut(composition_mut(project, *comp)?, *node)?;
                RenameNode { comp: *comp, node: *node, name: std::mem::replace(&mut n.name, name.clone()) }
            }
            SetNodeFlags { comp, node, flags } => {
                let n = node_mut(composition_mut(project, *comp)?, *node)?;
                SetNodeFlags { comp: *comp, node: *node, flags: std::mem::replace(&mut n.editor, *flags) }
            }
            SetNodeTags { comp, node, tags } => {
                let n = node_mut(composition_mut(project, *comp)?, *node)?;
                SetNodeTags { comp: *comp, node: *node, tags: std::mem::replace(&mut n.tags, tags.clone()) }
            }
            RenameAnimation { comp, anim, name } => {
                let a = animation_mut(composition_mut(project, *comp)?, *anim)?;
                RenameAnimation {
                    comp: *comp,
                    anim: *anim,
                    name: std::mem::replace(&mut a.name, name.clone()),
                }
            }
            SetAnimationTiming { comp, anim, duration, looping, step } => {
                let a = animation_mut(composition_mut(project, *comp)?, *anim)?;
                SetAnimationTiming {
                    comp: *comp,
                    anim: *anim,
                    duration: std::mem::replace(&mut a.duration, *duration),
                    looping: std::mem::replace(&mut a.looping, *looping),
                    step: std::mem::replace(&mut a.step, *step),
                }
            }
            AddAnimation { comp, id, animation } => {
                let (comp, id) = (*comp, *id);
                let c = composition_mut(project, comp)?;
                if c.animations.contains_key(&id) {
                    return Err(CommandError::AnimationExists { comp, anim: id });
                }
                if let Some(track) = animation.tracks.iter().find(|t| !c.nodes.contains_key(&t.node))
                    && forward
                {
                    return Err(CommandError::MissingNode { comp, node: track.node });
                }
                c.animations.insert(id, Animation::clone(animation));
                RemoveAnimation { comp, anim: id }
            }
            RemoveAnimation { comp, anim } => {
                let (comp, anim) = (*comp, *anim);
                let c = composition_mut(project, comp)?;
                animation_mut(c, anim)?;
                let by = if c.default_animation == Some(anim) {
                    Some("its composition, as the default".to_owned())
                } else {
                    animation_user(project, comp, anim).map(|(c, node)| format!("node {node} in {c}"))
                };
                if let Some(by) = by.filter(|_| forward) {
                    return Err(CommandError::AnimationInUse { comp, anim, by });
                }
                let removed = composition_mut(project, comp)?.animations.remove(&anim);
                AddAnimation { comp, id: anim, animation: Box::new(removed.expect("checked above")) }
            }
            SetDefaultAnimation { comp, anim } => {
                let c = composition_mut(project, *comp)?;
                if let Some(anim) = anim.filter(|_| forward) {
                    animation_mut(c, anim)?;
                }
                SetDefaultAnimation { comp: *comp, anim: std::mem::replace(&mut c.default_animation, *anim) }
            }
            SetSettings(settings) => SetSettings(std::mem::replace(&mut project.settings, *settings)),
            SetPublishSettings(publish) => {
                SetPublishSettings(std::mem::replace(&mut project.publish, publish.clone()))
            }
            AddComposition(comp) => {
                let id = comp.id;
                if project.compositions.contains_key(&id) {
                    return Err(CommandError::CompositionExists(id));
                }
                project.compositions.insert(id, Composition::clone(comp));
                RemoveComposition(id)
            }
            RenameComposition { comp, name } => {
                let c = composition_mut(project, *comp)?;
                RenameComposition { comp: *comp, name: std::mem::replace(&mut c.name, name.clone()) }
            }
            RemoveComposition(comp) => {
                let comp = *comp;
                if !project.compositions.contains_key(&comp) {
                    return Err(CommandError::MissingComposition(comp));
                }
                if let Some(by) = composition_user(project, comp).filter(|_| forward) {
                    let by = match by {
                        CompositionUser::Scene(id) => {
                            format!("scene {:?}", project.director.states[&id].name)
                        }
                        CompositionUser::Node(by, node) => format!("node {node} in {by}"),
                    };
                    return Err(CommandError::CompositionInUse { comp, by });
                }
                AddComposition(Box::new(project.compositions.remove(&comp).expect("checked above")))
            }
            AddAsset { id, asset } => {
                let id = *id;
                if project.assets.contains_key(&id) {
                    return Err(CommandError::AssetExists(id));
                }
                if !backstage_core::project::asset_path_is_inside(&asset.path) {
                    return Err(CommandError::AssetPath { asset: id, path: asset.path.clone() });
                }
                if let Some((&other, _)) = project.assets.iter().find(|(_, a)| a.path == asset.path) {
                    return Err(CommandError::AssetPathTaken { asset: id, path: asset.path.clone(), other });
                }
                project.assets.insert(id, asset.clone());
                RemoveAsset(id)
            }
            RemoveAsset(id) => {
                let id = *id;
                if !project.assets.contains_key(&id) {
                    return Err(CommandError::MissingAsset(id));
                }
                if let Some(by) = asset_user(project, id).filter(|_| forward) {
                    return Err(CommandError::AssetInUse { asset: id, by });
                }
                AddAsset { id, asset: project.assets.remove(&id).expect("checked above") }
            }
            SetNodeKind { comp, node, kind } => {
                let (comp, node) = (*comp, *node);
                let n = node_mut(composition_mut(project, comp)?, node)?;
                if std::mem::discriminant(&n.kind) != std::mem::discriminant(&**kind) {
                    return Err(CommandError::KindChange { comp, node });
                }
                SetNodeKind {
                    comp,
                    node,
                    kind: Box::new(std::mem::replace(&mut n.kind, NodeKind::clone(kind))),
                }
            }
            SetMaterial { id, material } => {
                let id = *id;
                let old = match material {
                    Some(m) => project.materials.insert(id, m.clone()),
                    None => {
                        if !project.materials.contains_key(&id) {
                            return Err(CommandError::MissingMaterial(id));
                        }
                        if let Some(by) = material_user(project, id).filter(|_| forward) {
                            return Err(CommandError::MaterialInUse { material: id, by });
                        }
                        project.materials.remove(&id)
                    }
                };
                SetMaterial { id, material: old }
            }
            SetSceneLighting { scene, lighting } => {
                let s = project.director.states.get_mut(scene).ok_or(CommandError::MissingScene(*scene))?;
                SetSceneLighting { scene: *scene, lighting: std::mem::replace(&mut s.lighting, *lighting) }
            }
            SetAction { name, bindings } => {
                let old = match bindings {
                    Some(bindings) => project.actions.insert(name.clone(), bindings.clone()),
                    None => {
                        if !project.actions.contains_key(name) {
                            return Err(CommandError::MissingAction(name.clone()));
                        }
                        if let Some(by) = action_user(project, name).filter(|_| forward) {
                            return Err(CommandError::ActionInUse { action: name.clone(), by });
                        }
                        project.actions.remove(name)
                    }
                };
                SetAction { name: name.clone(), bindings: old }
            }
            RenameAction { name, to } => {
                if project.actions.contains_key(to) {
                    return Err(CommandError::ActionExists(to.clone()));
                }
                let bindings =
                    project.actions.remove(name).ok_or_else(|| CommandError::MissingAction(name.clone()))?;
                project.actions.insert(to.clone(), bindings);
                for transition in &mut project.director.transitions {
                    if let Trigger::Action(action) = &mut transition.on
                        && action == name
                    {
                        action.clone_from(to);
                    }
                }
                RenameAction { name: to.clone(), to: name.clone() }
            }
            SetClock { id, clock } => {
                let id = *id;
                let old = match clock {
                    Some(clock) => project.clocks.insert(id, clock.clone()),
                    None => {
                        if !project.clocks.contains_key(&id) {
                            return Err(CommandError::MissingClock(id));
                        }
                        if let Some(by) = clock_user(project, id).filter(|_| forward) {
                            return Err(CommandError::ClockInUse { clock: id, by });
                        }
                        project.clocks.remove(&id)
                    }
                };
                SetClock { id, clock: old }
            }
            SetSound { id, sound } => {
                let old = match sound {
                    Some(sound) => project.sounds.insert(*id, (**sound).clone()),
                    None => Some(project.sounds.remove(id).ok_or(CommandError::MissingSound(*id))?),
                };
                SetSound { id: *id, sound: old.map(Box::new) }
            }
            SetScene { id, scene } => {
                let id = *id;
                let states = &mut project.director.states;
                let old = match scene {
                    Some(scene) => states.insert(id, scene.clone()),
                    None => {
                        let name = states.get(&id).ok_or(CommandError::MissingScene(id))?.name.clone();
                        if forward && project.director.start == id {
                            return Err(CommandError::StartScene(name));
                        }
                        let mut used = project.director.transitions.iter();
                        if let Some(by) = used.find(|t| t.to == id || t.from == Some(id)).filter(|_| forward)
                        {
                            let by = transition_name(project, by);
                            return Err(CommandError::SceneInUse { scene: name, by });
                        }
                        project.director.states.remove(&id)
                    }
                };
                SetScene { id, scene: old }
            }
            SetStartScene(id) => {
                if !project.director.states.contains_key(id) {
                    return Err(CommandError::MissingScene(*id));
                }
                SetStartScene(std::mem::replace(&mut project.director.start, *id))
            }
            SetTransitions(transitions) => {
                SetTransitions(std::mem::replace(&mut project.director.transitions, transitions.clone()))
            }
            Batch(commands) => {
                let mut inverses = Vec::with_capacity(commands.len());
                for (index, command) in commands.iter().enumerate() {
                    match command.apply_unchecked(project, going) {
                        Ok(inverse) => inverses.push(inverse),
                        Err(e) => {
                            inverses.iter().rev().for_each(|inverse| undo(project, inverse));
                            return Err(CommandError::InBatch { index, source: Box::new(e) });
                        }
                    }
                }
                inverses.reverse();
                Batch(inverses)
            }
        })
    }

    /// The assets this command declares, batches included: what the stage
    /// must already hold the bytes of before it commits it.
    pub fn added_assets(&self) -> Vec<AssetId> {
        match self {
            Command::AddAsset { id, .. } => vec![*id],
            Command::Batch(commands) => commands.iter().flat_map(Command::added_assets).collect(),
            _ => Vec::new(),
        }
    }

    /// A batch, or the command itself if there is only one.
    pub fn batch(mut commands: Vec<Command>) -> Command {
        if commands.len() == 1 { commands.pop().unwrap() } else { Command::Batch(commands) }
    }
}

/// What commands touched, which is all that needs rechecking after them.
#[derive(Default)]
struct Touched {
    comps: BTreeSet<CompId>,
    settings: bool,
    materials: bool,
    /// Rare changes, to references across the whole project.
    everything: bool,
}

impl Touched {
    fn add(&mut self, command: &Command) {
        use Command::*;
        match command {
            SetRest { comp, .. }
            | SetKey { comp, .. }
            | RemoveKey { comp, .. }
            | InsertTrack { comp, .. }
            | RemoveTrack { comp, .. }
            | AddNode { comp, .. }
            | RemoveNode { comp, .. }
            | MoveNode { comp, .. }
            | RenameNode { comp, .. }
            | SetNodeFlags { comp, .. }
            | SetNodeTags { comp, .. }
            | RenameAnimation { comp, .. }
            | SetAnimationTiming { comp, .. }
            | AddAnimation { comp, .. }
            | RemoveAnimation { comp, .. }
            | SetDefaultAnimation { comp, .. }
            | RenameComposition { comp, .. }
            | SetNodeKind { comp, .. } => {
                self.comps.insert(*comp);
            }
            SetSettings(_) | SetSceneLighting { .. } => self.settings = true,
            SetMaterial { .. } => self.materials = true,
            AddComposition(_)
            | RemoveComposition(_)
            | AddAsset { .. }
            | RemoveAsset(_)
            | SetAction { .. }
            | RenameAction { .. }
            | SetClock { .. }
            | SetScene { .. }
            | SetSound { .. }
            | SetStartScene(_)
            | SetTransitions(_) => {
                self.everything = true;
            }
            SetPublishSettings(_) | Batch(_) => {}
        }
    }

    fn validate(&self, project: &Project) -> Result<(), Vec<ValidationError>> {
        if self.everything {
            return project.validate();
        }
        self.comps.iter().try_for_each(|&comp| project.validate_composition(comp))?;
        if self.settings {
            project.validate_settings()?;
        }
        if self.materials {
            project.validate_materials()?;
        }
        Ok(())
    }
}

/// What refers to a composition.
pub(crate) enum CompositionUser {
    /// A scene of the director.
    Scene(StateId),
    /// An instance, and the composition it's in.
    Node(CompId, NodeId),
}

/// What refers to `comp`. `None` if nothing does.
pub(crate) fn composition_user(project: &Project, comp: CompId) -> Option<CompositionUser> {
    if let Some((&scene, _)) = project.director.states.iter().find(|(_, s)| s.comp == comp) {
        return Some(CompositionUser::Scene(scene));
    }
    project.compositions.values().filter(|c| c.id != comp).find_map(|c| {
        c.nodes.iter().find_map(|(&id, n)| match &n.kind {
            NodeKind::Instance(i) if i.comp == comp => Some(CompositionUser::Node(c.id, id)),
            _ => None,
        })
    })
}

/// An instance of `comp` that names its animation `anim`: the composition
/// it's in, and its node. `None` if there is none.
pub(crate) fn animation_user(project: &Project, comp: CompId, anim: AnimId) -> Option<(CompId, NodeId)> {
    project.compositions.values().find_map(|c| {
        c.nodes.iter().find_map(|(&id, n)| match &n.kind {
            NodeKind::Instance(i) if i.comp == comp => {
                let named = match i.time {
                    TimeMode::Synced { animation, .. } => Some(animation),
                    TimeMode::Free { animation } => animation,
                };
                (named == Some(anim)).then_some((c.id, id))
            }
            _ => None,
        })
    })
}

/// What refers to asset `asset`: a composition imported from it, a bitmap
/// or text node, or a sound.
/// `None` if nothing does.
fn asset_user(project: &Project, asset: AssetId) -> Option<String> {
    for c in project.compositions.values() {
        if c.source == Some(asset) {
            return Some(format!("{}, imported from it", c.id));
        }
        for (&id, n) in &c.nodes {
            let uses = match &n.kind {
                NodeKind::Bitmap(a) => *a == asset,
                NodeKind::Text(t) => t.font == asset,
                _ => false,
            };
            if uses {
                return Some(format!("node {id} in {}", c.id));
            }
        }
    }
    project.sounds.iter().find_map(|(&id, sound)| {
        sound
            .sources
            .iter()
            .any(|s| matches!(s, SoundSource::File(a) if *a == asset))
            .then(|| format!("sound {id}"))
    })
}

/// What paints with material `material`: a shape's path or a text node.
/// `None` if nothing does.
pub fn material_user(project: &Project, material: MaterialId) -> Option<String> {
    project.compositions.values().find_map(|c| {
        c.nodes.iter().find_map(|(&id, n)| {
            node_uses_material(&n.kind, material).then(|| format!("node {id} in {}", c.id))
        })
    })
}

/// The scene transition that listens to action `name`, by the scenes it goes
/// from and to. `None` if none does.
pub fn action_user(project: &Project, name: &str) -> Option<String> {
    let mut transitions = project.director.transitions.iter();
    let used = transitions.find(|t| matches!(&t.on, Trigger::Action(a) if a == name))?;
    Some(transition_name(project, used))
}

/// "the transition from Title to Play".
fn transition_name(project: &Project, transition: &Transition) -> String {
    let states = &project.director.states;
    let scene = |id: StateId| states.get(&id).map_or_else(|| id.to_string(), |s| s.name.clone());
    let from = transition.from.map_or_else(|| "any scene".to_owned(), scene);
    format!("the transition from {from} to {}", scene(transition.to))
}

/// What runs on clock `clock`: another clock, an instance, or a sound, by
/// name. `None` if nothing does.
pub fn clock_user(project: &Project, clock: ClockId) -> Option<String> {
    let on = |c: &Option<ClockId>| *c == Some(clock);
    let clocks = project.clocks.values().filter(|c| on(&c.parent)).map(|c| format!("clock {}", c.name));
    let instances = project.compositions.values().flat_map(|c| {
        let nodes = c.nodes.values().filter(|n| matches!(&n.kind, NodeKind::Instance(i) if on(&i.clock)));
        nodes.map(|n| format!("{} in {}", n.name, c.name))
    });
    let sounds = project.sounds.values().filter(|s| on(&s.clock)).map(|s| format!("sound {}", s.name));
    clocks.chain(instances).chain(sounds).next()
}

/// Whether a node's art paints with `material`.
pub fn node_uses_material(kind: &NodeKind, material: MaterialId) -> bool {
    match kind {
        NodeKind::Shape(shape) => shape.paths.iter().any(|p| p.material == Some(material)),
        NodeKind::Flipbook(drawings) => {
            drawings.iter().flat_map(|d| &d.shape.paths).any(|p| p.material == Some(material))
        }
        NodeKind::Text(text) => text.material == Some(material),
        _ => false,
    }
}

/// Applies an inverse to restore a state that was valid before, so it needs
/// no validation and can't fail.
fn undo(project: &mut Project, inverse: &Command) {
    inverse
        .apply_unchecked(project, Going::Back)
        .expect("an inverse always applies to the state it came from");
}

fn composition_mut(project: &mut Project, comp: CompId) -> Result<&mut Composition, CommandError> {
    project.compositions.get_mut(&comp).ok_or(CommandError::MissingComposition(comp))
}

fn node_mut(c: &mut Composition, node: NodeId) -> Result<&mut Node, CommandError> {
    let comp = c.id;
    c.nodes.get_mut(&node).ok_or(CommandError::MissingNode { comp, node })
}

fn animation_mut(c: &mut Composition, anim: AnimId) -> Result<&mut Animation, CommandError> {
    let comp = c.id;
    c.animations.get_mut(&anim).ok_or(CommandError::MissingAnimation { comp, anim })
}

fn track_index(a: &Animation, node: NodeId, property: Property) -> Option<usize> {
    a.tracks.iter().position(|t| t.node == node && t.property == property)
}

fn check_index(index: usize, len: usize) -> Result<(), CommandError> {
    if index <= len { Ok(()) } else { Err(CommandError::IndexOutOfRange { index, len }) }
}

/// The parent of a non-root node, and its index among the parent's
/// children.
fn place_of(c: &Composition, node: NodeId) -> Result<(NodeId, usize), CommandError> {
    let comp = c.id;
    if node == c.root {
        return Err(CommandError::RootNode { comp, node });
    }
    c.nodes
        .iter()
        .find_map(|(&parent, p)| p.children.iter().position(|&n| n == node).map(|i| (parent, i)))
        .ok_or(CommandError::MissingNode { comp, node })
}

/// `node` and everything under it.
fn subtree(c: &Composition, node: NodeId) -> BTreeSet<NodeId> {
    let mut out = BTreeSet::new();
    let mut stack = vec![node];
    while let Some(id) = stack.pop() {
        if out.insert(id)
            && let Some(n) = c.nodes.get(&id)
        {
            stack.extend(&n.children);
        }
    }
    out
}

/// `AddNode` commands that rebuild the subtree at `id`, parents first.
fn readd(c: &Composition, id: NodeId, parent: NodeId, index: usize, out: &mut Vec<Command>) {
    let node = &c.nodes[&id];
    out.push(Command::AddNode {
        comp: c.id,
        parent,
        index,
        id,
        node: Box::new(Node { children: Vec::new(), ..node.clone() }),
    });
    for (i, &child) in node.children.iter().enumerate() {
        readd(c, child, id, i, out);
    }
}

#[cfg(test)]
mod tests {
    use super::{Command, Command::*, CommandError as E};
    use backstage_core::animation::{Animation, Ease, Key, LoopMode, Property, Track, Value};
    use backstage_core::geom::Color;
    use backstage_core::graph::Trigger;
    use backstage_core::id::{AnimId, AssetId, ClockId, CompId, MaterialId, NodeId, SoundId, StateId};
    use backstage_core::input::{Binding, Key as InputKey, PointerButton};
    use backstage_core::lighting::{Lighting, Material};
    use backstage_core::node::{Instance, Node, NodeFlags, NodeKind, Props, Text, TimeMode};
    use backstage_core::project::{
        Asset, AssetKind, ClockDef, Composition, Project, ProjectSettings, PublishSettings,
    };
    use backstage_core::rate::Rate;
    use backstage_core::sample::{self, ids::*};
    use backstage_core::sound::Sound;
    use backstage_core::time::Time;
    use backstage_core::validate::ValidationError;

    const NEW: NodeId = NodeId::from_raw(0x00ee_0001);

    fn key(secs: (i64, i64), v: f32) -> Key {
        Key::new(Time::from_ratio(secs.0, secs.1), Value::Number(v), Ease::Linear)
    }

    /// Applies `command` to the sample and checks the round trip: the result
    /// is valid, the inverse restores the sample exactly, and the inverse's
    /// inverse (redo) gets the edited project back. Returns the edited
    /// project and the inverse.
    fn round_trip(command: Command) -> (Project, Command) {
        round_trip_on(sample::bounce(), command)
    }

    /// `round_trip` on another project.
    fn round_trip_on(original: Project, command: Command) -> (Project, Command) {
        let mut p = original.clone();
        let inverse = command.apply(&mut p).unwrap_or_else(|e| panic!("{command:?} failed: {e}"));
        p.validate().unwrap();
        let edited = p.clone();
        let redo = inverse.apply(&mut p).unwrap();
        assert_eq!(p, original, "undo didn't restore the project");
        redo.apply(&mut p).unwrap();
        assert_eq!(p, edited, "redo didn't restore the edit");
        (edited, inverse)
    }

    /// Applies `command` to the sample, expects it to fail, and checks the
    /// project is untouched.
    fn fails(command: Command) -> E {
        fails_on(sample::bounce(), command)
    }

    /// `fails` on another project.
    fn fails_on(original: Project, command: Command) -> E {
        let mut p = original.clone();
        let err = command.apply(&mut p).expect_err("expected the command to fail");
        assert_eq!(p, original, "a failed command changed the project");
        err
    }

    fn bounce_y(p: &Project) -> &Track {
        p.compositions[&BALL].animations[&BALL_BOUNCE].track(BALL_BODY, Property::Y).unwrap()
    }

    #[test]
    fn set_rest() {
        let rest = Props::at(1.0, 2.0);
        let (p, inverse) = round_trip(SetRest { comp: STAGE, node: GROUND, rest });
        assert_eq!(p.compositions[&STAGE].nodes[&GROUND].rest, rest);
        assert!(matches!(inverse, SetRest { node: GROUND, .. }));
    }

    #[test]
    fn set_key_replaces_inserts_or_creates_a_track() {
        let at = |p: &Project| bounce_y(p).keys[0].at;
        let original = sample::bounce();

        let replaced = Key { value: Value::Number(-5.0), ..bounce_y(&original).keys[0] };
        let cmd =
            SetKey { comp: BALL, anim: BALL_BOUNCE, node: BALL_BODY, property: Property::Y, key: replaced };
        let (p, inverse) = round_trip(cmd);
        assert_eq!(bounce_y(&p).keys[0], replaced);
        assert_eq!(bounce_y(&p).keys.len(), bounce_y(&original).keys.len());
        assert!(matches!(inverse, SetKey { .. }));

        let between = key((1, 100), 3.0);
        assert!(between.at > at(&original) && between.at < bounce_y(&original).keys[1].at);
        let cmd =
            SetKey { comp: BALL, anim: BALL_BOUNCE, node: BALL_BODY, property: Property::Y, key: between };
        let (p, inverse) = round_trip(cmd);
        assert_eq!(bounce_y(&p).keys[1], between);
        assert!(matches!(inverse, RemoveKey { .. }));

        let cmd =
            SetKey { comp: BALL, anim: BALL_BOUNCE, node: BALL_BODY, property: Property::X, key: between };
        let (p, inverse) = round_trip(cmd);
        let tracks = &p.compositions[&BALL].animations[&BALL_BOUNCE].tracks;
        assert_eq!(tracks.last().unwrap().property, Property::X);
        assert!(matches!(inverse, RemoveTrack { property: Property::X, .. }));
    }

    #[test]
    fn remove_key_and_last_key_removes_the_track() {
        let original = sample::bounce();
        let at = bounce_y(&original).keys[1].at;
        let (p, inverse) = round_trip(RemoveKey {
            comp: BALL,
            anim: BALL_BOUNCE,
            node: BALL_BODY,
            property: Property::Y,
            at,
        });
        assert_eq!(bounce_y(&p).keys.len(), bounce_y(&original).keys.len() - 1);
        assert!(matches!(inverse, SetKey { .. }));

        // Remove every key but one, then the last one.
        let mut p = original.clone();
        let keys = bounce_y(&original).keys.clone();
        for k in &keys[1..] {
            RemoveKey { comp: BALL, anim: BALL_BOUNCE, node: BALL_BODY, property: Property::Y, at: k.at }
                .apply(&mut p)
                .unwrap();
        }
        let last = RemoveKey {
            comp: BALL,
            anim: BALL_BOUNCE,
            node: BALL_BODY,
            property: Property::Y,
            at: keys[0].at,
        };
        let before = p.clone();
        let inverse = last.apply(&mut p).unwrap();
        assert!(p.compositions[&BALL].animations[&BALL_BOUNCE].track(BALL_BODY, Property::Y).is_none());
        assert!(matches!(inverse, InsertTrack { index: 0, .. }));
        inverse.apply(&mut p).unwrap();
        assert_eq!(p, before);
    }

    #[test]
    fn insert_and_remove_track() {
        let (p, inverse) = round_trip(RemoveTrack {
            comp: BALL,
            anim: BALL_SQUASH,
            node: BALL_BODY,
            property: Property::ScaleX,
        });
        assert!(p.compositions[&BALL].animations[&BALL_SQUASH].track(BALL_BODY, Property::ScaleX).is_none());
        assert!(matches!(inverse, InsertTrack { .. }));

        let track = Track { node: BALL_BODY, property: Property::Rotation, keys: vec![key((0, 1), 45.0)] };
        let (p, _) =
            round_trip(InsertTrack { comp: BALL, anim: BALL_SQUASH, index: 0, track: track.clone() });
        assert_eq!(p.compositions[&BALL].animations[&BALL_SQUASH].tracks[0], track);
    }

    #[test]
    fn add_node() {
        let node = Node::new("new", NodeKind::Group).with_rest(Props::at(5.0, 5.0));
        let (p, inverse) =
            round_trip(AddNode { comp: STAGE, parent: STAGE_ROOT, index: 1, id: NEW, node: Box::new(node) });
        let stage = &p.compositions[&STAGE];
        assert_eq!(stage.nodes[&STAGE_ROOT].children[1], NEW);
        assert_eq!(stage.nodes[&NEW].name, "new");
        assert_eq!(inverse, RemoveNode { comp: STAGE, node: NEW });
    }

    #[test]
    fn remove_node_takes_its_subtree_and_tracks() {
        // BALL_BODY is keyed by three tracks across two animations.
        let (p, inverse) = round_trip(RemoveNode { comp: BALL, node: BALL_BODY });
        let ball = &p.compositions[&BALL];
        assert!(!ball.nodes.contains_key(&BALL_BODY));
        assert!(ball.animations.values().all(|a| a.tracks.is_empty()));
        let Batch(restore) = inverse else { panic!("expected a batch, got {inverse:?}") };
        assert_eq!(restore.len(), 4, "one AddNode and three InsertTracks");

        // A group with a child: add one under GROUND, then remove GROUND.
        let mut p = sample::bounce();
        AddNode {
            comp: STAGE,
            parent: GROUND,
            index: 0,
            id: NEW,
            node: Box::new(Node::new("child", NodeKind::Group)),
        }
        .apply(&mut p)
        .unwrap();
        let before = p.clone();
        let inverse = RemoveNode { comp: STAGE, node: GROUND }.apply(&mut p).unwrap();
        assert!(!p.compositions[&STAGE].nodes.contains_key(&NEW));
        inverse.apply(&mut p).unwrap();
        assert_eq!(p, before);
    }

    #[test]
    fn move_node_reorders_and_reparents() {
        let children = |p: &Project, n| p.compositions[&STAGE].nodes[&n].children.clone();
        // STAGE_ROOT's children are [GROUND, EYES, FREE_BALL, SYNCED_BALL].
        let (p, inverse) = round_trip(MoveNode { comp: STAGE, node: GROUND, parent: STAGE_ROOT, index: 3 });
        assert_eq!(children(&p, STAGE_ROOT), vec![EYES, FREE_BALL, SYNCED_BALL, GROUND]);
        assert_eq!(inverse, MoveNode { comp: STAGE, node: GROUND, parent: STAGE_ROOT, index: 0 });

        let (p, _) = round_trip(MoveNode { comp: STAGE, node: EYES, parent: GROUND, index: 0 });
        assert_eq!(children(&p, GROUND), vec![EYES]);
        assert_eq!(children(&p, STAGE_ROOT), vec![GROUND, FREE_BALL, SYNCED_BALL]);
    }

    #[test]
    fn renames_timing_and_settings() {
        let (p, _) = round_trip(RenameNode { comp: STAGE, node: GROUND, name: "floor".into() });
        assert_eq!(p.compositions[&STAGE].nodes[&GROUND].name, "floor");

        let flags = NodeFlags { hidden: true, outline: true, ..NodeFlags::default() };
        let (p, inverse) = round_trip(SetNodeFlags { comp: STAGE, node: GROUND, flags });
        assert_eq!(p.compositions[&STAGE].nodes[&GROUND].editor, flags);
        assert_eq!(inverse, SetNodeFlags { comp: STAGE, node: GROUND, flags: NodeFlags::default() });

        let tags = vec!["solid".to_owned(), "floor".to_owned()];
        let (p, inverse) = round_trip(SetNodeTags { comp: STAGE, node: GROUND, tags: tags.clone() });
        assert_eq!(p.compositions[&STAGE].nodes[&GROUND].tags, tags);
        assert_eq!(inverse, SetNodeTags { comp: STAGE, node: GROUND, tags: Vec::new() });

        let (p, _) = round_trip(RenameAnimation { comp: BALL, anim: BALL_BOUNCE, name: "hop".into() });
        assert_eq!(p.compositions[&BALL].animations[&BALL_BOUNCE].name, "hop");

        let (p, _) = round_trip(SetAnimationTiming {
            comp: BALL,
            anim: BALL_BOUNCE,
            duration: Time::from_secs(2),
            looping: LoopMode::PingPong,
            step: Some(Time::from_ratio(1, 12)),
        });
        let a = &p.compositions[&BALL].animations[&BALL_BOUNCE];
        assert_eq!(
            (a.duration, a.looping, a.step),
            (Time::from_secs(2), LoopMode::PingPong, Some(Time::from_ratio(1, 12)))
        );

        let settings = ProjectSettings {
            stage_width: 320,
            stage_height: 180,
            background: Color::BLACK,
            pixel_art: true,
            tick_rate: 30,
            lighting: Some(backstage_core::Lighting {
                bloom: Some(backstage_core::Bloom::default()),
                ..backstage_core::Lighting::new(Color::rgb8(20, 20, 40))
            }),
        };
        let (p, _) = round_trip(SetSettings(settings));
        assert_eq!(p.settings, settings);
    }

    #[test]
    fn publish_settings_round_trip() {
        let publish = PublishSettings { title: "Bounce!".into(), output: Some("out/bounce.bs2m".into()) };
        let (p, inverse) = round_trip(SetPublishSettings(publish.clone()));
        assert_eq!(p.publish, publish);
        assert_eq!(inverse, SetPublishSettings(PublishSettings::default()));
    }

    #[test]
    fn batches_apply_in_order_and_undo_in_reverse() {
        let (p, inverse) = round_trip(Batch(vec![
            AddNode {
                comp: STAGE,
                parent: STAGE_ROOT,
                index: 0,
                id: NEW,
                node: Box::new(Node::new("n", NodeKind::Group)),
            },
            RenameNode { comp: STAGE, node: NEW, name: "renamed".into() },
            MoveNode { comp: STAGE, node: NEW, parent: GROUND, index: 0 },
        ]));
        assert_eq!(p.compositions[&STAGE].nodes[&NEW].name, "renamed");
        let Batch(inverses) = inverse else { panic!() };
        assert!(matches!(inverses[0], MoveNode { .. }));
        assert!(matches!(inverses[2], RemoveNode { .. }));
    }

    #[test]
    fn a_failing_batch_changes_nothing() {
        let err = fails(Batch(vec![
            RenameNode { comp: STAGE, node: GROUND, name: "floor".into() },
            AddNode {
                comp: STAGE,
                parent: STAGE_ROOT,
                index: 0,
                id: NEW,
                node: Box::new(Node::new("n", NodeKind::Group)),
            },
            RemoveNode { comp: STAGE, node: STAGE_ROOT },
        ]));
        assert!(matches!(err, E::InBatch { index: 2, ref source } if matches!(**source, E::RootNode { .. })));
    }

    #[test]
    fn lookups_that_fail() {
        let nowhere = CompId::from_raw(1);
        let missing = NodeId::from_raw(1);
        let no_anim = AnimId::from_raw(1);
        let y = Property::Y;
        let k = key((0, 1), 0.0);

        assert!(matches!(
            fails(RenameNode { comp: nowhere, node: GROUND, name: "x".into() }),
            E::MissingComposition(_)
        ));
        assert!(matches!(
            fails(SetRest { comp: STAGE, node: missing, rest: Props::default() }),
            E::MissingNode { .. }
        ));
        assert!(matches!(
            fails(SetNodeFlags { comp: STAGE, node: missing, flags: NodeFlags::default() }),
            E::MissingNode { .. }
        ));
        assert!(matches!(
            fails(SetNodeTags { comp: nowhere, node: GROUND, tags: vec!["solid".into()] }),
            E::MissingComposition(_)
        ));
        assert!(matches!(
            fails(SetNodeTags { comp: STAGE, node: missing, tags: vec!["solid".into()] }),
            E::MissingNode { .. }
        ));
        assert!(matches!(
            fails(SetNodeTags { comp: STAGE, node: GROUND, tags: vec![String::new()] }),
            E::Invalid(ref errors) if matches!(errors.as_slice(), [ValidationError::BadTag { .. }])
        ));
        assert!(matches!(
            fails(SetNodeTags { comp: STAGE, node: GROUND, tags: vec![" solid ".into()] }),
            E::Invalid(ref errors) if matches!(errors.as_slice(), [ValidationError::BadTag { .. }])
        ));
        assert!(matches!(
            fails(SetNodeTags { comp: STAGE, node: GROUND, tags: vec!["solid".into(), "solid".into()] }),
            E::Invalid(ref errors) if matches!(errors.as_slice(), [ValidationError::DuplicateTag { .. }])
        ));
        assert!(matches!(
            fails(SetKey { comp: BALL, anim: BALL_BOUNCE, node: missing, property: y, key: k }),
            E::MissingNode { .. }
        ));
        assert!(matches!(
            fails(SetKey { comp: BALL, anim: no_anim, node: BALL_BODY, property: y, key: k }),
            E::MissingAnimation { .. }
        ));
        assert!(matches!(
            fails(RemoveKey {
                comp: BALL,
                anim: BALL_BOUNCE,
                node: BALL_BODY,
                property: Property::X,
                at: Time::ZERO
            }),
            E::MissingTrack { .. }
        ));
        assert!(matches!(
            fails(RemoveKey {
                comp: BALL,
                anim: BALL_BOUNCE,
                node: BALL_BODY,
                property: y,
                at: Time::from_flicks(7)
            }),
            E::MissingKey { .. }
        ));
        assert!(matches!(
            fails(RemoveTrack { comp: BALL, anim: BALL_BOUNCE, node: BALL_BODY, property: Property::X }),
            E::MissingTrack { .. }
        ));
        let track = bounce_y(&sample::bounce()).clone();
        assert!(matches!(
            fails(InsertTrack { comp: BALL, anim: BALL_BOUNCE, index: 0, track: track.clone() }),
            E::TrackExists { .. }
        ));
        let track = Track { property: Property::X, ..track };
        assert!(matches!(
            fails(InsertTrack { comp: BALL, anim: BALL_BOUNCE, index: 5, track }),
            E::IndexOutOfRange { index: 5, len: 1 }
        ));
        assert!(matches!(
            fails(RenameAnimation { comp: BALL, anim: no_anim, name: "x".into() }),
            E::MissingAnimation { .. }
        ));
    }

    #[test]
    fn animations_are_added_removed_and_made_the_default() {
        let id = AnimId::from_raw(0xa1);
        let new = Animation::new("hop", Time::from_secs(1), LoopMode::Once);
        let (p, inverse) = round_trip(AddAnimation { comp: BALL, id, animation: Box::new(new.clone()) });
        assert_eq!(p.compositions[&BALL].animations[&id], new);
        assert_eq!(inverse, RemoveAnimation { comp: BALL, anim: id });
        round_trip_on(p, RemoveAnimation { comp: BALL, anim: id });

        // Markers and tracks come back too.
        let clear = SetDefaultAnimation { comp: STAGE, anim: None };
        let remove = RemoveAnimation { comp: STAGE, anim: STAGE_MAIN };
        let (p, _) = round_trip(Batch(vec![clear, remove]));
        assert!(p.compositions[&STAGE].animations.is_empty());

        for anim in [Some(BALL_SQUASH), None] {
            let (p, _) = round_trip(SetDefaultAnimation { comp: BALL, anim });
            assert_eq!(p.compositions[&BALL].default_animation, anim);
        }
    }

    #[test]
    fn animations_that_cant_be_added_or_removed() {
        let new = |duration| Box::new(Animation::new("hop", duration, LoopMode::Once));
        let id = AnimId::from_raw(0xa1);
        assert!(matches!(
            fails(AddAnimation { comp: BALL, id: BALL_SQUASH, animation: new(Time::from_secs(1)) }),
            E::AnimationExists { .. }
        ));
        assert!(matches!(fails(AddAnimation { comp: BALL, id, animation: new(Time::ZERO) }), E::Invalid(_)));
        assert!(matches!(fails(RemoveAnimation { comp: BALL, anim: id }), E::MissingAnimation { .. }));
        assert!(matches!(
            fails(SetDefaultAnimation { comp: BALL, anim: Some(STAGE_MAIN) }),
            E::MissingAnimation { .. }
        ));
        let in_use = |p, anim| match fails_on(p, RemoveAnimation { comp: BALL, anim }) {
            E::AnimationInUse { by, .. } => by,
            e => panic!("expected in use, got {e}"),
        };
        assert!(in_use(sample::bounce(), BALL_BOUNCE).contains("default"));
        // A free ball starts with one, and the synced one plays the other,
        // default or not.
        let mut p = sample::bounce();
        p.compositions.get_mut(&BALL).unwrap().default_animation = None;
        let free = p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap();
        let NodeKind::Instance(i) = &mut free.kind else { panic!("an instance") };
        i.time = TimeMode::Free { animation: Some(BALL_SQUASH) };
        assert!(in_use(p.clone(), BALL_BOUNCE).contains(&SYNCED_BALL.to_string()));
        assert!(in_use(p, BALL_SQUASH).contains(&FREE_BALL.to_string()));
    }

    #[test]
    fn structural_edits_that_fail() {
        let group = || Box::new(Node::new("n", NodeKind::Group));
        assert!(matches!(
            fails(AddNode { comp: STAGE, parent: STAGE_ROOT, index: 0, id: GROUND, node: group() }),
            E::NodeExists { .. }
        ));
        assert!(matches!(
            fails(AddNode {
                comp: STAGE,
                parent: STAGE_ROOT,
                index: 0,
                id: NEW,
                node: Box::new(group().with_children(vec![GROUND]))
            }),
            E::NodeHasChildren { .. }
        ));
        assert!(matches!(
            fails(AddNode { comp: STAGE, parent: STAGE_ROOT, index: 5, id: NEW, node: group() }),
            E::IndexOutOfRange { index: 5, len: 4 }
        ));
        assert!(matches!(fails(RemoveNode { comp: STAGE, node: STAGE_ROOT }), E::RootNode { .. }));
        assert!(matches!(fails(RemoveNode { comp: STAGE, node: NEW }), E::MissingNode { .. }));
        assert!(matches!(
            fails(MoveNode { comp: STAGE, node: STAGE_ROOT, parent: GROUND, index: 0 }),
            E::RootNode { .. }
        ));
        assert!(matches!(
            fails(MoveNode { comp: STAGE, node: GROUND, parent: GROUND, index: 0 }),
            E::MoveIntoOwnSubtree { .. }
        ));
        // Moving within the same parent: the node itself doesn't count.
        assert!(matches!(
            fails(MoveNode { comp: STAGE, node: GROUND, parent: STAGE_ROOT, index: 4 }),
            E::IndexOutOfRange { index: 4, len: 3 }
        ));
    }

    #[test]
    fn edits_that_would_make_the_project_invalid() {
        let invalid = |err: E, pred: fn(&ValidationError) -> bool| match err {
            E::Invalid(errors) => assert!(errors.iter().any(pred), "{errors:?}"),
            other => panic!("expected Invalid, got {other:?}"),
        };
        // Wrong value kind.
        let bad = Key::new(Time::ZERO, Value::Bool(true), Ease::Linear);
        invalid(
            fails(SetKey { comp: BALL, anim: BALL_BOUNCE, node: BALL_BODY, property: Property::Y, key: bad }),
            |e| matches!(e, ValidationError::WrongValueKind { .. }),
        );
        // Key past the end.
        invalid(
            fails(SetKey {
                comp: BALL,
                anim: BALL_BOUNCE,
                node: BALL_BODY,
                property: Property::Y,
                key: key((5, 1), 0.0),
            }),
            |e| matches!(e, ValidationError::KeyOutOfRange { .. }),
        );
        // Shortening an animation strands its keys.
        invalid(
            fails(SetAnimationTiming {
                comp: BALL,
                anim: BALL_BOUNCE,
                duration: Time::from_ratio(1, 10),
                looping: LoopMode::Loop,
                step: None,
            }),
            |e| matches!(e, ValidationError::KeyOutOfRange { .. }),
        );
        // A composition that contains itself.
        let instance = NodeKind::Instance(Instance::new(STAGE, TimeMode::Free { animation: None }));
        invalid(
            fails(AddNode {
                comp: BALL,
                parent: BALL_ROOT,
                index: 0,
                id: NEW,
                node: Box::new(Node::new("loop", instance)),
            }),
            |e| matches!(e, ValidationError::RecursiveComposition(_)),
        );
        // A flipbook drawing that doesn't exist.
        invalid(
            fails(SetRest {
                comp: BLINKER,
                node: BLINKER_EYE,
                rest: Props { drawing: 99, ..Props::default() },
            }),
            |e| matches!(e, ValidationError::DrawingOutOfRange { .. }),
        );
        // Tick rates that don't divide a second into whole flicks.
        invalid(fails(SetSettings(ProjectSettings { tick_rate: 0, ..ProjectSettings::default() })), |e| {
            matches!(e, ValidationError::BadTickRate(0))
        });
        invalid(fails(SetSettings(ProjectSettings { tick_rate: 11, ..ProjectSettings::default() })), |e| {
            matches!(e, ValidationError::BadTickRate(11))
        });
    }

    #[test]
    fn errors_render_readably() {
        let text = fails(Batch(vec![RemoveNode { comp: STAGE, node: STAGE_ROOT }])).to_string();
        assert!(text.contains("batch") && text.contains("root node"), "{text}");
    }

    const NEW_COMP: CompId = CompId::from_raw(0xc0de_0001);
    const NEW_COMP_ROOT: NodeId = NodeId::from_raw(0xc0de_1000);
    const FONT: AssetId = AssetId::from_raw(0xf0_0001);
    const CLIP: AssetId = AssetId::from_raw(0xf0_0002);

    fn new_comp() -> Composition {
        Composition::new(NEW_COMP, "New", NEW_COMP_ROOT)
    }

    fn asset(path: &str, kind: AssetKind) -> Asset {
        Asset { name: path.into(), path: path.into(), kind }
    }

    /// The sample with a font and a sound file declared, and nothing using
    /// them.
    fn with_assets() -> Project {
        let mut p = sample::bounce();
        p.assets.insert(FONT, asset("assets/a.ttf", AssetKind::Font));
        p.assets.insert(CLIP, asset("assets/hit.wav", AssetKind::Audio));
        p
    }

    #[test]
    fn add_and_remove_a_composition() {
        let (p, inverse) = round_trip(AddComposition(Box::new(new_comp())));
        assert_eq!(p.compositions[&NEW_COMP], new_comp());
        assert_eq!(inverse, RemoveComposition(NEW_COMP));

        let (named, inverse) =
            round_trip_on(p.clone(), RenameComposition { comp: NEW_COMP, name: "Brick".into() });
        assert_eq!(named.compositions[&NEW_COMP].name, "Brick");
        assert_eq!(inverse, RenameComposition { comp: NEW_COMP, name: new_comp().name });

        let (p, inverse) = round_trip_on(p, RemoveComposition(NEW_COMP));
        assert!(!p.compositions.contains_key(&NEW_COMP));
        assert_eq!(inverse, AddComposition(Box::new(new_comp())));

        // A composition keeps its animations and its contents when removed.
        let mut p = sample::bounce();
        p.compositions.get_mut(&STAGE).unwrap().nodes.retain(|&id, _| id != EYES);
        p.compositions
            .get_mut(&STAGE)
            .unwrap()
            .nodes
            .get_mut(&STAGE_ROOT)
            .unwrap()
            .children
            .retain(|&id| id != EYES);
        p.validate().unwrap();
        let blinker = p.compositions[&BLINKER].clone();
        let (_, inverse) = round_trip_on(p, RemoveComposition(BLINKER));
        assert_eq!(inverse, AddComposition(Box::new(blinker)));
    }

    #[test]
    fn compositions_that_cant_be_added_or_removed() {
        let mut stage = new_comp();
        stage.id = STAGE;
        assert_eq!(fails(AddComposition(Box::new(stage))), E::CompositionExists(STAGE));
        let mut rootless = new_comp();
        rootless.nodes.clear();
        assert!(matches!(fails(AddComposition(Box::new(rootless))), E::Invalid(_)));

        assert_eq!(fails(RemoveComposition(NEW_COMP)), E::MissingComposition(NEW_COMP));
        let rename = RenameComposition { comp: NEW_COMP, name: "x".into() };
        assert_eq!(fails(rename), E::MissingComposition(NEW_COMP));
        let in_use = |e: E| match e {
            E::CompositionInUse { by, .. } => by,
            e => panic!("expected in use, got {e}"),
        };
        assert!(in_use(fails_on(sample::scenes(), RemoveComposition(TITLE))).contains("scene \"Title\""));
        assert!(in_use(fails(RemoveComposition(BLINKER))).contains(&EYES.to_string()));
        // The stage is the start scene's and nobody's instance.
        assert!(in_use(fails(RemoveComposition(STAGE))).contains("scene"));
    }

    #[test]
    fn add_and_remove_an_asset() {
        let font = asset("assets/fonts/b.ttf", AssetKind::Font);
        let id = AssetId::from_raw(0xf0_0003);
        let (p, inverse) = round_trip(AddAsset { id, asset: font.clone() });
        assert_eq!(p.assets[&id], font);
        assert_eq!(inverse, RemoveAsset(id));
        let (p, inverse) = round_trip_on(p, RemoveAsset(id));
        assert!(p.assets.is_empty());
        assert_eq!(inverse, AddAsset { id, asset: font });
    }

    #[test]
    fn assets_that_cant_be_added_or_removed() {
        let id = AssetId::from_raw(0xf0_0003);
        let add = |path: &str| AddAsset { id, asset: asset(path, AssetKind::Bitmap) };
        assert_eq!(
            fails_on(with_assets(), AddAsset { id: FONT, asset: asset("x.ttf", AssetKind::Font) }),
            E::AssetExists(FONT)
        );
        // On Windows a `\` is a separator, so that path is inside there.
        let backslash = if cfg!(windows) { "../a.png" } else { r"assets\a.png" };
        for outside in ["", "../a.png", "/tmp/a.png", "assets/../../a.png", backslash, "C:/a.png", "c:a.png"]
        {
            assert!(matches!(fails(add(outside)), E::AssetPath { .. }), "{outside:?}");
        }
        assert!(matches!(
            fails_on(with_assets(), add("assets/a.ttf")),
            E::AssetPathTaken { other: FONT, .. }
        ));
        assert_eq!(fails(RemoveAsset(FONT)), E::MissingAsset(FONT));

        let in_use = |p: Project, asset: AssetId| match fails_on(p, RemoveAsset(asset)) {
            E::AssetInUse { by, .. } => by,
            e => panic!("expected in use, got {e}"),
        };
        let mut p = with_assets();
        let text = Text::new("hi", FONT, 12.0, Color::BLACK);
        p.compositions.get_mut(&STAGE).unwrap().nodes.insert(NEW, Node::new("label", NodeKind::Text(text)));
        p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&STAGE_ROOT).unwrap().children.push(NEW);
        p.validate().unwrap();
        assert!(in_use(p, FONT).contains(&NEW.to_string()));

        let mut p = with_assets();
        p.assets.insert(id, asset("assets/a.png", AssetKind::Bitmap));
        p.compositions.get_mut(&BALL).unwrap().nodes.insert(NEW, Node::new("pic", NodeKind::Bitmap(id)));
        p.compositions.get_mut(&BALL).unwrap().nodes.get_mut(&BALL_ROOT).unwrap().children.push(NEW);
        p.validate().unwrap();
        assert!(in_use(p, id).contains(&NEW.to_string()));

        let mut p = with_assets();
        let svg = AssetId::from_raw(0xf0_0004);
        p.assets.insert(svg, asset("sources/art.svg", AssetKind::Svg));
        p.compositions.get_mut(&BALL).unwrap().source = Some(svg);
        p.validate().unwrap();
        assert!(in_use(p, svg).contains("imported from it"));

        let mut p = with_assets();
        let sound = SoundId::from_raw(1);
        p.sounds.insert(sound, Sound::file("hit", CLIP));
        p.validate().unwrap();
        assert_eq!(in_use(p, CLIP), format!("sound {sound}"));
    }

    /// Partway through, the batch shows an asset that isn't there.
    #[test]
    fn a_batch_that_breaks_a_reference_on_the_way_is_undone() {
        let id = AssetId::from_raw(0xf0_0003);
        let picture = asset("assets/a.png", AssetKind::Bitmap);
        let node = Box::new(Node::new("pic", NodeKind::Bitmap(id)));
        let add_node = AddNode { comp: BALL, parent: BALL_ROOT, index: 0, id: NEW, node };
        let mut original = with_assets();
        original.assets.insert(id, picture.clone());
        original.validate().unwrap();

        let replaced = Batch(vec![RemoveAsset(id), add_node.clone(), AddAsset { id, asset: picture }]);
        let mut p = original.clone();
        let inverse = replaced.apply(&mut p).unwrap();
        let after = p.clone();
        let redo = inverse.revert(&mut p).unwrap();
        assert_eq!(p, original);
        redo.revert(&mut p).unwrap();
        assert_eq!(p, after);

        // One that fails at the end is taken back too.
        let Batch(mut commands) = replaced else { unreachable!() };
        commands.push(RenameNode { comp: BALL, node: NodeId::from_raw(0xdead), name: "x".into() });
        let mut p = original.clone();
        assert!(matches!(Batch(commands).apply(&mut p), Err(E::InBatch { index: 3, .. })));
        assert_eq!(p, original);

        // New edits still can't remove what's in use.
        assert!(matches!(fails_on(after, RemoveAsset(id)), E::AssetInUse { .. }));
    }

    #[test]
    fn tracks_need_their_node() {
        let track = Track { node: NEW, property: Property::X, keys: vec![key((0, 1), 1.0)] };
        let missing = E::MissingNode { comp: BALL, node: NEW };
        let insert = InsertTrack { comp: BALL, anim: BALL_BOUNCE, index: 0, track: track.clone() };
        assert_eq!(fails(insert), missing);
        let mut animation = Animation::new("a", Time::from_secs(1), LoopMode::Once);
        animation.tracks = vec![track];
        let id = AnimId::from_raw(0xa1);
        assert_eq!(fails(AddAnimation { comp: BALL, id, animation: Box::new(animation) }), missing);
    }

    #[test]
    fn added_assets_look_inside_batches() {
        let a = |raw| AddAsset { id: AssetId::from_raw(raw), asset: asset("a", AssetKind::Font) };
        let cmd = Batch(vec![a(1), RemoveAsset(AssetId::from_raw(9)), Batch(vec![a(2)])]);
        assert_eq!(cmd.added_assets(), [AssetId::from_raw(1), AssetId::from_raw(2)]);
        assert!(RemoveAsset(AssetId::from_raw(1)).added_assets().is_empty());
    }

    mod random_edits {
        use super::*;
        use crate::test_util::{cases, pick, seed};
        use backstage_core::AssetFiles;
        use backstage_core::movie::{publish, read_movie, strip_for_publishing};
        use proptest::prelude::*;

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(cases(128)))]

            /// Any sequence of edits keeps the project valid, failed edits
            /// change nothing, and applying the inverses in reverse gets the
            /// original back exactly.
            #[test]
            fn edits_keep_the_project_valid_and_undo_exactly(
                seeds in proptest::collection::vec((seed(), any::<bool>()), 1..40)
            ) {
                let original = sample::bounce();
                let mut p = original.clone();
                let mut inverses = Vec::new();
                let mut pending = Vec::new();
                for (seed, flush) in seeds {
                    // Group some edits into batches.
                    pending.push(pick(&p, &seed));
                    if !flush {
                        continue;
                    }
                    let cmd = Command::batch(std::mem::take(&mut pending));
                    let before = p.clone();
                    match cmd.apply(&mut p) {
                        Ok(inverse) => inverses.push(inverse),
                        Err(_) => prop_assert_eq!(&p, &before),
                    }
                    prop_assert!(p.validate().is_ok(), "{:?}", p.validate());
                }
                // And their inverses in turn redo it all.
                let edited = p.clone();
                let mut redos = Vec::new();
                for inverse in inverses.iter().rev() {
                    redos.push(inverse.revert(&mut p).unwrap());
                }
                prop_assert_eq!(&p, &original);
                for redo in redos.iter().rev() {
                    redo.revert(&mut p).unwrap();
                }
                prop_assert_eq!(p, edited);
            }
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(cases(32)))]

            /// Whatever editing leads to, it publishes and reads back.
            #[test]
            fn edited_projects_round_trip(seeds in proptest::collection::vec(seed(), 1..30)) {
                let mut project = sample::bounce();
                for seed in seeds {
                    let _ = pick(&project, &seed).apply(&mut project);
                }
                // Assets added along the way carry some bytes, as the editor's do.
                let mut files = AssetFiles::new();
                for &id in project.assets.keys() {
                    files.insert(id, &b"bytes"[..]);
                }
                let movie = publish(&project, &files).unwrap();
                let read = read_movie(&movie).unwrap();
                prop_assert_eq!(read.project, strip_for_publishing(&project));
                // Sources stay behind.
                let shipped: AssetFiles = files
                    .iter()
                    .filter(|(id, _)| project.assets[id].kind.ships())
                    .map(|(id, bytes)| (id, bytes.to_vec()))
                    .collect();
                prop_assert_eq!(read.files, shipped);
            }
        }
    }

    #[test]
    fn set_node_kind_replaces_art_but_not_its_kind() {
        let p = sample::lit();
        let NodeKind::Shape(mut ground) = p.compositions[&STAGE].nodes[&GROUND].kind.clone() else {
            panic!()
        };
        let old = ground.clone();
        ground.paths[0].material = Some(GLASS);
        ground.relief.clear();
        let kind = Box::new(NodeKind::Shape(ground.clone()));
        let (after, inverse) = round_trip_on(p, SetNodeKind { comp: STAGE, node: GROUND, kind });
        assert_eq!(after.compositions[&STAGE].nodes[&GROUND].kind, NodeKind::Shape(ground));
        assert_eq!(inverse, SetNodeKind { comp: STAGE, node: GROUND, kind: Box::new(NodeKind::Shape(old)) });

        let group = Box::new(NodeKind::Group);
        assert_eq!(
            fails_on(sample::lit(), SetNodeKind { comp: STAGE, node: GROUND, kind: group.clone() }),
            E::KindChange { comp: STAGE, node: GROUND }
        );
        assert_eq!(
            fails_on(sample::lit(), SetNodeKind { comp: STAGE, node: NodeId::from_raw(0xdead), kind: group }),
            E::MissingNode { comp: STAGE, node: NodeId::from_raw(0xdead) }
        );
        // A material the palette doesn't have.
        let NodeKind::Shape(mut ground) = sample::lit().compositions[&STAGE].nodes[&GROUND].kind.clone()
        else {
            panic!()
        };
        ground.paths[0].material = Some(MaterialId::from_raw(0xbad));
        let kind = Box::new(NodeKind::Shape(ground));
        assert!(matches!(
            fails_on(sample::lit(), SetNodeKind { comp: STAGE, node: GROUND, kind }),
            E::Invalid(errors) if matches!(errors[..], [ValidationError::MissingMaterial { .. }])
        ));
    }

    #[test]
    fn set_material_adds_replaces_and_removes() {
        let id = MaterialId::from_raw(0x9100_00ff);
        let chrome = Material::glossy("chrome", 2.0, 80.0);
        let (p, inverse) = round_trip_on(sample::lit(), SetMaterial { id, material: Some(chrome.clone()) });
        assert_eq!(p.materials[&id], chrome);
        assert_eq!(inverse, SetMaterial { id, material: None });

        let brighter = Material::emissive("glow", 4.0);
        let old = p.materials[&GLOW].clone();
        let (p, inverse) = round_trip_on(p, SetMaterial { id: GLOW, material: Some(brighter.clone()) });
        assert_eq!(p.materials[&GLOW], brighter);
        assert_eq!(inverse, SetMaterial { id: GLOW, material: Some(old) });

        let (p, inverse) = round_trip_on(p, SetMaterial { id, material: None });
        assert!(!p.materials.contains_key(&id));
        assert_eq!(inverse, SetMaterial { id, material: Some(chrome) });
    }

    #[test]
    fn materials_that_cant_be_set_or_removed() {
        let missing = MaterialId::from_raw(0x9100_00ff);
        assert_eq!(
            fails_on(sample::lit(), SetMaterial { id: missing, material: None }),
            E::MissingMaterial(missing)
        );
        match fails_on(sample::lit(), SetMaterial { id: GLASS, material: None }) {
            E::MaterialInUse { material, by } => {
                assert_eq!(material, GLASS);
                assert!(by.contains("node"), "{by}");
            }
            e => panic!("expected in use, got {e}"),
        }
        let bad = Material::glossy("bad", -1.0, 30.0);
        assert!(matches!(
            fails_on(sample::lit(), SetMaterial { id: missing, material: Some(bad) }),
            E::Invalid(errors) if errors == [ValidationError::BadMaterial(missing)]
        ));
        // Text paints with a material too.
        let mut p = sample::lit();
        let text = Text { material: Some(GLOW), ..Text::new("hi", FONT, 12.0, Color::WHITE) };
        p.assets.insert(FONT, asset("assets/a.ttf", AssetKind::Font));
        let id = NodeId::from_raw(0x7e47);
        p.compositions.get_mut(&BALL).unwrap().nodes.insert(id, Node::new("t", NodeKind::Text(text)));
        p.compositions.get_mut(&BALL).unwrap().nodes.get_mut(&BALL_ROOT).unwrap().children.push(id);
        for c in p.compositions.values_mut() {
            for n in c.nodes.values_mut() {
                if let NodeKind::Shape(s) = &mut n.kind {
                    s.paths.iter_mut().for_each(|path| path.material = None);
                }
            }
        }
        p.validate().unwrap();
        assert!(
            matches!(fails_on(p, SetMaterial { id: GLOW, material: None }), E::MaterialInUse { by, .. } if by.contains(&id.to_string()))
        );
    }

    #[test]
    fn set_scene_lighting() {
        let p = sample::lit();
        let scene = p.director.start;
        let own = Lighting { exposure: 2.0, ..Lighting::new(Color::BLACK) };
        let (p, inverse) = round_trip_on(p, SetSceneLighting { scene, lighting: Some(own) });
        assert_eq!(p.director.states[&scene].lighting, Some(own));
        assert_eq!(inverse, SetSceneLighting { scene, lighting: None });

        let missing = backstage_core::id::StateId::from_raw(0x5ce);
        assert_eq!(fails(SetSceneLighting { scene: missing, lighting: None }), E::MissingScene(missing));
        let bad = Lighting { exposure: -1.0, ..own };
        assert!(matches!(
            fails_on(sample::lit(), SetSceneLighting { scene, lighting: Some(bad) }),
            E::Invalid(errors) if errors == [ValidationError::BadSceneLighting(scene)]
        ));
    }

    const END: StateId = StateId::from_raw(0x5ce_0002);

    /// The sample with two scenes, an action that goes from one to the other,
    /// and one nothing uses.
    fn with_actions() -> Project {
        use backstage_core::{graph::Transition, project::Scene};
        let mut p = sample::bounce();
        let (start, end) = (p.director.start, END);
        p.director.states.insert(end, Scene { name: "End".into(), comp: BALL, lighting: None });
        p.director.transitions = vec![
            Transition { from: Some(start), to: end, on: Trigger::Action("go".into()) },
            Transition { from: None, to: start, on: Trigger::Event("go".into()) },
        ];
        p.actions.insert("go".into(), vec![Binding::Key(InputKey::Space)]);
        p.actions.insert("spare".into(), vec![]);
        p.validate().unwrap();
        p
    }

    #[test]
    fn actions_are_added_changed_and_removed() {
        let set = |name: &str, bindings| SetAction { name: name.into(), bindings };
        let keys = vec![Binding::Key(InputKey::KeyA), Binding::Pointer(PointerButton::Primary)];
        let (p, _) = round_trip_on(with_actions(), set("jump", Some(keys.clone())));
        assert_eq!(p.actions["jump"], keys);
        let (p, _) = round_trip_on(p, set("jump", Some(vec![])));
        assert!(p.actions["jump"].is_empty());
        let (p, _) = round_trip_on(p, set("jump", None));
        assert!(!p.actions.contains_key("jump"));

        assert_eq!(fails_on(with_actions(), set("no", None)), E::MissingAction("no".into()));
        match fails_on(with_actions(), set("go", None)) {
            E::ActionInUse { by, .. } => assert!(by.ends_with("to End"), "{by}"),
            e => panic!("expected in use, got {e}"),
        }
        assert_eq!(
            fails_on(with_actions(), set(" ", Some(vec![]))),
            E::Invalid(vec![ValidationError::EmptyActionName])
        );
    }

    #[test]
    fn renaming_an_action_renames_it_in_transitions_too() {
        let rename = |name: &str, to: &str| RenameAction { name: name.into(), to: to.into() };
        let (p, inverse) = round_trip_on(with_actions(), rename("go", "start"));
        assert_eq!(p.actions["start"], [Binding::Key(InputKey::Space)]);
        assert_eq!(p.director.transitions[0].on, Trigger::Action("start".into()));
        assert_eq!(p.director.transitions[1].on, Trigger::Event("go".into()), "an event isn't an action");
        assert_eq!(inverse, rename("start", "go"));

        assert_eq!(fails_on(with_actions(), rename("no", "yes")), E::MissingAction("no".into()));
        assert_eq!(fails_on(with_actions(), rename("go", "spare")), E::ActionExists("spare".into()));
        assert!(matches!(fails_on(with_actions(), rename("go", "")), E::Invalid(_)));
    }

    #[test]
    fn scenes_are_added_changed_and_removed() {
        use backstage_core::{graph::Transition, project::Scene};
        let set = |id, scene| SetScene { id, scene };
        let over = StateId::from_raw(0x5ce_0003);
        let (p, _) = round_trip_on(with_actions(), set(over, Some(Scene::new("Over", BLINKER))));
        let lit = Scene::new("Done", BLINKER).lit(Lighting::new(Color::BLACK));
        let (p, _) = round_trip_on(p, set(over, Some(lit.clone())));
        assert_eq!(p.director.states[&over], lit);
        let named = |name: &str, comp| set(over, Some(Scene::new(name, comp)));
        for bad in [named("End", BALL), named("", BALL), named("Over", CompId::from_raw(9))] {
            assert!(matches!(fails_on(p.clone(), bad), E::Invalid(_)));
        }

        let start = p.director.start;
        let (moved, inverse) = round_trip_on(p.clone(), SetStartScene(over));
        assert_eq!((moved.home(), inverse), (BLINKER, SetStartScene(start)));
        assert_eq!(fails_on(moved, set(over, None)), E::StartScene("Done".into()));
        let (p, _) = round_trip_on(p, set(over, None));
        assert_eq!(fails_on(p.clone(), set(over, None)), E::MissingScene(over));
        assert_eq!(fails_on(p.clone(), SetStartScene(over)), E::MissingScene(over));

        let used = fails_on(p.clone(), set(END, None));
        assert!(matches!(&used, E::SceneInUse { by, .. } if by.ends_with("to End")), "{used}");
        let ways = vec![Transition { from: Some(END), to: start, on: Trigger::After(Time::from_secs(2)) }];
        let (p, _) = round_trip_on(p, SetTransitions(ways));
        assert!(matches!(fails_on(p.clone(), set(END, None)), E::SceneInUse { .. }), "it goes from there");
        let (p, _) = round_trip_on(p, Batch(vec![SetTransitions(vec![]), set(END, None)]));
        assert_eq!(p.director.states.len(), 1);

        let to = |to, on| SetTransitions(vec![Transition { from: None, to, on }]);
        for bad in [
            to(END, Trigger::Event("go".into())),
            to(start, Trigger::Action("no".into())),
            to(start, Trigger::After(Time::ZERO)),
        ] {
            assert!(matches!(fails_on(p.clone(), bad), E::Invalid(_)));
        }
    }

    #[test]
    fn sounds_are_added_changed_and_removed() {
        use backstage_core::{Envelope, Pitch, Synth, Voice, Wave};
        let id = SoundId::from_raw(0x50_0001);
        let set = |id, sound| SetSound { id, sound };
        let envelope = Envelope { decay: Time::from_ratio(1, 10), ..Envelope::default() };
        let synth = Synth::voice(Voice::new(Wave::Saw, Pitch::Hz(440.0), envelope));
        let zap = Box::new(Sound::synth("zap", synth));
        let (p, _) = round_trip_on(sample::bounce(), set(id, Some(zap.clone())));
        assert_eq!(p.sounds[&id], *zap);
        let (p, _) = round_trip_on(p, set(id, Some(Box::new(Sound { volume: 0.5, ..(*zap).clone() }))));
        assert_eq!(p.sounds[&id].volume, 0.5);
        for bad in [
            Sound { name: " ".into(), ..(*zap).clone() },
            Sound { volume: -1.0, ..(*zap).clone() },
            Sound { sources: vec![], ..(*zap).clone() },
        ] {
            assert!(matches!(fails_on(p.clone(), set(id, Some(Box::new(bad)))), E::Invalid(_)));
        }
        let other = SoundId::from_raw(0x50_0002);
        assert!(matches!(fails_on(p.clone(), set(other, Some(zap))), E::Invalid(_)), "the name is taken");
        assert_eq!(fails_on(p.clone(), set(other, None)), E::MissingSound(other));
        let (p, _) = round_trip_on(p, set(id, None));
        assert!(p.sounds.is_empty());
    }

    #[test]
    fn clocks_are_added_changed_and_removed() {
        let [play, slow] = [1, 2].map(|n| ClockId::from_raw(0xc10c_0000 + n));
        let set = |id, clock| SetClock { id, clock };
        let (p, _) = round_trip_on(sample::bounce(), set(play, Some(ClockDef::new("play"))));
        let under = ClockDef::new("slow").with_rate(Rate::new(1, 2).unwrap()).under(play);
        let (p, _) = round_trip_on(p, set(slow, Some(under.clone())));
        assert_eq!(p.clocks[&slow], under);
        let used = |p: &Project, by: &str| {
            assert_eq!(fails_on(p.clone(), set(play, None)), E::ClockInUse { clock: play, by: by.into() });
        };
        used(&p, "clock slow");
        assert!(matches!(
            fails_on(p.clone(), set(play, Some(ClockDef::new("play").under(slow)))),
            E::Invalid(_)
        ));
        assert!(matches!(fails_on(p.clone(), set(play, Some(ClockDef::new("slow")))), E::Invalid(_)));
        let (mut p, _) = round_trip_on(p, set(slow, None));

        let node = p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap();
        let NodeKind::Instance(instance) = &mut node.kind else { panic!() };
        instance.clock = Some(play);
        let name = node.name.clone();
        used(&p, &format!("{name} in {}", p.compositions[&STAGE].name));
        assert_eq!(fails_on(p, set(slow, None)), E::MissingClock(slow));
    }
}
