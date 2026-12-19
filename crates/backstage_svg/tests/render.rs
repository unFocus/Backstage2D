//! Imported SVGs look like the SVG: each fixture drawn by our renderer (the
//! player's presentation, on the software adapter) and by resvg, compared
//! pixel by pixel, plus a checked-in golden of the artist-style fixture.
//!
//! On a mismatch, both images and a diff go to `target/golden-failures/`.
//! `BACKSTAGE_BLESS=1 cargo test -p backstage_svg --test render` rewrites the
//! golden.

use backstage_core::{AssetFiles, Color, CompId, NodeId, Project, Time, World, evaluate};
use backstage_render::golden::{self, image::RgbaImage};
use backstage_render::{Frame, Presentation};
use std::path::{Path, PathBuf};

/// Drawn at twice the file's size, so edges are a small part of the picture.
const SCALE: f32 = 2.0;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{name}.svg", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

/// A project whose home is the imported file, on a white stage its size.
fn project_of(bytes: &[u8], name: &str) -> Project {
    let svg = backstage_svg::import(bytes, name).unwrap();
    let mut project = Project::blank();
    project.settings.stage_width = svg.size.x.round() as u32;
    project.settings.stage_height = svg.size.y.round() as u32;
    project.settings.background = Color::rgb8(255, 255, 255);
    let id = CompId::from_raw(1);
    let mut next = 0x100;
    let comp = svg.into_composition(id, NodeId::from_raw(0x10), || {
        next += 1;
        NodeId::from_raw(next)
    });
    project.compositions = [(id, comp)].into();
    project.director.states.values_mut().for_each(|scene| scene.comp = id);
    project.validate().unwrap();
    project
}

fn ours(project: &Project) -> RgbaImage {
    let scene = evaluate(project, &World::default(), Time::ZERO);
    let size = (
        (project.settings.stage_width as f32 * SCALE) as u32,
        (project.settings.stage_height as f32 * SCALE) as u32,
    );
    let frame = Frame {
        project,
        assets: &AssetFiles::new(),
        scene: &scene,
        scale: 1.0,
        presentation: Presentation::Player,
        framing: None,
        outlines: &[],
        origin_marker: None,
        overlay: &[],
        grid: None,
        view: backstage_core::ViewMode::Lit,
        preview_light: None,
    };
    golden::render(&frame, size)
}

fn theirs(bytes: &[u8], size: (u32, u32)) -> RgbaImage {
    let tree = usvg::Tree::from_data(bytes, &usvg::Options::default(), &usvg::Resolvers::default()).unwrap();
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size.0, size.1).unwrap();
    pixmap.fill(resvg::tiny_skia::Color::WHITE);
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(SCALE, SCALE), &mut pixmap.as_mut());
    // Opaque on white, so premultiplied is straight.
    RgbaImage::from_raw(size.0, size.1, pixmap.data().to_vec()).unwrap()
}

fn failures_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/golden-failures");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The mean difference per channel, 0..255, and the share of pixels that
/// differ by more than a quarter (whole shapes in the wrong place, not
/// edges or colour spaces).
fn compare(name: &str, ours: &RgbaImage, theirs: &RgbaImage) -> (f64, f64) {
    let mut diff = RgbaImage::new(ours.width(), ours.height());
    let (mut total, mut far) = (0u64, 0usize);
    for ((a, b), d) in ours.pixels().zip(theirs.pixels()).zip(diff.pixels_mut()) {
        let worst = (0..3).map(|i| a.0[i].abs_diff(b.0[i])).max().unwrap();
        total += (0..3).map(|i| a.0[i].abs_diff(b.0[i]) as u64).sum::<u64>();
        if worst > 64 {
            far += 1;
        }
        d.0 = [worst, worst, worst, 255];
    }
    let pixels = (ours.width() * ours.height()) as f64;
    let result = (total as f64 / (pixels * 3.0), far as f64 / pixels);
    if std::env::var("BACKSTAGE_SVG_KEEP").is_ok_and(|v| v == "1") {
        let out = failures_dir();
        ours.save(out.join(format!("svg_{name}.ours.png"))).unwrap();
        theirs.save(out.join(format!("svg_{name}.resvg.png"))).unwrap();
        diff.save(out.join(format!("svg_{name}.diff.png"))).unwrap();
    }
    eprintln!("{name}: mean {:.2}/255, {:.3}% far", result.0, result.1 * 100.0);
    result
}

fn looks_like_resvg(name: &str) {
    let bytes = fixture(name);
    let ours = ours(&project_of(&bytes, name));
    let theirs = theirs(&bytes, ours.dimensions());
    let (mean, far) = compare(name, &ours, &theirs);
    if mean > 2.0 || far > 0.005 {
        let out = failures_dir();
        ours.save(out.join(format!("svg_{name}.ours.png"))).unwrap();
        theirs.save(out.join(format!("svg_{name}.resvg.png"))).unwrap();
        panic!("{name}: mean difference {mean:.2}/255, {:.3}% far off; see {}", far * 100.0, out.display());
    }
}

#[test]
fn transforms_look_like_resvg() {
    looks_like_resvg("transforms");
}

#[test]
fn styles_look_like_resvg() {
    looks_like_resvg("styles");
}

#[test]
fn gradients_look_like_resvg() {
    looks_like_resvg("gradients");
}

#[test]
fn brick_looks_like_resvg() {
    looks_like_resvg("brick");
}

#[test]
fn brick_golden() {
    let image = ours(&project_of(&fixture("brick"), "brick"));
    golden::check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden"), "brick", &image);
}
