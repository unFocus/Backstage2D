//! Random edits, shared by this crate's tests and, through the `test-util`
//! feature, by other crates' (as a dev-dependency only).

use crate::command::{Command, Command::*};
use backstage_core::animation::{Animation, Ease, Key, LoopMode, Property, Value, ValueKind};
use backstage_core::id::{AnimId, AssetId, CompId, NodeId};
use backstage_core::node::{Instance, Node, NodeFlags, NodeKind, Props, TimeMode};
use backstage_core::project::{Asset, AssetKind, Composition, Project};
use backstage_core::time::Time;
use proptest::prelude::*;

/// How many cases a slow random test runs: `usual`, unless `PROPTEST_CASES`
/// says. `ProptestConfig::with_cases` alone would ignore that variable.
pub fn cases(usual: u32) -> u32 {
    std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(usual)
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

/// One of the few scenes commands are picked for.
fn scene_id(n: usize) -> backstage_core::StateId {
    backstage_core::StateId::from_raw(0x05ce_0000 + n as u64 % 4)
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
    match which % 31 {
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
                    clock: p.clocks.keys().next().copied().filter(|_| n[2] % 2 == 1),
                })
            } else if n[3] % 4 == 1 {
                // A negative radius is invalid, and must fail cleanly.
                NodeKind::Light(backstage_core::Light::new(backstage_core::Color::WHITE, 2.0, x, 10.0))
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
        9 => SetPublishSettings(backstage_core::project::PublishSettings {
            title: if n[3] % 2 == 0 { String::new() } else { format!("t{}", n[3]) },
            output: (n[3] % 3 == 1).then(|| format!("m{}.bs2m", n[3]).into()),
        }),
        10 => SetSettings(backstage_core::project::ProjectSettings {
            tick_rate: [0, 11, 30, 60, 120][n[3] % 5],
            lighting: (n[2] % 2 == 1).then(|| backstage_core::Lighting {
                exposure: x,
                bloom: (n[2] % 4 == 1).then(backstage_core::Bloom::default),
                ..backstage_core::Lighting::new(backstage_core::Color::BLACK)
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
            let id = backstage_core::id::MaterialId::from_raw(0x9a7e_0000 + n[0] as u64 % 4);
            let material = match n[3] % 4 {
                0 => None,
                1 => Some(backstage_core::Material::glossy("m", x, 30.0)),
                2 => Some(backstage_core::Material::glass("g", 8.0, 1.0, 40.0)),
                _ => Some(backstage_core::Material::emissive("e", x.abs())),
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
                1 => Some(backstage_core::id::MaterialId::from_raw(0x9a7e_00ff)),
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
                .unwrap_or(backstage_core::id::StateId::from_raw(0x5ce0_0000));
            let lighting = (n[3] % 2 == 1).then(|| backstage_core::Lighting {
                exposure: x,
                ..backstage_core::Lighting::new(backstage_core::Color::BLACK)
            });
            SetSceneLighting { scene, lighting }
        }
        18 => {
            // Fixed IDs, so later picks find them; some are taken.
            let id = AnimId::from_raw(0x00a1_0000 + n[1] as u64 % 4);
            let mut animation = Animation::new(format!("a{}", n[3]), duration, LoopMode::Once);
            animation.tracks = tracks.to_vec();
            AddAnimation { comp, id, animation: Box::new(animation) }
        }
        19 => RemoveAnimation { comp, anim },
        21 => RenameComposition { comp, name: format!("c{}", n[3]) },
        20 => SetDefaultAnimation { comp, anim: (n[3] % 3 != 0).then_some(anim) },
        22 => {
            let name = format!("act{}", n[0] % 4);
            let keys = backstage_core::input::Key::ALL;
            let bindings =
                (0..n[2] % 3).map(|i| backstage_core::Binding::Key(keys[nth(keys.len(), n[1] + i)]));
            SetAction { name, bindings: (n[3] % 3 != 0).then(|| bindings.collect()) }
        }
        23 => {
            // Half the time one there is, and sometimes to no name.
            let names: Vec<_> = p.actions.keys().cloned().collect();
            let name = names.get(nth(names.len() * 2, n[1])).cloned().unwrap_or("act0".into());
            let to = if n[3] % 5 == 0 { String::new() } else { format!("act{}", n[3] % 5) };
            RenameAction { name, to }
        }
        24 => {
            // Few names and IDs, so some clash or run in a circle.
            let id = |n: usize| backstage_core::ClockId::from_raw(0x00c1_0000 + n as u64 % 4);
            let clock = backstage_core::project::ClockDef {
                name: format!("clock{}", n[2] % 8),
                rate: backstage_core::Rate::new((n[3] % 5) as i64, 2).expect("not negative"),
                parent: (n[1] % 2 == 1).then(|| id(n[1] / 2)),
            };
            SetClock { id: id(n[0]), clock: (n[3] % 4 != 0).then_some(clock) }
        }
        25 => {
            // Few names and IDs, as for clocks; sometimes the start scene's.
            let id = if n[0] % 5 == 0 { p.director.start } else { scene_id(n[0]) };
            let scene = backstage_core::project::Scene::new(format!("s{}", n[2] % 6), comp);
            SetScene { id, scene: (n[3] % 3 != 0).then_some(scene) }
        }
        26 => {
            let scenes: Vec<_> = p.director.states.keys().copied().collect();
            SetStartScene(scenes.get(nth(scenes.len() + 1, n[1])).copied().unwrap_or(scene_id(9)))
        }
        27 => {
            use backstage_core::graph::{Transition, Trigger};
            let scenes: Vec<_> = p.director.states.keys().copied().collect();
            let one = |i: usize| {
                let on = match n[2].wrapping_add(i) % 4 {
                    0 => Trigger::Event("go".into()),
                    1 => Trigger::Action(p.actions.keys().next().cloned().unwrap_or("act0".into())),
                    _ => Trigger::After(at),
                };
                let state = |n: usize| scenes[nth(scenes.len(), n)];
                let from = (n[1] % 3 != 0).then(|| state(n[0].wrapping_add(i)));
                Transition { from, to: state(n[1].wrapping_add(i)), on }
            };
            SetTransitions((0..n[3] % 4).map(one).collect())
        }
        28 => {
            use backstage_core::{Envelope, Pitch, Sound, SoundId, Synth, Voice, Wave};
            // Few names and IDs, and some that don't last or are too quiet.
            let envelope = Envelope { decay: Time::from_ratio((n[2] % 5) as i64, 10), ..Envelope::default() };
            let voice = Voice { volume: x + 90.0, ..Voice::new(Wave::Noise, Pitch::Hz(440.0), envelope) };
            let sound = Sound {
                clock: p.clocks.keys().next().copied().filter(|_| n[1] % 2 == 1),
                ..Sound::synth(format!("snd{}", n[1] % 6), Synth::voice(voice))
            };
            let id = SoundId::from_raw(0x0050_0000 + n[0] as u64 % 4);
            SetSound { id, sound: (n[3] % 3 != 0).then(|| Box::new(sound)) }
        }
        29 => {
            let tags = match n[3] % 5 {
                0 => Vec::new(),
                1 => vec!["solid".into()],
                2 => vec!["solid".into(), format!("t{}", n[2] % 4)],
                3 => vec!["solid".into(), "solid".into()],
                _ => vec![" bad ".into()],
            };
            SetNodeTags { comp, node, tags }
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
