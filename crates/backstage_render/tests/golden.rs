//! Golden-image regression tests: the sample project (`sample::bounce()`)
//! evaluated at fixed times and rendered on the software adapter.
//!
//! `BACKSTAGE_BLESS=1 cargo test -p backstage_render --test golden` rewrites
//! the reference images in `tests/golden/`. On a mismatch, the actual image
//! and a diff are written to `target/golden-failures/`.

use backstage_core::{AssetFiles, Time, World, evaluate, sample};
use backstage_render::{
    FALLBACK_ENV, Frame, HOVER, HeadlessGpu, MARQUEE, OFFSCREEN_FORMAT, OffscreenTarget, Overlay,
    Presentation, Renderer, SELECTION,
};
use image::{Rgba, RgbaImage};
use std::path::{Path, PathBuf};

/// A channel may differ by this much (rasterizer rounding)…
const CHANNEL_TOLERANCE: u8 = 2;
/// …and at most this many pixels may exceed it. Kept small on purpose: a
/// 1px line moving is only ~100 pixels, and a percentage budget hid that.
/// Goldens come from lavapipe; after a Mesa upgrade, review the diff images
/// and re-bless.
const MAX_BAD_PIXELS: usize = 16;

/// Renders the sample at `at` into a `size` image.
fn render(size: (u32, u32), at: Time, scale: f32) -> RgbaImage {
    render_as(Presentation::Editor, size, at, scale)
}

fn render_as(presentation: Presentation, size: (u32, u32), at: Time, scale: f32) -> RgbaImage {
    render_with(presentation, size, at, scale, |_| None, |_| Vec::new())
}

/// `outline` picks each item's outline colour, and `overlay` the marks
/// drawn over the scene, as the editor's stage does.
fn render_with(
    presentation: Presentation,
    size: (u32, u32),
    at: Time,
    scale: f32,
    outline: impl Fn(&backstage_core::DrawItem) -> Option<backstage_core::Color>,
    overlay: impl Fn(&backstage_core::Scene) -> Vec<Overlay>,
) -> RgbaImage {
    render_project(&sample::bounce(), presentation, size, at, scale, outline, overlay)
}

fn render_project(
    project: &backstage_core::Project,
    presentation: Presentation,
    size: (u32, u32),
    at: Time,
    scale: f32,
    outline: impl Fn(&backstage_core::DrawItem) -> Option<backstage_core::Color>,
    overlay: impl Fn(&backstage_core::Scene) -> Vec<Overlay>,
) -> RgbaImage {
    render_project_with(project, &AssetFiles::new(), presentation, size, at, scale, outline, overlay)
}

#[allow(clippy::too_many_arguments)]
fn render_project_with(
    project: &backstage_core::Project,
    assets: &AssetFiles,
    presentation: Presentation,
    size: (u32, u32),
    at: Time,
    scale: f32,
    outline: impl Fn(&backstage_core::DrawItem) -> Option<backstage_core::Color>,
    overlay: impl Fn(&backstage_core::Scene) -> Vec<Overlay>,
) -> RgbaImage {
    // SAFETY: set before any threads of ours read the environment.
    unsafe { std::env::set_var(FALLBACK_ENV, "1") };
    let gpu = pollster::block_on(HeadlessGpu::new("golden test")).expect("software adapter (lavapipe)");
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let mut target = OffscreenTarget::new(&gpu.device, size);
    let scene = evaluate(project, &World::default(), at);
    let outlines: Vec<_> = scene.items.iter().map(outline).collect();
    let overlay = overlay(&scene);
    let frame = Frame {
        project,
        assets,
        scene: &scene,
        scale,
        presentation,
        outlines: &outlines,
        origin_marker: None,
        overlay: &overlay,
        grid: grid_for(project),
    };
    let stride = target.stride() as usize;
    let mut image = RgbaImage::new(size.0, size.1);
    target
        .render_and_read(&gpu, &mut renderer, &frame, |pixels| {
            for (y, row) in pixels.chunks(stride).enumerate() {
                let row = &row[..size.0 as usize * 4];
                let start = y * size.0 as usize * 4;
                image.as_mut()[start..start + row.len()].copy_from_slice(row);
            }
        })
        .unwrap();
    image
}

fn check(name: &str, actual: RgbaImage) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let golden_path = dir.join(format!("{name}.png"));
    if std::env::var("BACKSTAGE_BLESS").is_ok_and(|v| v == "1") {
        std::fs::create_dir_all(&dir).unwrap();
        actual.save(&golden_path).unwrap();
        eprintln!("blessed {}", golden_path.display());
        return;
    }
    let golden = image::open(&golden_path)
        .unwrap_or_else(|e| panic!("{}: {e} (run with BACKSTAGE_BLESS=1 to create)", golden_path.display()))
        .to_rgba8();
    assert_eq!(golden.dimensions(), actual.dimensions(), "{name}: size changed");

    let mut diff = RgbaImage::new(actual.width(), actual.height());
    let mut bad = 0usize;
    for ((g, a), d) in golden.pixels().zip(actual.pixels()).zip(diff.pixels_mut()) {
        let worst = g.0.iter().zip(a.0).map(|(g, a)| g.abs_diff(a)).max().unwrap();
        if worst > CHANNEL_TOLERANCE {
            bad += 1;
            *d = Rgba([255, 0, 255, 255]);
        } else {
            *d = Rgba([a[0] / 4, a[1] / 4, a[2] / 4, 255]);
        }
    }
    if bad > MAX_BAD_PIXELS {
        let ratio = bad as f64 / (actual.width() * actual.height()) as f64;
        let out = failures_dir();
        actual.save(out.join(format!("{name}.actual.png"))).unwrap();
        diff.save(out.join(format!("{name}.diff.png"))).unwrap();
        panic!("{name}: {bad} pixels ({:.3}%) differ; see {}", ratio * 100.0, out.display());
    }
}

fn failures_dir() -> PathBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/golden-failures");
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn secs(num: i64, den: i64) -> Time {
    Time::from_ratio(num, den)
}

#[test]
fn sample_at_start() {
    check("sample_t0_550x400_1x", render((550, 400), Time::ZERO, 1.0));
}

#[test]
fn sample_mid_bounce_at_1_5x() {
    check("sample_t0_5_800x600_1_5x", render((800, 600), secs(1, 2), 1.5));
}

#[test]
fn sample_blink() {
    // At 1.6 s the eye flipbook shows its closed drawing.
    check("sample_t1_6_blink_550x400_1x", render((550, 400), secs(8, 5), 1.0));
}

#[test]
fn ground_and_free_ball_outlined() {
    use backstage_core::{Color, sample::ids};
    let image = render_with(
        Presentation::Editor,
        (550, 400),
        Time::ZERO,
        1.0,
        |item| {
            if item.node == ids::GROUND {
                Some(Color::rgb8(0x2f, 0x6f, 0xff))
            } else if item.top == ids::FREE_BALL {
                Some(Color::rgb8(0xff, 0x40, 0x40))
            } else {
                None
            }
        },
        |_| Vec::new(),
    );
    check("sample_t0_outlines_550x400_1x", image);
}

#[test]
fn selection_and_hover_boxes() {
    use backstage_core::sample::ids;
    // The ground selected (its box just outside the stage edge it shares);
    // the free ball (all of its instance's items) under the pointer.
    let image = render_editor_marks(|scene| {
        vec![
            Overlay::Box { rect: bounds(scene, &|i| i.node == ids::GROUND), color: SELECTION, outset: 2.0 },
            Overlay::Box { rect: bounds(scene, &|i| i.top == ids::FREE_BALL), color: HOVER, outset: 2.0 },
        ]
    });
    check("sample_t0_selection_hover_550x400_1x", image);
}

#[test]
fn marquee() {
    use backstage_core::Vec2;
    use backstage_render::pick::Rect;
    // Half-way across the free ball, which it would pick.
    let rect = Rect { min: Vec2::new(300.0, 60.0), max: Vec2::new(420.0, 160.0) };
    let image = render_editor_marks(|_| {
        vec![Overlay::Fill { rect, color: MARQUEE }, Overlay::Box { rect, color: SELECTION, outset: 0.0 }]
    });
    check("sample_t0_marquee_550x400_1x", image);
}

/// The grid the editor shows for `project`, if snapping is on.
fn grid_for(project: &backstage_core::Project) -> Option<backstage_render::Grid> {
    let prefs = project.editor;
    prefs
        .spatial_snap
        .then_some(backstage_render::Grid { spacing: prefs.spatial_grid, origin: backstage_core::Vec2::ZERO })
}

#[test]
fn grid() {
    let mut project = sample::bounce();
    project.editor.spatial_snap = true;
    project.editor.spatial_grid = 25.0;
    let image =
        render_project(&project, Presentation::Editor, (550, 400), Time::ZERO, 1.0, |_| None, |_| Vec::new());
    check("sample_t0_grid_550x400_1x", image);
}

/// Bounds of the items `owned` picks.
fn bounds(
    scene: &backstage_core::Scene,
    owned: &dyn Fn(&backstage_core::DrawItem) -> bool,
) -> backstage_render::pick::Rect {
    use backstage_render::pick::{Rect, item_bounds};
    scene
        .items
        .iter()
        .filter(|i| owned(i))
        .filter_map(|i| item_bounds(i, &Default::default()))
        .reduce(Rect::union)
        .unwrap()
}

/// The sample at time zero in the editor, with `marks` drawn over it.
fn render_editor_marks(marks: impl Fn(&backstage_core::Scene) -> Vec<Overlay>) -> RgbaImage {
    render_with(Presentation::Editor, (550, 400), Time::ZERO, 1.0, |_| None, marks)
}

#[test]
fn tiny_viewport() {
    check("tiny_64x64", render((64, 64), Time::ZERO, 1.0));
}

#[test]
fn sample_in_the_player() {
    // Stage fills the window between black bars; no shadow, no crosshair.
    check("sample_player_t0_800x600", render_as(Presentation::Player, (800, 600), Time::ZERO, 1.0));
}

#[test]
fn handles_on_a_rotated_node() {
    use backstage_core::sample::ids;
    use backstage_core::{Vec2, evaluate};
    use backstage_render::pick::{Rect, item_bounds_in};
    use backstage_render::{HandleKind, SELECTION};
    // The free ball turned 30° and stretched: its box turns with it.
    let mut project = sample::bounce();
    let ball = project.compositions.get_mut(&ids::STAGE).unwrap().nodes.get_mut(&ids::FREE_BALL).unwrap();
    ball.rest.transform.rotation = 30.0;
    ball.rest.transform.scale = Vec2::new(1.6, 1.0);
    let scene = evaluate(&project, &World::default(), Time::ZERO);
    let world = scene.nodes[&ids::FREE_BALL].world;
    let local = scene
        .items
        .iter()
        .filter(|i| i.top == ids::FREE_BALL)
        .filter_map(|i| item_bounds_in(i, world.inverse(), &Default::default()))
        .reduce(Rect::union)
        .unwrap();
    let corners = local.corners().map(|c| world.transform_point2(c));
    let image = render_project(
        &project,
        Presentation::Editor,
        (550, 400),
        Time::ZERO,
        1.0,
        |_| None,
        |_| {
            let mut marks = vec![Overlay::Outline { corners, color: SELECTION }];
            for i in 0..4 {
                marks.push(Overlay::Handle { at: corners[i], kind: HandleKind::Square });
                marks.push(Overlay::Handle {
                    at: (corners[i] + corners[(i + 1) % 4]) / 2.0,
                    kind: HandleKind::Square,
                });
            }
            marks.push(Overlay::Handle { at: world.transform_point2(Vec2::ZERO), kind: HandleKind::Pivot });
            marks
        },
    );
    check("sample_t0_handles_rotated_550x400_1x", image);
}

#[test]
fn shared_handles() {
    use backstage_core::Vec2;
    use backstage_core::sample::ids;
    use backstage_render::pick::Rect;
    use backstage_render::{HandleKind, SELECTION};
    // Both balls selected: a box each, and one shared box with corner
    // handles around its centre.
    let image = render_editor_marks(|scene| {
        let free = bounds(scene, &|i| i.top == ids::FREE_BALL);
        let synced = bounds(scene, &|i| i.top == ids::SYNCED_BALL);
        let shared = Rect {
            min: free.min.min(synced.min) - Vec2::splat(6.0),
            max: free.max.max(synced.max) + Vec2::splat(6.0),
        };
        let mut marks = vec![
            Overlay::Box { rect: free, color: SELECTION, outset: 2.0 },
            Overlay::Box { rect: synced, color: SELECTION, outset: 2.0 },
            Overlay::Outline { corners: shared.corners(), color: SELECTION },
        ];
        marks.extend(shared.corners().map(|at| Overlay::Handle { at, kind: HandleKind::Square }));
        marks.push(Overlay::Handle { at: (shared.min + shared.max) / 2.0, kind: HandleKind::Pivot });
        marks
    });
    check("sample_t0_shared_handles_550x400_1x", image);
}

/// Text in the repository's font: start, centred, and end aligned on a
/// guide line; bold; tabular digits; and a line scaled, turned, and tinted
/// by its node, outlined beside its plain twin.
#[test]
fn text() {
    use backstage_core::{
        Align, Asset, AssetId, AssetKind, Color, Figures, Node, NodeId, NodeKind, Paint, Props, Shape, Text,
    };
    let mut project = backstage_core::Project::blank();
    let font = AssetId::from_raw(1);
    let path = "assets/fonts/AtkinsonHyperlegibleNext-wght.ttf";
    project.assets.insert(
        font,
        Asset { name: "Atkinson Hyperlegible Next".into(), path: path.into(), kind: AssetKind::Font },
    );
    let bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../assets/fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-wght.ttf"),
    )
    .unwrap();
    let mut assets = AssetFiles::new();
    assets.insert(font, bytes);

    let ink = Color::rgb8(0x20, 0x24, 0x30);
    let line = |s: &str, size: f32, align: Align| {
        let mut t = Text::new(s, font, size, ink);
        t.align = align;
        t
    };
    let mut bold = line("Bold 800", 30.0, Align::Center);
    bold.weight = 800.0;
    let mut digits = line("1111 8888", 30.0, Align::Center);
    digits.figures = Figures::Tabular;
    let mut turned = Props::at(150.0, 340.0);
    turned.transform.rotation = -15.0;
    turned.transform.scale = backstage_core::Vec2::new(1.5, 1.5);
    turned.color.multiply = [1.0, 0.2, 0.2, 1.0];
    let guide = Shape::rect(
        backstage_core::Vec2::new(274.5, 20.0),
        backstage_core::Vec2::new(1.0, 260.0),
        Some(Paint::Solid(Color::rgb8(0x9a, 0xc8, 0xff))),
        None,
    );
    let nodes = [
        Node::new("guide", NodeKind::Shape(guide)),
        Node::new("start", NodeKind::Text(line("Start, then on", 32.0, Align::Start)))
            .with_rest(Props::at(275.0, 60.0)),
        Node::new("centre", NodeKind::Text(line("Centred", 32.0, Align::Center)))
            .with_rest(Props::at(275.0, 110.0)),
        Node::new("end", NodeKind::Text(line("Ends here", 32.0, Align::End)))
            .with_rest(Props::at(275.0, 160.0)),
        Node::new("bold", NodeKind::Text(bold)).with_rest(Props::at(275.0, 210.0)),
        Node::new("digits", NodeKind::Text(digits)).with_rest(Props::at(275.0, 260.0)),
        Node::new("turned", NodeKind::Text(Text::new("Turned", font, 24.0, Color::rgb8(0xd0, 0xd0, 0xd0))))
            .with_rest(turned),
        Node::new("outlined", NodeKind::Text(line("Outlined", 24.0, Align::Start)))
            .with_rest(Props::at(340.0, 340.0)),
    ];
    let comp = project.compositions.values_mut().next().unwrap();
    let mut ids = Vec::new();
    for (i, node) in nodes.into_iter().enumerate() {
        let id = NodeId::from_raw(1000 + i as u64);
        comp.nodes.insert(id, node);
        comp.nodes.get_mut(&comp.root).unwrap().children.push(id);
        ids.push(id);
    }
    project.validate().unwrap();
    let outlined = *ids.last().unwrap();
    let image = render_project_with(
        &project,
        &assets,
        Presentation::Player,
        (550, 400),
        Time::ZERO,
        1.0,
        |item| (item.node == outlined).then_some(Color::rgb8(0x2f, 0x7d, 0xff)),
        |_| Vec::new(),
    );
    check("text_550x400_1x", image);
}
