//! Structural checks on a project. `load` runs them, and edit commands
//! (`backstage_edit::Command`) check them after every change.

use crate::animation::{Property, Value, ValueKind};
use crate::id::{AnimId, AssetId, ClockId, CompId, MaterialId, NodeId, SoundId, StateId};
use crate::node::{NodeKind, Repeat, TimeMode};
use crate::project::{AssetKind, Composition, Project};
use crate::sound::SoundSource;
use crate::time::Time;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ValidationError {
    #[error("the director starts at missing scene {0}")]
    MissingStartScene(StateId),
    #[error("scene {scene} loads missing composition {comp}")]
    SceneMissingComposition { scene: StateId, comp: CompId },
    #[error("a director transition goes from or to missing scene {0}")]
    TransitionMissingScene(StateId),
    #[error("more than one scene is named {0:?}")]
    DuplicateSceneName(String),
    #[error("scene {0} has an empty name")]
    EmptySceneName(StateId),
    #[error("a director transition waits no time (`After` must be positive)")]
    NonPositiveAfter,
    #[error("a director transition listens to action {0:?}, which the project doesn't define")]
    UnknownAction(String),
    #[error("composition stored under {key} has id {id}")]
    CompositionIdMismatch { key: CompId, id: CompId },
    #[error("{comp}: root node {node} does not exist")]
    MissingRootNode { comp: CompId, node: NodeId },
    #[error("{comp}: node {parent} lists missing child {child}")]
    MissingChild { comp: CompId, parent: NodeId, child: NodeId },
    #[error("{comp}: node {node} has more than one parent")]
    MultipleParents { comp: CompId, node: NodeId },
    #[error("{comp}: root node {node} is listed as a child")]
    RootHasParent { comp: CompId, node: NodeId },
    #[error("{comp}: node {node} is not reachable from the root")]
    Unreachable { comp: CompId, node: NodeId },
    #[error("{comp}: node {node} instances missing composition {target}")]
    MissingComposition { comp: CompId, node: NodeId, target: CompId },
    #[error("compositions contain themselves: {}", fmt_cycle(.0))]
    RecursiveComposition(Vec<CompId>),
    #[error("{comp}: {context} refers to missing animation {anim} of {target}")]
    MissingAnimation { comp: CompId, context: String, target: CompId, anim: AnimId },
    #[error("{comp}: node {node} refers to missing asset {asset}")]
    MissingAsset { comp: CompId, node: NodeId, asset: AssetId },
    #[error("{comp}: bitmap {node} uses asset {asset}, which isn't a bitmap")]
    NotABitmap { comp: CompId, node: NodeId, asset: AssetId },
    #[error("{comp} was imported from missing asset {asset}")]
    MissingSource { comp: CompId, asset: AssetId },
    #[error("{comp} was imported from asset {asset}, which isn't a source file")]
    NotASource { comp: CompId, asset: AssetId },
    #[error("{comp}: text {node} uses asset {asset}, which isn't a font")]
    NotAFont { comp: CompId, node: NodeId, asset: AssetId },
    #[error("{comp}: text {node} has size {size} and weight {weight} (the size must be over 0)")]
    BadTextSize { comp: CompId, node: NodeId, size: f32, weight: f32 },
    #[error("{comp}: flipbook {node} has no drawings")]
    EmptyFlipbook { comp: CompId, node: NodeId },
    #[error("{comp}: node {node} uses drawing {index}, but has {len}")]
    DrawingOutOfRange { comp: CompId, node: NodeId, index: u32, len: usize },
    #[error("{comp}: node {node} holds at negative time {at}")]
    NegativeHold { comp: CompId, node: NodeId, at: Time },
    #[error("{comp}/{anim}: duration {duration} must be positive")]
    NonPositiveDuration { comp: CompId, anim: AnimId, duration: Time },
    #[error("{comp}/{anim}: step {step} must be positive")]
    NonPositiveStep { comp: CompId, anim: AnimId, step: Time },
    #[error("{comp}/{anim}: more than one {property:?} track for {node}")]
    DuplicateTrack { comp: CompId, anim: AnimId, node: NodeId, property: Property },
    #[error("{comp}/{anim}: track targets missing node {node}")]
    TrackMissingNode { comp: CompId, anim: AnimId, node: NodeId },
    #[error("{comp}/{anim}: {property:?} does not apply to node {node}")]
    PropertyNotApplicable { comp: CompId, anim: AnimId, node: NodeId, property: Property },
    #[error("{comp}/{anim}: {property:?} track for {node} has no keys")]
    EmptyTrack { comp: CompId, anim: AnimId, node: NodeId, property: Property },
    #[error("{comp}/{anim}: {property:?} key for {node} holds {found:?}, expected {expected:?}")]
    WrongValueKind {
        comp: CompId,
        anim: AnimId,
        node: NodeId,
        property: Property,
        expected: ValueKind,
        found: ValueKind,
    },
    #[error("{comp}/{anim}: {property:?} keys for {node} are not in strictly increasing time order")]
    KeysOutOfOrder { comp: CompId, anim: AnimId, node: NodeId, property: Property },
    #[error("{comp}/{anim}: key at {at} is outside 0..={duration}")]
    KeyOutOfRange { comp: CompId, anim: AnimId, at: Time, duration: Time },
    #[error("{comp}/{anim}: marker {name:?} at {at} is outside 0..={duration}")]
    MarkerOutOfRange { comp: CompId, anim: AnimId, name: String, at: Time, duration: Time },
    #[error("{comp}: node {node} runs on missing clock {clock}")]
    MissingClock { comp: CompId, node: NodeId, clock: ClockId },
    #[error("clock {clock} has missing parent {parent}")]
    MissingParentClock { clock: ClockId, parent: ClockId },
    #[error("clocks are their own parents: {}", fmt_ids(.0))]
    RecursiveClock(Vec<ClockId>),
    #[error("more than one clock is named {0:?}")]
    DuplicateClockName(String),
    #[error("a tick rate of {0} per second is not a whole number of flicks per tick")]
    BadTickRate(u32),
    #[error("an input action has an empty name")]
    EmptyActionName,
    #[error("sound {0} has an empty name")]
    EmptySoundName(SoundId),
    #[error("more than one sound is named {0:?}")]
    DuplicateSoundName(String),
    #[error("sound {0} has no sources")]
    SoundWithoutSources(SoundId),
    #[error("sound {sound} plays missing asset {asset}")]
    SoundMissingAsset { sound: SoundId, asset: AssetId },
    #[error("sound {sound} plays asset {asset}, which isn't audio")]
    NotAudio { sound: SoundId, asset: AssetId },
    #[error("sound {sound} follows missing clock {clock}")]
    SoundMissingClock { sound: SoundId, clock: ClockId },
    #[error("sound {0}: volume must be 0 or more, and variations 0 or more (volume's at most 1)")]
    BadSoundLevels(SoundId),
    #[error("sound {sound}'s synth: {problem}")]
    BadSynth { sound: SoundId, problem: &'static str },
    #[error("sound {sound}'s song: {problem}")]
    BadSong { sound: SoundId, problem: &'static str },
    #[error("sound {0} plays a song beside other sources (a song plays alone)")]
    SongNotAlone(SoundId),
    #[error("{comp}: node {node} paints with missing material {material}")]
    MissingMaterial { comp: CompId, node: NodeId, material: MaterialId },
    #[error("{comp}: light {node} needs a radius over 0, and an intensity and a height that are numbers")]
    BadLight { comp: CompId, node: NodeId },
    #[error("{comp}: node {node}'s relief has a layer with a measure that isn't a number")]
    BadRelief { comp: CompId, node: NodeId },
    #[error(
        "material {0}: emission, gloss, shininess, and refraction must be 0 or more (refraction at most 64)"
    )]
    BadMaterial(MaterialId),
    #[error("lighting: exposure, and bloom's threshold, strength, and radius, must be 0 or more")]
    BadLighting,
    #[error("scene {0}'s lighting: exposure, and bloom's threshold, strength, and radius, must be 0 or more")]
    BadSceneLighting(StateId),
    #[error("{comp}: node {node} has an empty or untrimmed tag {tag:?}")]
    BadTag { comp: CompId, node: NodeId, tag: String },
    #[error("{comp}: node {node} has duplicate tag {tag:?}")]
    DuplicateTag { comp: CompId, node: NodeId, tag: String },
}

fn fmt_cycle(cycle: &[CompId]) -> String {
    fmt_ids(cycle)
}

fn fmt_ids<T: ToString>(ids: &[T]) -> String {
    ids.iter().map(ToString::to_string).collect::<Vec<_>>().join(" → ")
}

impl Project {
    /// Checks every structural invariant. Returns all problems found.
    pub fn validate(&self) -> Result<(), Vec<ValidationError>> {
        let mut errors = Vec::new();
        check_director(self, &mut errors);
        for (&key, comp) in &self.compositions {
            if key != comp.id {
                errors.push(ValidationError::CompositionIdMismatch { key, id: comp.id });
            }
            check_tree(comp, &mut errors);
            check_nodes(self, comp, &mut errors);
            check_animations(comp, &mut errors);
            check_source(self, comp, &mut errors);
        }
        check_recursion(self, &mut errors);
        check_clocks(self, &mut errors);
        check_sounds(self, &mut errors);
        check_materials(self, &mut errors);
        check_settings(self, &mut errors);
        if self.actions.keys().any(|name| name.trim().is_empty()) {
            errors.push(ValidationError::EmptyActionName);
        }
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }

    /// Like [`validate`](Self::validate), but only checks one composition
    /// (plus composition recursion, which any composition can introduce).
    /// Commands use it after each change: they only touch one composition,
    /// and the rest of the project was already valid.
    pub fn validate_composition(&self, id: CompId) -> Result<(), Vec<ValidationError>> {
        let mut errors = Vec::new();
        if let Some(comp) = self.compositions.get(&id) {
            check_tree(comp, &mut errors);
            check_nodes(self, comp, &mut errors);
            check_animations(comp, &mut errors);
            check_source(self, comp, &mut errors);
        }
        check_recursion(self, &mut errors);
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }

    /// Like [`validate`](Self::validate), but only checks the materials'
    /// own numbers.
    pub fn validate_materials(&self) -> Result<(), Vec<ValidationError>> {
        let mut errors = Vec::new();
        check_materials(self, &mut errors);
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }

    /// Like [`validate`](Self::validate), but only checks `settings`.
    pub fn validate_settings(&self) -> Result<(), Vec<ValidationError>> {
        let mut errors = Vec::new();
        check_settings(self, &mut errors);
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }
}

fn check_settings(project: &Project, errors: &mut Vec<ValidationError>) {
    let rate = project.settings.tick_rate;
    if rate == 0 || crate::time::FLICKS_PER_SECOND % rate as i64 != 0 {
        errors.push(ValidationError::BadTickRate(rate));
    }
    if project.settings.lighting.is_some_and(|l| !lighting_ok(l)) {
        errors.push(ValidationError::BadLighting);
    }
    for (&id, scene) in &project.director.states {
        if scene.lighting.is_some_and(|l| !lighting_ok(l)) {
            errors.push(ValidationError::BadSceneLighting(id));
        }
    }
}

fn lighting_ok(lighting: crate::Lighting) -> bool {
    let bloom = lighting.bloom.map_or([0.0; 3], |b| [b.threshold, b.strength, b.radius]);
    std::iter::once(lighting.exposure).chain(bloom).all(non_negative)
}

/// A finite number, 0 or more.
fn non_negative(v: f32) -> bool {
    v.is_finite() && v >= 0.0
}

/// The materials' own numbers make sense.
fn check_materials(project: &Project, errors: &mut Vec<ValidationError>) {
    for (&id, m) in &project.materials {
        let refraction = m.glass.map_or(0.0, |g| g.refraction);
        if ![m.emission, m.gloss, m.shininess, refraction].into_iter().all(non_negative)
            || refraction > crate::lighting::Glass::MAX_REFRACTION
        {
            errors.push(ValidationError::BadMaterial(id));
        }
    }
}

/// A shape's paths use materials the project has, and its relief layers
/// measure in numbers.
fn check_shape(
    project: &Project,
    comp: CompId,
    node: NodeId,
    shape: &crate::shape::Shape,
    errors: &mut Vec<ValidationError>,
) {
    for material in shape.paths.iter().filter_map(|p| p.material) {
        if !project.materials.contains_key(&material) {
            errors.push(ValidationError::MissingMaterial { comp, node, material });
        }
    }
    use crate::shape::ReliefLayer;
    let finite = |layer: &ReliefLayer| match layer {
        ReliefLayer::Solid { level, lift, dome, .. } => [*level, *lift, *dome].iter().all(|v| v.is_finite()),
        ReliefLayer::Over { lift, dome, .. } => lift.is_finite() && dome.is_finite(),
        ReliefLayer::Soft { lift, width, .. } => lift.is_finite() && width.is_finite(),
        ReliefLayer::Line { width, amount, points } => {
            width.is_finite() && amount.is_finite() && points.iter().all(|p| p.is_finite())
        }
    };
    if !shape.relief.iter().all(finite) {
        errors.push(ValidationError::BadRelief { comp, node });
    }
}

fn check_tree(comp: &Composition, errors: &mut Vec<ValidationError>) {
    let c = comp.id;
    if !comp.nodes.contains_key(&comp.root) {
        errors.push(ValidationError::MissingRootNode { comp: c, node: comp.root });
        return;
    }
    let mut parents: BTreeMap<NodeId, usize> = BTreeMap::new();
    for (&parent, node) in &comp.nodes {
        for &child in &node.children {
            if !comp.nodes.contains_key(&child) {
                errors.push(ValidationError::MissingChild { comp: c, parent, child });
            }
            *parents.entry(child).or_default() += 1;
        }
    }
    for (&node, &count) in &parents {
        if node == comp.root {
            errors.push(ValidationError::RootHasParent { comp: c, node });
        } else if count > 1 {
            errors.push(ValidationError::MultipleParents { comp: c, node });
        }
    }
    // With one parent per node and a parentless root, everything reachable
    // forms a tree; any cycle is unreachable and reported here.
    let mut reached = BTreeSet::new();
    let mut stack = vec![comp.root];
    while let Some(id) = stack.pop() {
        if reached.insert(id)
            && let Some(node) = comp.nodes.get(&id)
        {
            stack.extend(node.children.iter().copied());
        }
    }
    for &node in comp.nodes.keys() {
        if !reached.contains(&node) {
            errors.push(ValidationError::Unreachable { comp: c, node });
        }
    }
}

/// The start scene and every transition's scenes exist, scenes load
/// compositions that exist under unique names, and triggers make sense.
fn check_director(project: &Project, errors: &mut Vec<ValidationError>) {
    use crate::graph::Trigger;
    let director = &project.director;
    if !director.states.contains_key(&director.start) {
        errors.push(ValidationError::MissingStartScene(director.start));
    }
    let mut names = BTreeSet::new();
    for (&id, scene) in &director.states {
        if !project.compositions.contains_key(&scene.comp) {
            errors.push(ValidationError::SceneMissingComposition { scene: id, comp: scene.comp });
        }
        if scene.name.trim().is_empty() {
            errors.push(ValidationError::EmptySceneName(id));
        } else if !names.insert(scene.name.as_str()) {
            errors.push(ValidationError::DuplicateSceneName(scene.name.clone()));
        }
    }
    for t in &director.transitions {
        for state in t.from.into_iter().chain([t.to]) {
            if !director.states.contains_key(&state) {
                errors.push(ValidationError::TransitionMissingScene(state));
            }
        }
        match &t.on {
            Trigger::After(d) if *d <= Time::ZERO => errors.push(ValidationError::NonPositiveAfter),
            Trigger::Action(a) if !project.actions.contains_key(a) => {
                errors.push(ValidationError::UnknownAction(a.clone()))
            }
            _ => {}
        }
    }
}

/// Parents exist, parent chains end, and names are unique (game code finds
/// clocks by name).
fn check_clocks(project: &Project, errors: &mut Vec<ValidationError>) {
    let mut names = BTreeSet::new();
    for (&id, clock) in &project.clocks {
        if !names.insert(clock.name.as_str()) {
            errors.push(ValidationError::DuplicateClockName(clock.name.clone()));
        }
        if let Some(parent) = clock.parent
            && !project.clocks.contains_key(&parent)
        {
            errors.push(ValidationError::MissingParentClock { clock: id, parent });
        }
    }
    // Each cycle once, reported from its smallest ID.
    for &start in project.clocks.keys() {
        let mut chain = vec![start];
        let mut at = project.clocks[&start].parent;
        while let Some(next) = at.filter(|n| project.clocks.contains_key(n)) {
            if next == start {
                if chain.iter().all(|&c| c >= start) {
                    errors.push(ValidationError::RecursiveClock(chain));
                }
                break;
            }
            if chain.contains(&next) {
                break; // A cycle further up, reported from its own start.
            }
            chain.push(next);
            at = project.clocks[&next].parent;
        }
    }
}

/// Names are unique (game code plays sounds by name), sources are audio
/// assets, clocks exist, and levels make sense.
fn check_sounds(project: &Project, errors: &mut Vec<ValidationError>) {
    let mut names = BTreeSet::new();
    for (&id, sound) in &project.sounds {
        if sound.name.trim().is_empty() {
            errors.push(ValidationError::EmptySoundName(id));
        } else if !names.insert(sound.name.as_str()) {
            errors.push(ValidationError::DuplicateSoundName(sound.name.clone()));
        }
        if sound.sources.is_empty() {
            errors.push(ValidationError::SoundWithoutSources(id));
        }
        for source in &sound.sources {
            let asset = match source {
                SoundSource::File(asset) => *asset,
                SoundSource::Synth(synth) => {
                    if let Some(problem) = synth.problem() {
                        errors.push(ValidationError::BadSynth { sound: id, problem });
                    }
                    continue;
                }
                SoundSource::Song(song) => {
                    if let Some(problem) = song.problem() {
                        errors.push(ValidationError::BadSong { sound: id, problem });
                    }
                    if sound.sources.len() > 1 {
                        errors.push(ValidationError::SongNotAlone(id));
                    }
                    continue;
                }
            };
            match project.assets.get(&asset) {
                None => errors.push(ValidationError::SoundMissingAsset { sound: id, asset }),
                Some(a) if a.kind != AssetKind::Audio => {
                    errors.push(ValidationError::NotAudio { sound: id, asset })
                }
                Some(_) => {}
            }
        }
        if let Some(clock) = sound.clock
            && !project.clocks.contains_key(&clock)
        {
            errors.push(ValidationError::SoundMissingClock { sound: id, clock });
        }
        let level = |v: f32| v.is_finite() && v >= 0.0;
        if !(level(sound.volume)
            && level(sound.pitch_variation)
            && level(sound.volume_variation)
            && sound.volume_variation <= 1.0)
        {
            errors.push(ValidationError::BadSoundLevels(id));
        }
    }
}

/// A composition's source, if it has one, is a declared source asset.
fn check_source(project: &Project, comp: &Composition, errors: &mut Vec<ValidationError>) {
    let Some(asset) = comp.source else { return };
    match project.assets.get(&asset) {
        None => errors.push(ValidationError::MissingSource { comp: comp.id, asset }),
        Some(a) if a.kind != AssetKind::Svg => {
            errors.push(ValidationError::NotASource { comp: comp.id, asset })
        }
        Some(_) => {}
    }
}

fn check_nodes(project: &Project, comp: &Composition, errors: &mut Vec<ValidationError>) {
    let c = comp.id;
    for (&id, node) in &comp.nodes {
        let mut seen_tags = BTreeSet::new();
        for tag in &node.tags {
            if tag.is_empty() || tag.trim() != tag {
                errors.push(ValidationError::BadTag { comp: c, node: id, tag: tag.clone() });
            } else if !seen_tags.insert(tag.as_str()) {
                errors.push(ValidationError::DuplicateTag { comp: c, node: id, tag: tag.clone() });
            }
        }
        match &node.kind {
            NodeKind::Instance(instance) => {
                let Some(target) = project.compositions.get(&instance.comp) else {
                    errors.push(ValidationError::MissingComposition {
                        comp: c,
                        node: id,
                        target: instance.comp,
                    });
                    continue;
                };
                let (anim, hold) = match instance.time {
                    TimeMode::Synced { animation, repeat, .. } => {
                        (Some(animation), if let Repeat::Hold(at) = repeat { Some(at) } else { None })
                    }
                    TimeMode::Free { animation } => (animation, None),
                };
                if let Some(anim) = anim
                    && !target.animations.contains_key(&anim)
                {
                    errors.push(ValidationError::MissingAnimation {
                        comp: c,
                        context: format!("node {id}"),
                        target: target.id,
                        anim,
                    });
                }
                if let Some(at) = hold
                    && at.is_negative()
                {
                    errors.push(ValidationError::NegativeHold { comp: c, node: id, at });
                }
                if let Some(clock) = instance.clock
                    && !project.clocks.contains_key(&clock)
                {
                    errors.push(ValidationError::MissingClock { comp: c, node: id, clock });
                }
            }
            NodeKind::Bitmap(asset) => match project.assets.get(asset) {
                None => errors.push(ValidationError::MissingAsset { comp: c, node: id, asset: *asset }),
                Some(a) if a.kind != AssetKind::Bitmap => {
                    errors.push(ValidationError::NotABitmap { comp: c, node: id, asset: *asset })
                }
                Some(_) => {}
            },
            NodeKind::Text(text) => {
                match project.assets.get(&text.font) {
                    None => {
                        errors.push(ValidationError::MissingAsset { comp: c, node: id, asset: text.font })
                    }
                    Some(asset) if asset.kind != AssetKind::Font => {
                        errors.push(ValidationError::NotAFont { comp: c, node: id, asset: text.font });
                    }
                    Some(_) => {}
                }
                if let Some(material) = text.material
                    && !project.materials.contains_key(&material)
                {
                    errors.push(ValidationError::MissingMaterial { comp: c, node: id, material });
                }
                if !(text.size.is_finite() && text.size > 0.0 && text.weight.is_finite()) {
                    errors.push(ValidationError::BadTextSize {
                        comp: c,
                        node: id,
                        size: text.size,
                        weight: text.weight,
                    });
                }
            }
            NodeKind::Flipbook(drawings) if drawings.is_empty() => {
                errors.push(ValidationError::EmptyFlipbook { comp: c, node: id });
            }
            NodeKind::Shape(shape) => check_shape(project, c, id, shape, errors),
            NodeKind::Light(light) => {
                if !(light.radius.is_finite()
                    && light.radius > 0.0
                    && light.intensity.is_finite()
                    && light.height.is_finite())
                {
                    errors.push(ValidationError::BadLight { comp: c, node: id });
                }
            }
            NodeKind::Flipbook(drawings) => {
                if node.rest.drawing as usize >= drawings.len() {
                    errors.push(ValidationError::DrawingOutOfRange {
                        comp: c,
                        node: id,
                        index: node.rest.drawing,
                        len: drawings.len(),
                    });
                }
                for drawing in drawings {
                    check_shape(project, c, id, &drawing.shape, errors);
                }
            }
            _ => {}
        }
    }
    if let Some(anim) = comp.default_animation
        && !comp.animations.contains_key(&anim)
    {
        errors.push(ValidationError::MissingAnimation {
            comp: c,
            context: "default_animation".into(),
            target: c,
            anim,
        });
    }
}

fn check_animations(comp: &Composition, errors: &mut Vec<ValidationError>) {
    let c = comp.id;
    for (&a, anim) in &comp.animations {
        let duration = anim.duration;
        if duration <= Time::ZERO {
            errors.push(ValidationError::NonPositiveDuration { comp: c, anim: a, duration });
        }
        if let Some(step) = anim.step
            && step <= Time::ZERO
        {
            errors.push(ValidationError::NonPositiveStep { comp: c, anim: a, step });
        }
        let in_range = |at: Time| at >= Time::ZERO && at <= duration;
        let mut seen = BTreeSet::new();
        for track in &anim.tracks {
            let (node, property) = (track.node, track.property);
            if !seen.insert((node, property)) {
                errors.push(ValidationError::DuplicateTrack { comp: c, anim: a, node, property });
            }
            let Some(target) = comp.nodes.get(&node) else {
                errors.push(ValidationError::TrackMissingNode { comp: c, anim: a, node });
                continue;
            };
            if !property.applies_to(&target.kind) {
                errors.push(ValidationError::PropertyNotApplicable { comp: c, anim: a, node, property });
            }
            if track.keys.is_empty() {
                errors.push(ValidationError::EmptyTrack { comp: c, anim: a, node, property });
            }
            if track.keys.windows(2).any(|w| w[0].at >= w[1].at) {
                errors.push(ValidationError::KeysOutOfOrder { comp: c, anim: a, node, property });
            }
            for key in &track.keys {
                if key.value.kind() != property.value_kind() {
                    errors.push(ValidationError::WrongValueKind {
                        comp: c,
                        anim: a,
                        node,
                        property,
                        expected: property.value_kind(),
                        found: key.value.kind(),
                    });
                }
                if !in_range(key.at) {
                    errors.push(ValidationError::KeyOutOfRange { comp: c, anim: a, at: key.at, duration });
                }
                if let (Value::Index(index), NodeKind::Flipbook(drawings)) = (key.value, &target.kind)
                    && index as usize >= drawings.len()
                {
                    errors.push(ValidationError::DrawingOutOfRange {
                        comp: c,
                        node,
                        index,
                        len: drawings.len(),
                    });
                }
            }
        }
        for marker in &anim.markers {
            if !in_range(marker.at) {
                errors.push(ValidationError::MarkerOutOfRange {
                    comp: c,
                    anim: a,
                    name: marker.name.clone(),
                    at: marker.at,
                    duration,
                });
            }
        }
    }
}

/// Finds compositions that (transitively) instance themselves.
fn check_recursion(project: &Project, errors: &mut Vec<ValidationError>) {
    let children = |comp: &Composition| -> BTreeSet<CompId> {
        comp.nodes
            .values()
            .filter_map(|n| match &n.kind {
                NodeKind::Instance(i) if project.compositions.contains_key(&i.comp) => Some(i.comp),
                _ => None,
            })
            .collect()
    };
    #[derive(Clone, Copy, PartialEq)]
    enum Mark {
        Visiting,
        Done,
    }
    fn visit(
        id: CompId,
        project: &Project,
        children: &dyn Fn(&Composition) -> BTreeSet<CompId>,
        marks: &mut BTreeMap<CompId, Mark>,
        path: &mut Vec<CompId>,
        errors: &mut Vec<ValidationError>,
    ) {
        match marks.get(&id) {
            Some(Mark::Done) => return,
            Some(Mark::Visiting) => {
                let start = path.iter().position(|&p| p == id).unwrap();
                let mut cycle = path[start..].to_vec();
                cycle.push(id);
                errors.push(ValidationError::RecursiveComposition(cycle));
                return;
            }
            None => {}
        }
        marks.insert(id, Mark::Visiting);
        path.push(id);
        for child in children(&project.compositions[&id]) {
            visit(child, project, children, marks, path, errors);
        }
        path.pop();
        marks.insert(id, Mark::Done);
    }
    let mut marks = BTreeMap::new();
    for &id in project.compositions.keys() {
        visit(id, project, &children, &mut marks, &mut Vec::new(), errors);
    }
}

#[cfg(test)]
mod tests {
    use super::ValidationError as E;
    use crate::animation::{Ease, Key, Marker, Property, Track, Value};
    use crate::geom::{Color, Vec2};
    use crate::id::{AnimId, AssetId, CompId, MaterialId, NodeId, StateId};
    use crate::node::{Node, NodeKind, Repeat, TimeMode};
    use crate::project::Project;
    use crate::sample::{self, ids::*};
    use crate::time::Time;

    /// Breaks the sample with `f` and returns the validation errors.
    fn errors(f: impl FnOnce(&mut Project)) -> Vec<E> {
        let mut p = sample::bounce();
        f(&mut p);
        p.validate().expect_err("expected validation errors")
    }

    fn has(errors: &[E], pred: impl Fn(&E) -> bool) -> bool {
        errors.iter().any(pred)
    }

    #[test]
    fn sample_is_valid() {
        sample::bounce().validate().unwrap();
    }

    fn scene(n: u64) -> StateId {
        StateId::from_raw(n)
    }

    fn add_scene(p: &mut Project, n: u64, name: &str, comp: CompId) {
        p.director.states.insert(scene(n), crate::project::Scene::new(name, comp));
    }

    fn transition(p: &mut Project, from: Option<u64>, to: u64, on: crate::graph::Trigger) {
        p.director.transitions.push(crate::graph::Transition { from: from.map(scene), to: scene(to), on });
    }

    #[test]
    fn a_director_of_several_scenes_is_valid() {
        use crate::graph::Trigger;
        let mut p = sample::bounce();
        add_scene(&mut p, 1, "Title", BALL);
        p.actions.insert("start".into(), vec![]);
        let home = p.director.start.raw();
        transition(&mut p, Some(1), home, Trigger::Action("start".into()));
        transition(&mut p, None, 1, Trigger::After(Time::from_secs(10)));
        p.validate().unwrap();
    }

    #[test]
    fn missing_start_scene() {
        let e = errors(|p| p.director.start = scene(9));
        assert_eq!(e, [E::MissingStartScene(scene(9))]);
    }

    #[test]
    fn scene_missing_composition() {
        let e = errors(|p| add_scene(p, 1, "Gone", CompId::from_raw(9)));
        assert_eq!(e, [E::SceneMissingComposition { scene: scene(1), comp: CompId::from_raw(9) }]);
    }

    #[test]
    fn transition_missing_scene() {
        let e = errors(|p| transition(p, Some(7), 8, crate::graph::Trigger::Event("x".into())));
        assert_eq!(e, [E::TransitionMissingScene(scene(7)), E::TransitionMissingScene(scene(8))]);
    }

    #[test]
    fn duplicate_and_empty_scene_names() {
        let stage_name = |p: &Project| p.director.states[&p.director.start].name.clone();
        let e = errors(|p| {
            let name = stage_name(p);
            add_scene(p, 1, &name, BALL);
        });
        assert_eq!(e, [E::DuplicateSceneName(stage_name(&sample::bounce()))]);
        assert_eq!(errors(|p| add_scene(p, 1, " ", BALL)), [E::EmptySceneName(scene(1))]);
    }

    #[test]
    fn non_positive_after() {
        let e = errors(|p| {
            let home = p.director.start.raw();
            transition(p, None, home, crate::graph::Trigger::After(Time::ZERO));
        });
        assert_eq!(e, [E::NonPositiveAfter]);
    }

    #[test]
    fn unknown_action() {
        let e = errors(|p| {
            let home = p.director.start.raw();
            transition(p, None, home, crate::graph::Trigger::Action("jump".into()));
        });
        assert_eq!(e, [E::UnknownAction("jump".into())]);
    }

    #[test]
    fn composition_id_mismatch() {
        let e = errors(|p| p.compositions.get_mut(&BALL).unwrap().id = CompId::from_raw(1));
        assert!(has(&e, |e| matches!(e, E::CompositionIdMismatch { .. })));
    }

    #[test]
    fn missing_root_node() {
        let e = errors(|p| p.compositions.get_mut(&BALL).unwrap().root = NodeId::from_raw(1));
        assert!(has(&e, |e| matches!(e, E::MissingRootNode { .. })));
    }

    #[test]
    fn missing_child() {
        let e = errors(|p| {
            let c = p.compositions.get_mut(&BALL).unwrap();
            c.nodes.get_mut(&BALL_ROOT).unwrap().children.push(NodeId::from_raw(1));
        });
        assert!(has(&e, |e| matches!(e, E::MissingChild { .. })));
    }

    #[test]
    fn multiple_parents() {
        let e = errors(|p| {
            let c = p.compositions.get_mut(&STAGE).unwrap();
            c.nodes.get_mut(&FREE_BALL).unwrap().children.push(GROUND);
        });
        assert!(has(&e, |e| matches!(e, E::MultipleParents { node, .. } if *node == GROUND)));
    }

    #[test]
    fn root_as_child_and_unreachable_cycle() {
        let e = errors(|p| {
            let c = p.compositions.get_mut(&BALL).unwrap();
            c.nodes.get_mut(&BALL_BODY).unwrap().children.push(BALL_ROOT);
        });
        assert!(has(&e, |e| matches!(e, E::RootHasParent { .. })));

        let e = errors(|p| {
            let c = p.compositions.get_mut(&BALL).unwrap();
            let (a, b) = (NodeId::from_raw(1), NodeId::from_raw(2));
            c.nodes.insert(a, Node::new("a", NodeKind::Group).with_children(vec![b]));
            c.nodes.insert(b, Node::new("b", NodeKind::Group).with_children(vec![a]));
        });
        assert!(has(&e, |e| matches!(e, E::Unreachable { .. })));
    }

    #[test]
    fn missing_composition_and_animation() {
        let e = errors(|p| {
            let c = p.compositions.get_mut(&STAGE).unwrap();
            let NodeKind::Instance(i) = &mut c.nodes.get_mut(&FREE_BALL).unwrap().kind else { panic!() };
            i.comp = CompId::from_raw(1);
        });
        assert!(has(&e, |e| matches!(e, E::MissingComposition { .. })));

        let e = errors(|p| {
            let c = p.compositions.get_mut(&STAGE).unwrap();
            let NodeKind::Instance(i) = &mut c.nodes.get_mut(&SYNCED_BALL).unwrap().kind else { panic!() };
            i.time = TimeMode::Synced {
                animation: AnimId::from_raw(1),
                offset: Time::ZERO,
                repeat: Repeat::Natural,
            };
        });
        assert!(has(&e, |e| matches!(e, E::MissingAnimation { .. })));

        let e =
            errors(|p| p.compositions.get_mut(&BALL).unwrap().default_animation = Some(AnimId::from_raw(1)));
        assert!(has(
            &e,
            |e| matches!(e, E::MissingAnimation { context, .. } if context == "default_animation")
        ));
    }

    #[test]
    fn negative_hold() {
        let e = errors(|p| {
            let c = p.compositions.get_mut(&STAGE).unwrap();
            let NodeKind::Instance(i) = &mut c.nodes.get_mut(&SYNCED_BALL).unwrap().kind else { panic!() };
            i.time = TimeMode::Synced {
                animation: BALL_BOUNCE,
                offset: Time::ZERO,
                repeat: Repeat::Hold(-Time::from_secs(1)),
            };
        });
        assert!(has(&e, |e| matches!(e, E::NegativeHold { .. })));
    }

    #[test]
    fn recursive_composition() {
        let e = errors(|p| {
            // Ball now contains the stage, which contains balls.
            let c = p.compositions.get_mut(&BALL).unwrap();
            let n = NodeId::from_raw(1);
            let instance = crate::node::Instance::new(STAGE, TimeMode::Free { animation: None });
            c.nodes.insert(n, Node::new("loop", NodeKind::Instance(instance)));
            c.nodes.get_mut(&BALL_ROOT).unwrap().children.push(n);
        });
        assert!(has(
            &e,
            |e| matches!(e, E::RecursiveComposition(cycle) if cycle.contains(&STAGE) && cycle.contains(&BALL))
        ));
    }

    #[test]
    fn bitmaps_and_sources_need_their_kind_of_asset() {
        let asset = AssetId::from_raw(1);
        let declare = |p: &mut Project, kind| {
            p.assets.insert(asset, crate::Asset { name: "a".into(), path: "assets/a".into(), kind });
        };
        let bitmap = |p: &mut Project| {
            p.compositions.get_mut(&BALL).unwrap().nodes.get_mut(&BALL_BODY).unwrap().kind =
                NodeKind::Bitmap(asset);
        };
        let source = |p: &mut Project| p.compositions.get_mut(&BALL).unwrap().source = Some(asset);

        let mut valid = sample::bounce();
        declare(&mut valid, crate::AssetKind::Bitmap);
        bitmap(&mut valid);
        valid.validate().unwrap();
        let mut valid = sample::bounce();
        declare(&mut valid, crate::AssetKind::Svg);
        source(&mut valid);
        valid.validate().unwrap();

        let e = errors(|p| {
            declare(p, crate::AssetKind::Svg);
            bitmap(p)
        });
        assert!(has(&e, |e| matches!(e, E::NotABitmap { asset: a, .. } if *a == asset)));
        let e = errors(source);
        assert!(has(&e, |e| matches!(e, E::MissingSource { comp: BALL, .. })));
        let e = errors(|p| {
            declare(p, crate::AssetKind::Bitmap);
            source(p)
        });
        assert!(has(&e, |e| matches!(e, E::NotASource { comp: BALL, .. })));
    }

    #[test]
    fn text_needs_a_font_and_a_size() {
        let font = AssetId::from_raw(1);
        let text = |p: &mut Project, size: f32, weight: f32, kind: Option<crate::AssetKind>| {
            if let Some(kind) = kind {
                let asset = crate::Asset { name: "f".into(), path: "assets/f.ttf".into(), kind };
                p.assets.insert(font, asset);
            }
            let mut t = crate::Text::new("12", font, size, crate::Color::BLACK);
            t.weight = weight;
            p.compositions.get_mut(&BALL).unwrap().nodes.get_mut(&BALL_BODY).unwrap().kind =
                NodeKind::Text(t);
        };
        let mut valid = sample::bounce();
        text(&mut valid, 20.0, 700.0, Some(crate::AssetKind::Font));
        valid.validate().unwrap();
        let e = errors(|p| text(p, 20.0, 400.0, None));
        assert!(has(&e, |e| matches!(e, E::MissingAsset { asset, .. } if *asset == font)));
        let e = errors(|p| text(p, 20.0, 400.0, Some(crate::AssetKind::Bitmap)));
        assert!(has(&e, |e| matches!(e, E::NotAFont { .. })));
        for (size, weight) in
            [(0.0, 400.0), (-1.0, 400.0), (f32::NAN, 400.0), (f32::INFINITY, 400.0), (9.0, f32::NAN)]
        {
            let e = errors(|p| text(p, size, weight, Some(crate::AssetKind::Font)));
            assert!(has(&e, |e| matches!(e, E::BadTextSize { .. })), "{size} {weight}");
        }
    }

    #[test]
    fn missing_asset_and_flipbook_ranges() {
        let e = errors(|p| {
            let c = p.compositions.get_mut(&BALL).unwrap();
            c.nodes.get_mut(&BALL_BODY).unwrap().kind = NodeKind::Bitmap(AssetId::from_raw(1));
        });
        assert!(has(&e, |e| matches!(e, E::MissingAsset { .. })));

        let e = errors(|p| {
            let c = p.compositions.get_mut(&BLINKER).unwrap();
            c.nodes.get_mut(&BLINKER_EYE).unwrap().rest.drawing = 3;
        });
        assert!(has(&e, |e| matches!(e, E::DrawingOutOfRange { index: 3, len: 3, .. })));

        let e = errors(|p| {
            let c = p.compositions.get_mut(&BLINKER).unwrap();
            c.nodes.get_mut(&BLINKER_EYE).unwrap().kind = NodeKind::Flipbook(vec![]);
        });
        assert!(has(&e, |e| matches!(e, E::EmptyFlipbook { .. })));

        let e = errors(|p| {
            let a = p.compositions.get_mut(&BLINKER).unwrap().animations.get_mut(&BLINKER_BLINK).unwrap();
            a.tracks[0].keys[1].value = Value::Index(7);
        });
        assert!(has(&e, |e| matches!(e, E::DrawingOutOfRange { index: 7, .. })));
    }

    #[test]
    fn durations_and_steps_must_be_positive() {
        let e = errors(|p| {
            let a = p.compositions.get_mut(&BALL).unwrap().animations.get_mut(&BALL_SQUASH).unwrap();
            a.duration = Time::ZERO;
            a.step = Some(Time::ZERO);
        });
        assert!(has(&e, |e| matches!(e, E::NonPositiveDuration { .. })));
        assert!(has(&e, |e| matches!(e, E::NonPositiveStep { .. })));
    }

    fn bounce_anim(p: &mut Project) -> &mut crate::animation::Animation {
        p.compositions.get_mut(&BALL).unwrap().animations.get_mut(&BALL_BOUNCE).unwrap()
    }

    #[test]
    fn track_problems() {
        let e = errors(|p| {
            let t = bounce_anim(p).tracks[0].clone();
            bounce_anim(p).tracks.push(t);
        });
        assert!(has(&e, |e| matches!(e, E::DuplicateTrack { .. })));

        let e = errors(|p| bounce_anim(p).tracks[0].node = NodeId::from_raw(1));
        assert!(has(&e, |e| matches!(e, E::TrackMissingNode { .. })));

        let e = errors(|p| {
            bounce_anim(p).tracks.push(Track { node: BALL_BODY, property: Property::Drawing, keys: vec![] });
        });
        assert!(has(&e, |e| matches!(e, E::PropertyNotApplicable { property: Property::Drawing, .. })));
        assert!(has(&e, |e| matches!(e, E::EmptyTrack { .. })));

        let e = errors(|p| bounce_anim(p).tracks[0].keys[1].value = Value::Bool(true));
        assert!(has(&e, |e| matches!(e, E::WrongValueKind { .. })));

        let e = errors(|p| bounce_anim(p).tracks[0].keys.swap(0, 1));
        assert!(has(&e, |e| matches!(e, E::KeysOutOfOrder { .. })));

        let e = errors(|p| {
            bounce_anim(p).tracks[0].keys.push(Key::new(
                Time::from_secs(2),
                Value::Number(0.0),
                Ease::Linear,
            ));
        });
        assert!(has(&e, |e| matches!(e, E::KeyOutOfRange { .. })));

        let e =
            errors(|p| bounce_anim(p).markers.push(Marker { name: "late".into(), at: Time::from_secs(5) }));
        assert!(has(&e, |e| matches!(e, E::MarkerOutOfRange { .. })));
    }

    fn body_shape(p: &mut Project) -> &mut crate::Shape {
        let body = p.compositions.get_mut(&BALL).unwrap().nodes.get_mut(&BALL_BODY).unwrap();
        let NodeKind::Shape(shape) = &mut body.kind else { panic!("the ball's body is a shape") };
        shape
    }

    #[test]
    fn lit_projects_with_lights_materials_and_relief_are_valid() {
        let mut p = sample::bounce();
        let glass = MaterialId::from_raw(1);
        p.materials.insert(glass, crate::Material::glossy("glass", 0.8, 40.0));
        p.settings.lighting = Some(crate::Lighting {
            bloom: Some(crate::Bloom::default()),
            ..crate::Lighting::new(Color::BLACK)
        });
        let shape = body_shape(&mut p);
        shape.paths[0].material = Some(glass);
        let outline = shape.paths[0].path.clone();
        shape.relief.push(crate::ReliefLayer::Soft { path: outline, lift: 4.0, width: 10.0 });
        let lamp = NodeId::from_raw(0x1a3b);
        let ball = p.compositions.get_mut(&BALL).unwrap();
        ball.nodes.insert(
            lamp,
            Node::new("lamp", NodeKind::Light(crate::Light::new(Color::WHITE, 3.0, 50.0, 5.0))),
        );
        ball.nodes.get_mut(&BALL_ROOT).unwrap().children.push(lamp);
        p.validate().unwrap();
    }

    #[test]
    fn lights_materials_relief_and_lighting_must_make_sense() {
        let e = errors(|p| body_shape(p).paths[0].material = Some(MaterialId::from_raw(9)));
        assert!(has(&e, |e| matches!(e, E::MissingMaterial { .. })));

        let e = errors(|p| {
            body_shape(p).relief.push(crate::ReliefLayer::Line {
                points: vec![Vec2::ZERO, Vec2::new(f32::NAN, 0.0)],
                width: 2.0,
                amount: 1.0,
            })
        });
        assert!(has(&e, |e| matches!(e, E::BadRelief { .. })));

        for light in [
            crate::Light::new(Color::WHITE, 1.0, 0.0, 0.0),
            crate::Light::new(Color::WHITE, f32::INFINITY, 10.0, 0.0),
        ] {
            let e = errors(|p| {
                let ball = p.compositions.get_mut(&BALL).unwrap();
                ball.nodes.insert(NodeId::from_raw(7), Node::new("lamp", NodeKind::Light(light)));
                ball.nodes.get_mut(&BALL_ROOT).unwrap().children.push(NodeId::from_raw(7));
            });
            assert!(has(&e, |e| matches!(e, E::BadLight { .. })), "{light:?}");
        }

        let e = errors(|p| {
            p.materials.insert(MaterialId::from_raw(1), crate::Material::glossy("bad", -1.0, 8.0));
        });
        assert!(has(&e, |e| matches!(e, E::BadMaterial(_))));
        for refraction in [-1.0, 65.0, f32::NAN] {
            let e = errors(|p| {
                p.materials
                    .insert(MaterialId::from_raw(1), crate::Material::glass("bad", refraction, 1.0, 8.0));
            });
            assert!(has(&e, |e| matches!(e, E::BadMaterial(_))), "{refraction}");
        }

        let e = errors(|p| {
            let bloom = crate::Bloom { radius: -4.0, ..crate::Bloom::default() };
            p.settings.lighting =
                Some(crate::Lighting { bloom: Some(bloom), ..crate::Lighting::new(Color::BLACK) });
        });
        assert!(has(&e, |e| matches!(e, E::BadLighting)));

        // A scene's own lighting is checked the same way.
        let e = errors(|p| {
            let start = p.director.start;
            let scene = p.director.states.get_mut(&start).unwrap();
            scene.lighting = Some(crate::Lighting { exposure: -1.0, ..crate::Lighting::new(Color::BLACK) });
        });
        assert!(has(&e, |e| matches!(e, E::BadSceneLighting(_))));
        assert!(!has(&e, |e| matches!(e, E::BadLighting)));
    }

    #[test]
    fn time_offset_only_on_synced_instances() {
        let e = errors(|p| {
            let a = p.compositions.get_mut(&STAGE).unwrap().animations.get_mut(&STAGE_MAIN).unwrap();
            let keys = vec![Key::new(Time::ZERO, Value::Time(Time::ZERO), Ease::Linear)];
            a.tracks.push(Track { node: FREE_BALL, property: Property::TimeOffset, keys });
        });
        assert!(has(&e, |e| matches!(e, E::PropertyNotApplicable { property: Property::TimeOffset, .. })));
    }

    fn clock(n: u64) -> crate::ClockId {
        crate::ClockId::from_raw(n)
    }

    fn with_clocks(p: &mut Project, clocks: &[(u64, &str, Option<u64>)]) {
        for &(id, name, parent) in clocks {
            let mut def = crate::ClockDef::new(name);
            def.parent = parent.map(clock);
            p.clocks.insert(clock(id), def);
        }
    }

    #[test]
    fn clocks_with_parents_are_valid() {
        let mut p = sample::bounce();
        with_clocks(&mut p, &[(1, "world", None), (2, "plants", Some(1)), (3, "ui", None)]);
        let NodeKind::Instance(i) =
            &mut p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap().kind
        else {
            unreachable!()
        };
        i.clock = Some(clock(2));
        p.validate().unwrap();
    }

    #[test]
    fn missing_clock() {
        let e = errors(|p| {
            let node = p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap();
            let NodeKind::Instance(i) = &mut node.kind else { unreachable!() };
            i.clock = Some(clock(9));
        });
        assert!(has(
            &e,
            |e| matches!(e, E::MissingClock { node, clock: c, .. } if *node == FREE_BALL && *c == clock(9))
        ));
    }

    #[test]
    fn missing_parent_clock() {
        let e = errors(|p| with_clocks(p, &[(1, "world", Some(9))]));
        assert_eq!(e, [E::MissingParentClock { clock: clock(1), parent: clock(9) }]);
    }

    #[test]
    fn recursive_clock() {
        let e = errors(|p| {
            with_clocks(p, &[(1, "a", Some(2)), (2, "b", Some(3)), (3, "c", Some(1)), (4, "d", Some(1))])
        });
        assert_eq!(e, [E::RecursiveClock(vec![clock(1), clock(2), clock(3)])], "one cycle, once");
        let e = errors(|p| with_clocks(p, &[(5, "self", Some(5))]));
        assert_eq!(e, [E::RecursiveClock(vec![clock(5)])]);
    }

    #[test]
    fn duplicate_clock_name() {
        let e = errors(|p| with_clocks(p, &[(1, "world", None), (2, "world", None)]));
        assert_eq!(e, [E::DuplicateClockName("world".into())]);
    }

    /// Two audio assets (1, 2), a font (3), and a clock (1).
    fn with_sound(p: &mut Project, sound: crate::Sound) {
        for (id, kind) in
            [(1, crate::AssetKind::Audio), (2, crate::AssetKind::Audio), (3, crate::AssetKind::Font)]
        {
            let asset = crate::Asset { name: format!("a{id}"), path: format!("assets/{id}").into(), kind };
            p.assets.insert(AssetId::from_raw(id), asset);
        }
        with_clocks(p, &[(1, "game", None)]);
        let id = crate::SoundId::from_raw(p.sounds.len() as u64 + 1);
        p.sounds.insert(id, sound);
    }

    #[test]
    fn sounds() {
        let sound = crate::Sound::file("hit", AssetId::from_raw(1));
        let sound_id = crate::SoundId::from_raw(1);
        let mut valid = sample::bounce();
        let mut two = sound.clone();
        two.sources.push(crate::SoundSource::File(AssetId::from_raw(2)));
        two.clock = Some(clock(1));
        two.volume_variation = 1.0;
        with_sound(&mut valid, two);
        valid.validate().unwrap();

        let with = |f: &dyn Fn(&mut crate::Sound)| {
            let mut s = sound.clone();
            f(&mut s);
            errors(|p| with_sound(p, s.clone()))
        };
        assert_eq!(with(&|s| s.name = " ".into()), [E::EmptySoundName(sound_id)]);
        assert_eq!(with(&|s| s.sources.clear()), [E::SoundWithoutSources(sound_id)]);
        let asset = AssetId::from_raw(9);
        assert_eq!(
            with(&|s| s.sources = vec![crate::SoundSource::File(asset)]),
            [E::SoundMissingAsset { sound: sound_id, asset }]
        );
        let font = AssetId::from_raw(3);
        assert_eq!(
            with(&|s| s.sources = vec![crate::SoundSource::File(font)]),
            [E::NotAudio { sound: sound_id, asset: font }]
        );
        let beep = crate::Synth::voice(crate::Voice::new(
            crate::Wave::Sine,
            crate::Pitch::Hz(440.0),
            crate::Envelope { decay: Time::from_ratio(1, 10), ..Default::default() },
        ));
        let mut both = sound.clone();
        both.name = "beep".into();
        both.sources.push(crate::SoundSource::Synth(Box::new(beep.clone())));
        with_sound(&mut valid, both);
        valid.validate().unwrap();
        let mut silent = beep.clone();
        silent.voices[0].envelope.decay = Time::ZERO;
        assert_eq!(
            with(&|s| s.sources = vec![crate::SoundSource::Synth(Box::new(silent.clone()))]),
            [E::BadSynth { sound: sound_id, problem: "a voice's envelope must last some time" }]
        );
        assert_eq!(
            with(&|s| s.clock = Some(clock(9))),
            [E::SoundMissingClock { sound: sound_id, clock: clock(9) }]
        );
        for bad in [
            &(|s: &mut crate::Sound| s.volume = -0.1) as &dyn Fn(&mut crate::Sound),
            &|s| s.volume = f32::NAN,
            &|s| s.pitch_variation = -1.0,
            &|s| s.volume_variation = 1.5,
        ] {
            assert_eq!(with(bad), [E::BadSoundLevels(sound_id)]);
        }
        let e = errors(|p| {
            with_sound(p, sound.clone());
            with_sound(p, sound.clone());
        });
        assert_eq!(e, [E::DuplicateSoundName("hit".into())]);

        let song = crate::song::tests::sample();
        with_sound(
            &mut valid,
            crate::Sound { clock: Some(clock(1)), ..crate::Sound::song("theme", song.clone()) },
        );
        valid.validate().unwrap();
        let mut slow = song.clone();
        slow.tempo = 1.0;
        assert_eq!(
            with(&|s| s.sources = vec![crate::SoundSource::Song(Box::new(slow.clone()))]),
            [E::BadSong { sound: sound_id, problem: "a song's tempo is 20 to 300 beats a minute" }]
        );
        assert_eq!(
            with(&|s| s.sources.push(crate::SoundSource::Song(Box::new(song.clone())))),
            [E::SongNotAlone(sound_id)]
        );
    }

    #[test]
    fn bad_tick_rate() {
        for rate in [0, 11, 13, 1024] {
            assert_eq!(errors(|p| p.settings.tick_rate = rate), [E::BadTickRate(rate)], "{rate}");
        }
        for rate in [24, 30, 50, 60, 90, 120, 144, 240] {
            let mut p = sample::bounce();
            p.settings.tick_rate = rate;
            p.validate().unwrap();
            assert_eq!(p.tick() * rate as i64, Time::from_secs(1), "{rate}");
        }
    }

    #[test]
    fn empty_action_name() {
        let e = errors(|p| {
            p.actions.insert(" ".into(), vec![]);
        });
        assert_eq!(e, [E::EmptyActionName]);
    }

    #[test]
    fn node_tags() {
        let mut valid = sample::bounce();
        valid.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap().tags =
            vec!["solid".into(), "hazard".into()];
        valid.validate().unwrap();
        valid.validate_composition(STAGE).unwrap();

        for bad in ["", "   ", " solid", "solid "] {
            let e = errors(|p| {
                p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap().tags =
                    vec![bad.into()];
            });
            assert_eq!(e, [E::BadTag { comp: STAGE, node: FREE_BALL, tag: bad.into() }], "{bad:?}");
        }

        let e = errors(|p| {
            p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap().tags =
                vec!["solid".into(), "solid".into()];
        });
        assert_eq!(e, [E::DuplicateTag { comp: STAGE, node: FREE_BALL, tag: "solid".into() }]);
    }

    #[test]
    fn errors_render_readably() {
        let e = errors(|p| bounce_anim(p).tracks[0].keys.swap(0, 1));
        let text = e[0].to_string();
        assert!(text.contains("comp_") && text.contains("anim_") && text.contains("Y"), "{text}");
    }
}
