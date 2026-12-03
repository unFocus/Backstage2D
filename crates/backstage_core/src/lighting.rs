//! Lighting as project data (ADR 0010's lighting pass, ADR 0011's
//! materials): point lights as nodes, the project's lighting settings, and
//! its palette of materials.
//!
//! None of this changes `step`. A project whose settings have no
//! [`Lighting`] draws exactly as one from before lighting existed: lights,
//! materials, and relief are ignored.

use crate::geom::Color;
use serde::{Deserialize, Serialize};

/// A point light, placed by its node's transform. Its colour is tinted by
/// the node's colour transform, and its intensity scaled by the node's
/// opacity, so a light can be animated like anything else.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Light {
    pub color: Color,
    /// How bright: past 1 is brighter than white (HDR), which bloom shows.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub intensity: f32,
    /// The distance at which it has dimmed to half, in the node's units.
    pub radius: f32,
    /// How far above the stage it hangs, in the node's units. Low lights
    /// rake across relief; high ones light it evenly.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub height: f32,
}

impl Light {
    pub fn new(color: Color, intensity: f32, radius: f32, height: f32) -> Self {
        Self { color, intensity, radius, height }
    }
}

/// How a project is lit. With none, it isn't: everything draws in its own
/// colours.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Lighting {
    /// The light everything gets, wherever it is.
    pub ambient: Color,
    /// Scales all light before the tone map.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub exposure: f32,
    /// A glow around what's brighter than white.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bloom: Option<Bloom>,
}

impl Lighting {
    pub fn new(ambient: Color) -> Self {
        Self { ambient, exposure: 1.0, bloom: None }
    }
}

/// Glow (bloom): light past `threshold` spreads about `radius` stage units
/// around it, added at `strength`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bloom {
    pub threshold: f32,
    pub strength: f32,
    pub radius: f32,
}

impl Default for Bloom {
    fn default() -> Self {
        Self { threshold: 1.0, strength: 0.6, radius: 24.0 }
    }
}

/// How a surface answers light (ADR 0011). A path's material is named by
/// [`StyledPath::material`](crate::StyledPath::material); without one it's
/// matte.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Material {
    pub name: String,
    /// The fill shines on its own at this many times its colour, unlit and
    /// undimmed. Past 1 it glows (with bloom). It lights nothing else: put a
    /// light there for that.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub emission: f32,
    /// How strong its highlights are (0 is matte).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub gloss: f32,
    /// How tight its highlights are: higher is a smaller, sharper spot.
    #[serde(default = "Material::default_shininess", skip_serializing_if = "Material::is_default_shininess")]
    pub shininess: f32,
}

impl Material {
    pub const DEFAULT_SHININESS: f32 = 32.0;

    /// A matte material.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), emission: 0.0, gloss: 0.0, shininess: Self::DEFAULT_SHININESS }
    }

    pub fn emissive(name: impl Into<String>, emission: f32) -> Self {
        Self { emission, ..Self::new(name) }
    }

    pub fn glossy(name: impl Into<String>, gloss: f32, shininess: f32) -> Self {
        Self { gloss, shininess, ..Self::new(name) }
    }

    fn default_shininess() -> f32 {
        Self::DEFAULT_SHININESS
    }

    fn is_default_shininess(v: &f32) -> bool {
        *v == Self::DEFAULT_SHININESS
    }
}

fn one() -> f32 {
    1.0
}

fn is_one(v: &f32) -> bool {
    *v == 1.0
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_left_out_of_files() {
        let light = Light::new(Color::WHITE, 1.0, 80.0, 0.0);
        assert_eq!(ron::to_string(&light).unwrap(), r##"(color:"#ffffff",radius:80.0)"##);
        let back: Light = ron::from_str(r##"(color:"#ffffff",radius:80.0)"##).unwrap();
        assert_eq!(back, light);
        let matte = Material::new("felt");
        assert_eq!(ron::to_string(&matte).unwrap(), r#"(name:"felt")"#);
        assert_eq!(ron::from_str::<Material>(r#"(name:"felt")"#).unwrap(), matte);
        let lighting = Lighting::new(Color::BLACK);
        assert_eq!(ron::to_string(&lighting).unwrap(), r##"(ambient:"#000000")"##);
    }

    /// A lit sample: lighting with bloom, a glossy material on the ball's
    /// body, relief under it, and a light in the ball.
    fn lit_sample() -> crate::Project {
        use crate::sample::ids::*;
        use crate::{MaterialId, Node, NodeId, NodeKind, ReliefLayer};
        let mut project = crate::sample::bounce();
        project.settings.lighting =
            Some(Lighting { bloom: Some(Bloom::default()), ..Lighting::new(Color::BLACK) });
        let gloss = MaterialId::from_raw(1);
        project.materials.insert(gloss, Material::glossy("gloss", 0.5, 20.0));
        let ball = project.compositions.get_mut(&BALL).unwrap();
        let NodeKind::Shape(shape) = &mut ball.nodes.get_mut(&BALL_BODY).unwrap().kind else {
            unreachable!()
        };
        shape.paths[0].material = Some(gloss);
        shape.relief.push(ReliefLayer::Soft { path: shape.paths[0].path.clone(), lift: 6.0, width: 12.0 });
        let lamp = NodeId::from_raw(0x1a3b);
        ball.nodes
            .insert(lamp, Node::new("lamp", NodeKind::Light(Light::new(Color::WHITE, 2.0, 80.0, 20.0))));
        ball.nodes.get_mut(&BALL_ROOT).unwrap().children.push(lamp);
        project
    }

    #[test]
    fn lighting_travels_in_project_files_and_movies() {
        let project = lit_sample();
        project.validate().unwrap();
        let files = crate::to_files(&project).unwrap();
        assert!(files.last().unwrap().1.contains("materials:"), "in project.ron");
        assert!(files.last().unwrap().1.contains("lighting:"));
        assert_eq!(crate::from_files(&files).unwrap(), project);

        let movie = crate::read_movie(&crate::publish(&project, &crate::AssetFiles::new()).unwrap()).unwrap();
        assert_eq!(movie.project.materials, project.materials);
        assert_eq!(movie.project.settings, project.settings);
        assert_eq!(movie.project.compositions, crate::movie::strip_for_publishing(&project).compositions);
    }

    #[test]
    fn bloom_fills_in_what_it_leaves_out() {
        let bloom: Bloom = ron::from_str("(strength: 1.5)").unwrap();
        assert_eq!(bloom, Bloom { strength: 1.5, ..Bloom::default() });
    }
}
