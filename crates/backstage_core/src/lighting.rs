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
    /// See-through: what's behind shows through, filtered by the fill.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glass: Option<Glass>,
}

/// Glass (ADR 0010): a path that shows the lit **backdrop** (everything
/// drawn before the first glass item in the frame) through it, bent by its
/// relief and filtered by its fill colour: white is clear, a colour tints.
/// It keeps its own highlights and emission. Glass doesn't show other glass
/// behind it, only the backdrop.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Glass {
    /// How far a fully tilted surface bends what's behind it, in stage
    /// units (at most [`Glass::MAX_REFRACTION`]). 0 is a flat pane.
    pub refraction: f32,
}

impl Glass {
    pub const MAX_REFRACTION: f32 = 64.0;
}

impl Default for Glass {
    fn default() -> Self {
        Self { refraction: 8.0 }
    }
}

impl Material {
    pub const DEFAULT_SHININESS: f32 = 32.0;

    /// A matte material.
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), emission: 0.0, gloss: 0.0, shininess: Self::DEFAULT_SHININESS, glass: None }
    }

    /// Glass bending what's behind by `refraction`, with highlights.
    pub fn glass(name: impl Into<String>, refraction: f32, gloss: f32, shininess: f32) -> Self {
        Self { glass: Some(Glass { refraction }), ..Self::glossy(name, gloss, shininess) }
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

    /// The bounce with a second scene on the ball, lit its own way.
    fn with_lit_scene() -> (crate::Project, crate::StateId, Lighting) {
        let mut project = crate::sample::bounce();
        let own = Lighting { exposure: 1.5, ..Lighting::new(Color::rgb8(0x20, 0x40, 0x60)) };
        let id = crate::StateId::from_raw(0x5ce2);
        project
            .director
            .states
            .insert(id, crate::project::Scene::new("Ball", crate::sample::ids::BALL).lit(own));
        (project, id, own)
    }

    #[test]
    fn scene_lighting_travels_in_project_files_and_movies() {
        let (project, _, _) = with_lit_scene();
        project.validate().unwrap();
        let files = crate::to_files(&project).unwrap();
        assert_eq!(files.iter().filter(|(_, text)| text.contains("lighting:")).count(), 1, "one scene's");
        assert_eq!(crate::from_files(&files).unwrap(), project);
        let movie = crate::read_movie(&crate::publish(&project, &crate::AssetFiles::new()).unwrap()).unwrap();
        assert_eq!(movie.project.director, project.director);

        // A scene without lighting writes none: older files are unchanged.
        let plain = crate::sample::bounce();
        assert!(crate::to_files(&plain).unwrap().iter().all(|(_, text)| !text.contains("lighting:")));
    }

    #[test]
    fn a_scene_lights_its_composition_in_place_of_the_project() {
        use crate::sample::ids::{BALL, STAGE};
        let (mut project, id, own) = with_lit_scene();
        let home = project.director.start;
        // Unlit project: only the ball's scene is lit, running or not.
        assert_eq!(project.lighting_for(Some(id), BALL), Some(own));
        assert_eq!(project.lighting_for(None, BALL), Some(own), "the editor, with no scene running");
        assert_eq!(project.lighting_for(Some(home), STAGE), None);
        // The project's lighting for scenes without their own.
        let everywhere = Lighting::new(Color::WHITE);
        project.settings.lighting = Some(everywhere);
        assert_eq!(project.lighting_for(Some(home), STAGE), Some(everywhere));
        assert_eq!(project.lighting_for(Some(home), BALL), Some(own), "a scene showing it");
        // Another scene on the ball, lit differently: the running one wins.
        let other = Lighting::new(Color::rgb8(0x80, 0, 0));
        let second = crate::StateId::from_raw(0x5ce1);
        project.director.states.insert(second, crate::project::Scene::new("Red", BALL).lit(other));
        assert_eq!(project.lighting_for(Some(second), BALL), Some(other));
        assert_eq!(project.lighting_for(Some(id), BALL), Some(own));

        // `evaluate` hands it to the renderer with the scene.
        let world = crate::World::start(&project);
        assert_eq!(crate::evaluate(&project, &world, crate::Time::ZERO).lighting, Some(everywhere));
        let empty = crate::World::default();
        assert_eq!(crate::evaluate_from(&project, &empty, BALL, crate::Time::ZERO).lighting, Some(other));
    }

    #[test]
    fn glass_is_written_only_when_set() {
        let pane = Material::glass("pane", 12.0, 1.0, 40.0);
        let text = ron::to_string(&pane).unwrap();
        assert_eq!(text, r#"(name:"pane",gloss:1.0,shininess:40.0,glass:Some((refraction:12.0)))"#);
        assert_eq!(ron::from_str::<Material>(&text).unwrap(), pane);
        assert_eq!(ron::from_str::<Glass>("()").unwrap(), Glass::default());
    }

    #[test]
    fn bloom_fills_in_what_it_leaves_out() {
        let bloom: Bloom = ron::from_str("(strength: 1.5)").unwrap();
        assert_eq!(bloom, Bloom { strength: 1.5, ..Bloom::default() });
    }
}
