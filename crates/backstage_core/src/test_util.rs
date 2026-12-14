//! Helpers shared by unit tests.

use crate::animation::{Ease, Key, LoopMode, Property, Value, ValueKind};
use crate::command::{Command, Command::*};
use crate::id::{AnimId, AssetId, CompId, NodeId};
use crate::node::{Instance, Node, NodeFlags, NodeKind, Props, TimeMode};
use crate::project::{Asset, AssetKind, Composition, Project};
use crate::time::Time;
use proptest::prelude::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

/// A fresh, empty directory under the system temp dir.
pub fn tempdir(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "backstage-core-{name}-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The logic tick tests advance worlds by.
pub const TICK: Time = Time::from_flicks(crate::time::FLICKS_PER_SECOND / 60);

/// Advances `world` by `span` of real time in 60 Hz ticks, the last one
/// partial if `span` isn't a whole number of them.
pub fn run(world: &mut crate::world::World, mut span: Time) {
    while span > Time::ZERO {
        let dt = span.min(TICK);
        world.advance(dt);
        span -= dt;
    }
}

/// Advances `world` until its root (on real time) reads `t`.
pub fn run_until(world: &mut crate::world::World, t: Time) {
    let now = world.get(world.root().expect("a root")).expect("a live root").time;
    assert!(t >= now, "worlds don't run backwards: {now:?} to {t:?}");
    run(world, t - now);
}

/// Clocks in [`clocked_sample`].
pub mod clocks {
    use crate::id::ClockId;
    pub const WORLD: ClockId = ClockId::from_raw(1);
    pub const PLANTS: ClockId = ClockId::from_raw(2);
    pub const UI: ClockId = ClockId::from_raw(3);
}

/// The sample with three clocks: `world` at half speed, `plants` under it at
/// half again, and `ui` on real time. The free ball runs on `plants`.
pub fn clocked_sample() -> Project {
    use crate::project::ClockDef;
    use crate::rate::Rate;
    use crate::sample::ids::{FREE_BALL, STAGE};
    use clocks::*;
    let half = Rate::new(1, 2).unwrap();
    let mut p = crate::sample::bounce();
    p.clocks.insert(WORLD, ClockDef::new("world").with_rate(half));
    p.clocks.insert(PLANTS, ClockDef::new("plants").with_rate(half).under(WORLD));
    p.clocks.insert(UI, ClockDef::new("ui"));
    let node = p.compositions.get_mut(&STAGE).unwrap().nodes.get_mut(&FREE_BALL).unwrap();
    let NodeKind::Instance(i) = &mut node.kind else { unreachable!() };
    i.clock = Some(PLANTS);
    p.validate().unwrap();
    p
}

/// Random numbers that [`pick`] turns into a command.
#[derive(Debug, Clone, Copy)]
pub struct Seed {
    which: u8,
    n: [usize; 4],
    x: f32,
}

pub fn seed() -> impl Strategy<Value = Seed> {
    (any::<u8>(), any::<[usize; 4]>(), -100.0f32..100.0).prop_map(|(which, n, x)| Seed { which, n, x })
}

/// Picks concrete commands for the current project from random
/// numbers, so most of them refer to things that exist. Some are
/// still invalid, which is fine: they must fail cleanly.
pub fn pick(p: &Project, seed: &Seed) -> Command {
    let Seed { which, n, x } = *seed;
    let nth = |len: usize, i: usize| i % len.max(1);
    let comps: Vec<_> = p.compositions.keys().copied().collect();
    let comp = comps[nth(comps.len(), n[0])];
    let c = &p.compositions[&comp];
    let nodes: Vec<_> = c.nodes.keys().copied().collect();
    let other = nodes[nth(nodes.len(), n[2])];
    let anims: Vec<_> = c.animations.keys().copied().collect();
    let anim = anims.get(nth(anims.len(), n[2])).copied().unwrap_or(AnimId::from_raw(1));
    // Half the time, aim at an existing track so key and track edits
    // find something to work on.
    let tracks = c.animations.get(&anim).map_or(&[][..], |a| &a.tracks[..]);
    let (node, property) = match tracks.get(nth(tracks.len(), n[1] / 2)) {
        Some(t) if n[1] % 2 == 1 => (t.node, t.property),
        _ => (nodes[nth(nodes.len(), n[1])], Property::ALL[nth(Property::ALL.len(), n[3])]),
    };
    let duration = c.animations.get(&anim).map_or(Time::from_secs(1), |a| a.duration);
    let at = Time::from_flicks(duration.flicks() / 8 * (n[3] % 9) as i64);
    let value = match property.value_kind() {
        ValueKind::Number => Value::Number(x),
        ValueKind::Bool => Value::Bool(x > 0.0),
        ValueKind::Rgba => Value::Rgba([x, 0.5, 0.5, 1.0]),
        ValueKind::Blend => Value::Blend(Default::default()),
        ValueKind::Index => Value::Index(n[3] as u32 % 3),
        ValueKind::Time => Value::Time(at),
    };
    let children = c.nodes[&other].children.len();
    let assets: Vec<_> = p.assets.keys().copied().collect();
    match which % 19 {
        0 => SetRest { comp, node, rest: Props::at(x, -x) },
        1 => SetKey { comp, anim, node, property, key: Key::new(at, value, Ease::Linear) },
        2 => {
            let at = c
                .animations
                .get(&anim)
                .and_then(|a| a.track(node, property))
                .map_or(at, |t| t.keys[nth(t.keys.len(), n[3])].at);
            RemoveKey { comp, anim, node, property, at }
        }
        3 => RemoveTrack { comp, anim, node, property },
        4 => {
            let id = NodeId::from_raw(0x00ee_0000 + n[0] as u64 % 64);
            let kind = if n[3].is_multiple_of(4) {
                NodeKind::Instance(Instance {
                    comp: comps[nth(comps.len(), n[1])],
                    time: TimeMode::Free { animation: None },
                    clock: None,
                })
            } else if n[3] % 4 == 1 {
                // A negative radius is invalid, and must fail cleanly.
                NodeKind::Light(crate::Light::new(crate::Color::WHITE, 2.0, x, 10.0))
            } else if n[3] % 4 == 2 && !assets.is_empty() {
                // Whatever kind the asset is: only a bitmap's will do, and
                // the others must fail cleanly.
                NodeKind::Bitmap(assets[nth(assets.len(), n[1])])
            } else {
                NodeKind::Group
            };
            AddNode {
                comp,
                parent: other,
                index: nth(children + 1, n[3]),
                id,
                node: Box::new(Node::new("n", kind)),
            }
        }
        5 => RemoveNode { comp, node },
        6 => MoveNode { comp, node, parent: other, index: nth(children + 1, n[3]) },
        7 => RenameNode { comp, node, name: format!("n{}", n[3]) },
        8 => SetNodeFlags {
            comp,
            node,
            flags: NodeFlags { hidden: n[3] % 2 == 1, locked: n[3] % 3 == 1, outline: n[3] % 5 == 1 },
        },
        9 => SetPublishSettings(crate::project::PublishSettings {
            title: if n[3] % 2 == 0 { String::new() } else { format!("t{}", n[3]) },
            output: (n[3] % 3 == 1).then(|| format!("m{}.bs2m", n[3]).into()),
        }),
        10 => SetSettings(crate::project::ProjectSettings {
            tick_rate: [0, 11, 30, 60, 120][n[3] % 5],
            lighting: (n[2] % 2 == 1).then(|| crate::Lighting {
                exposure: x,
                bloom: (n[2] % 4 == 1).then(crate::Bloom::default),
                ..crate::Lighting::new(crate::Color::BLACK)
            }),
            ..p.settings
        }),
        11 => {
            let id = CompId::from_raw(0x00ce_0000 + n[0] as u64 % 8);
            AddComposition(Box::new(Composition::new(
                id,
                format!("c{}", n[3]),
                NodeId::from_raw(0x00ce_1000),
            )))
        }
        12 => RemoveComposition(comps[nth(comps.len(), n[1])]),
        13 => {
            let id = AssetId::from_raw(0x00a5_0000 + n[0] as u64 % 8);
            // Some paths are taken, and some leave the project.
            let path = match n[3] % 8 {
                0 => "../outside.png".to_owned(),
                i => format!("assets/a{}.bin", i % 4),
            };
            let kind = [AssetKind::Bitmap, AssetKind::Font, AssetKind::Audio, AssetKind::Svg][n[2] % 4];
            AddAsset { id, asset: Asset { name: path.clone(), path: path.into(), kind } }
        }
        14 => RemoveAsset(
            assets.get(nth(assets.len(), n[1])).copied().unwrap_or(AssetId::from_raw(0x00a5_0000)),
        ),
        15 => {
            // Fixed IDs, so later picks find them to replace or remove (or
            // to fail to remove while a path uses them).
            let id = crate::id::MaterialId::from_raw(0x9a7e_0000 + n[0] as u64 % 4);
            let material = match n[3] % 4 {
                0 => None,
                1 => Some(crate::Material::glossy("m", x, 30.0)),
                2 => Some(crate::Material::glass("g", 8.0, 1.0, 40.0)),
                _ => Some(crate::Material::emissive("e", x.abs())),
            };
            SetMaterial { id, material }
        }
        16 => {
            // Give a shape node's paths one of the palette's materials (or
            // none, or a missing one), or try to change a node's kind.
            let mut kind = c.nodes[&node].kind.clone();
            let materials: Vec<_> = p.materials.keys().copied().collect();
            let material = match n[3] % 4 {
                0 => None,
                1 => Some(crate::id::MaterialId::from_raw(0x9a7e_00ff)),
                _ => materials.get(nth(materials.len(), n[1])).copied(),
            };
            match &mut kind {
                NodeKind::Shape(shape) => shape.paths.iter_mut().for_each(|path| path.material = material),
                NodeKind::Text(text) => text.material = material,
                _ if n[3] % 2 == 1 => kind = NodeKind::Group,
                _ => kind = NodeKind::Mask,
            }
            SetNodeKind { comp, node, kind: Box::new(kind) }
        }
        17 => {
            let scenes: Vec<_> = p.director.states.keys().copied().collect();
            let scene = scenes
                .get(nth(scenes.len() + 1, n[1]))
                .copied()
                .unwrap_or(crate::id::StateId::from_raw(0x5ce0_0000));
            let lighting = (n[3] % 2 == 1)
                .then(|| crate::Lighting { exposure: x, ..crate::Lighting::new(crate::Color::BLACK) });
            SetSceneLighting { scene, lighting }
        }
        _ => SetAnimationTiming {
            comp,
            anim,
            duration: Time::from_flicks(duration.flicks() * (1 + n[3] as i64 % 3) / 2),
            looping: LoopMode::Loop,
            step: None,
        },
    }
}
