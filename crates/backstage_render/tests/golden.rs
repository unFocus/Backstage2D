//! Golden-image regression tests: the sample project (`sample::bounce()`)
//! evaluated at fixed times and rendered on the software adapter.
//!
//! `BACKSTAGE_BLESS=1 cargo test -p backstage_render --test golden` rewrites
//! the reference images in `tests/golden/`. On a mismatch, the actual image
//! and a diff are written to `target/golden-failures/`.

use backstage_core::{AssetFiles, Time, World, evaluate, sample};
use backstage_render::golden::{self, image::RgbaImage};
use backstage_render::{Frame, HOVER, MARQUEE, Overlay, Presentation, SELECTION};
use std::path::Path;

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
    render_project_with(project, &AssetFiles::new(), presentation, size, at, scale, outline, overlay, None)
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
    grid: Option<backstage_render::Grid>,
) -> RgbaImage {
    let scene = evaluate(project, &World::default(), at);
    let outlines: Vec<_> = scene.items.iter().map(outline).collect();
    let overlay = overlay(&scene);
    let frame = Frame {
        project,
        assets,
        scene: &scene,
        scale,
        presentation,
        framing: None,
        outlines: &outlines,
        origin_marker: None,
        overlay: &overlay,
        grid,
        view: backstage_core::ViewMode::Lit,
        preview_light: None,
    };
    golden::render(&frame, size)
}

fn check(name: &str, actual: RgbaImage) {
    golden::check(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden"), name, &actual);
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

/// The grid the editor shows with spatial snapping on, every 25 px.
#[test]
fn grid() {
    let grid = backstage_render::Grid {
        spacing: backstage_core::Vec2::splat(25.0),
        origin: backstage_core::Vec2::ZERO,
    };
    let image = render_project_with(
        &sample::bounce(),
        &AssetFiles::new(),
        Presentation::Editor,
        (550, 400),
        Time::ZERO,
        1.0,
        |_| None,
        |_| Vec::new(),
        Some(grid),
    );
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
        None,
    );
    check("text_550x400_1x", image);
}

/// A lit project (ADR 0010): a dim room, a warm light hanging over a glossy
/// pillowed plate and its turned copy, a matte domed disc, a groove and a
/// ridge, and a hot pink stripe that glows (bloom).
fn lit_project() -> backstage_core::Project {
    use backstage_core::shape::rect_path;
    use backstage_core::{
        Bloom, Color, Light, Lighting, Material, MaterialId, Node, NodeId, NodeKind, Paint, Props,
        ReliefLayer, Shape, Vec2,
    };
    let mut project = backstage_core::Project::blank();
    project.settings.stage_width = 400;
    project.settings.stage_height = 300;
    project.settings.background = Color::rgb8(0x48, 0x50, 0x60);
    project.settings.lighting = Some(Lighting {
        bloom: Some(Bloom { threshold: 1.0, strength: 0.8, radius: 16.0 }),
        ..Lighting::new(Color::rgb8(0x30, 0x30, 0x38))
    });
    let (gloss, glow) = (MaterialId::from_raw(1), MaterialId::from_raw(2));
    project.materials.insert(gloss, Material::glossy("gloss", 1.0, 24.0));
    project.materials.insert(glow, Material::emissive("glow", 4.0));

    let solid = |c: u32| Some(Paint::Solid(Color::rgb8((c >> 16) as u8, (c >> 8) as u8, c as u8)));
    let mut plate = Shape::rect(Vec2::new(-50.0, -30.0), Vec2::new(100.0, 60.0), solid(0x3d7fd0), None);
    plate.paths[0].material = Some(gloss);
    plate.relief = vec![
        ReliefLayer::Soft {
            path: rect_path(Vec2::new(-50.0, -30.0), Vec2::new(100.0, 60.0)),
            lift: 10.0,
            width: 18.0,
        },
        ReliefLayer::Line {
            points: vec![Vec2::new(-35.0, 0.0), Vec2::new(35.0, 0.0)],
            width: 4.0,
            amount: -4.0,
        },
    ];
    let mut disc = Shape::ellipse(Vec2::ZERO, Vec2::splat(35.0), solid(0xd8c8a0), None);
    disc.relief = vec![ReliefLayer::Over { path: disc.paths[0].path.clone(), lift: 12.0, dome: 12.0 }];
    let mut stripe = Shape::rect(Vec2::new(-120.0, -4.0), Vec2::new(240.0, 8.0), solid(0xff3080), None);
    stripe.paths[0].material = Some(glow);
    let mut turned = Props::at(110.0, 210.0);
    turned.transform.rotation = 90.0;
    let nodes = [
        Node::new("plate", NodeKind::Shape(plate.clone())).with_rest(Props::at(100.0, 100.0)),
        Node::new("turned", NodeKind::Shape(plate)).with_rest(turned),
        Node::new("disc", NodeKind::Shape(disc)).with_rest(Props::at(290.0, 120.0)),
        Node::new("stripe", NodeKind::Shape(stripe)).with_rest(Props::at(260.0, 250.0)),
        Node::new("lamp", NodeKind::Light(Light::new(Color::rgb8(0xff, 0xd8, 0xa0), 3.0, 140.0, 50.0)))
            .with_rest(Props::at(200.0, 70.0)),
    ];
    let comp = project.compositions.values_mut().next().unwrap();
    for (i, node) in nodes.into_iter().enumerate() {
        let id = NodeId::from_raw(2000 + i as u64);
        comp.nodes.insert(id, node);
        comp.nodes.get_mut(&comp.root).unwrap().children.push(id);
    }
    project.validate().unwrap();
    project
}

#[test]
fn lit_relief_gloss_and_glow() {
    let project = lit_project();
    let image =
        render_project(&project, Presentation::Player, (400, 300), Time::ZERO, 1.0, |_| None, |_| Vec::new());
    check("lit_400x300_1x", image);
}

/// Shapes cut out of the plate and the disc (DE-3): the plate behind shows
/// through, and relief made from an outline rises from the hole's edge too.
#[test]
fn lit_holes() {
    use backstage_core::{Color, Node, NodeId, NodeKind, Paint, Props, Shape, Vec2};
    use backstage_edit::{At, Combine, combine_shapes};
    let mut project = lit_project();
    let comp = project.home();
    let paint = || Some(Paint::Solid(Color::WHITE));
    let ids = [NodeId::from_raw(3000), NodeId::from_raw(3001)];
    let round = Shape::ellipse(Vec2::ZERO, Vec2::splat(14.0), paint(), None);
    let bar = Shape::rect(Vec2::new(-8.0, -20.0), Vec2::new(16.0, 60.0), paint(), None);
    let composition = project.compositions.get_mut(&comp).unwrap();
    for (id, shape, at) in [(ids[0], round, Props::at(290.0, 120.0)), (ids[1], bar, Props::at(125.0, 110.0))]
    {
        composition.nodes.insert(id, Node::new("cutter", NodeKind::Shape(shape)).with_rest(at));
        composition.nodes.get_mut(&composition.root).unwrap().children.push(id);
    }
    let now = At { anim: None, clock: Time::ZERO };
    let cut = combine_shapes(&project, comp, &now, &ids, Combine::CutOut).unwrap();
    cut.command.apply(&mut project).unwrap();
    let image =
        render_project(&project, Presentation::Player, (400, 300), Time::ZERO, 1.0, |_| None, |_| Vec::new());
    check("lit_holes_400x300_1x", image);
}

/// Per-scene lighting (ADR 0010): the renderer lights by the evaluated
/// scene's lighting, so lighting on the scene draws exactly as the same
/// lighting on the project, and a scene's lighting beats the project's.
#[test]
fn a_scene_lit_its_own_way_draws_by_its_lighting() {
    let draw = |project: &backstage_core::Project| {
        render_project(project, Presentation::Player, (400, 300), Time::ZERO, 1.0, |_| None, |_| Vec::new())
    };
    let lit = lit_project();
    let lighting = lit.settings.lighting.unwrap();
    let start = lit.director.start;
    let mut by_scene = lit.clone();
    by_scene.settings.lighting = None;
    by_scene.director.states.get_mut(&start).unwrap().lighting = Some(lighting);
    assert!(draw(&by_scene) == draw(&lit), "the scene's lighting draws as the project's");

    let mut overridden = lit.clone();
    overridden.settings.lighting =
        Some(backstage_core::Lighting { ambient: backstage_core::Color::WHITE, ..lighting });
    overridden.director.states.get_mut(&start).unwrap().lighting = Some(lighting);
    assert!(draw(&overridden) == draw(&lit), "the scene's beats the project's");
    let mut project_only = overridden.clone();
    project_only.director.states.get_mut(&start).unwrap().lighting = None;
    assert!(draw(&project_only) != draw(&lit), "a brighter ambient shows");
}

#[test]
fn lit_in_the_editor_keeps_its_marks_unlit() {
    let project = lit_project();
    let image = render_project(
        &project,
        Presentation::Editor,
        (500, 400),
        Time::ZERO,
        1.0,
        |_| None,
        |scene| {
            let plate = scene.items[0].node;
            let rect = bounds(scene, &|i| i.node == plate);
            vec![Overlay::Box { rect, color: SELECTION, outset: 1.0 }]
        },
    );
    check("lit_editor_500x400_1x", image);
}

/// Glass (ADR 0010): three panes over a backdrop of glowing stripes and a
/// checked floor. A pillowed, tinted pane bends the stripes at its edges; a
/// ribbed clear one bends them along its ribs; a flat one only filters them.
/// A light gives the panes highlights, and a matte disc drawn after the glass
/// covers it.
fn glass_project() -> backstage_core::Project {
    use backstage_core::shape::rect_path;
    use backstage_core::{
        Bloom, Color, Light, Lighting, Material, MaterialId, Node, NodeId, NodeKind, Paint, Props,
        ReliefLayer, Shape, StyledPath, Vec2,
    };
    let mut project = backstage_core::Project::blank();
    project.settings.stage_width = 400;
    project.settings.stage_height = 300;
    project.settings.background = Color::rgb8(0x30, 0x30, 0x38);
    project.settings.lighting = Some(Lighting {
        bloom: Some(Bloom { threshold: 1.0, strength: 0.6, radius: 12.0 }),
        ..Lighting::new(Color::rgb8(0x60, 0x60, 0x68))
    });
    let (glow, pane, flat) = (MaterialId::from_raw(1), MaterialId::from_raw(2), MaterialId::from_raw(3));
    project.materials.insert(glow, Material::emissive("glow", 2.0));
    project.materials.insert(pane, Material::glass("pane", 14.0, 1.5, 48.0));
    project.materials.insert(flat, Material::glass("flat", 0.0, 1.5, 48.0));
    let solid = |c: u32| Some(Paint::Solid(Color::rgb8((c >> 16) as u8, (c >> 8) as u8, c as u8)));

    // The backdrop: a checked floor and glowing stripes.
    let mut checks = Shape::default();
    for row in 0..15 {
        for col in 0..20 {
            if (row + col) % 2 == 0 {
                let at = Vec2::new(col as f32 * 20.0, row as f32 * 20.0);
                checks.paths.push(StyledPath::new(rect_path(at, Vec2::splat(20.0)), solid(0x5a5048), None));
            }
        }
    }
    let mut stripes = Shape::default();
    for (i, color) in [0xff3040, 0x30ff60, 0x4060ff, 0xffd030].into_iter().enumerate() {
        let path = rect_path(Vec2::new(30.0 + i as f32 * 100.0, 0.0), Vec2::new(10.0, 300.0));
        stripes.paths.push(StyledPath::new(path, solid(color), None).with_material(glow));
        let path = rect_path(Vec2::new(0.0, 60.0 + i as f32 * 60.0), Vec2::new(400.0, 3.0));
        stripes.paths.push(StyledPath::new(path, solid(0xc0c0c0), None));
    }

    let outline = |size: Vec2| rect_path(-size / 2.0, size);
    let pane_shape = |size: Vec2, fill: u32, material: MaterialId, relief: Vec<ReliefLayer>| {
        let mut shape = Shape::single(outline(size), solid(fill), None);
        shape.paths[0].material = Some(material);
        shape.relief = relief;
        shape
    };
    let size = Vec2::new(110.0, 150.0);
    let pillow = pane_shape(
        size,
        0xa0e8ff,
        pane,
        vec![ReliefLayer::Soft { path: outline(size), lift: 10.0, width: 30.0 }],
    );
    let ribs = (0..7)
        .map(|i| {
            let x = -45.0 + i as f32 * 15.0;
            ReliefLayer::Line {
                points: vec![Vec2::new(x, -75.0), Vec2::new(x, 75.0)],
                width: 7.0,
                amount: 4.0,
            }
        })
        .collect();
    let ribbed = pane_shape(size, 0xffffff, pane, ribs);
    let plain = pane_shape(size, 0xffb0d0, flat, Vec::new());
    let disc = Shape::ellipse(Vec2::ZERO, Vec2::splat(18.0), solid(0xe0d0b0), None);
    let nodes = [
        Node::new("checks", NodeKind::Shape(checks)),
        Node::new("stripes", NodeKind::Shape(stripes)),
        Node::new("pillow", NodeKind::Shape(pillow)).with_rest(Props::at(75.0, 150.0)),
        Node::new("ribbed", NodeKind::Shape(ribbed)).with_rest(Props::at(200.0, 150.0)),
        Node::new("plain", NodeKind::Shape(plain)).with_rest(Props::at(325.0, 150.0)),
        Node::new("disc", NodeKind::Shape(disc)).with_rest(Props::at(255.0, 215.0)),
        Node::new("lamp", NodeKind::Light(Light::new(Color::WHITE, 2.0, 200.0, 60.0)))
            .with_rest(Props::at(140.0, 40.0)),
    ];
    let comp = project.compositions.values_mut().next().unwrap();
    for (i, node) in nodes.into_iter().enumerate() {
        let id = NodeId::from_raw(3000 + i as u64);
        comp.nodes.insert(id, node);
        comp.nodes.get_mut(&comp.root).unwrap().children.push(id);
    }
    project.validate().unwrap();
    project
}

#[test]
fn glass_bends_and_filters_the_backdrop() {
    let project = glass_project();
    let image =
        render_project(&project, Presentation::Player, (400, 300), Time::ZERO, 1.0, |_| None, |_| Vec::new());
    check("glass_400x300_1x", image);
}

/// The lit sample (`sample::lit()`, `samples/lit.bs2d`): glowing balls
/// lighting a glossy, grooved ground, pulsing stripes, and glass panes over
/// them, as the player shows it.
#[test]
fn lit_sample() {
    let project = sample::lit();
    let image =
        render_project(&project, Presentation::Player, (550, 400), secs(5, 4), 1.0, |_| None, |_| Vec::new());
    check("lit_sample_550x400_1x", image);
}

/// The brick breaker's paddle and stone brick, remade by hand in the editor
/// from SVGs (`samples/remade.bs2d`, the drawing spec's acceptance check):
/// the art, its materials, and its relief all come from the saved files.
#[test]
fn remade_sample() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../samples/remade.bs2d");
    let project = backstage_core::io::load(&dir).unwrap();
    let assets = backstage_core::io::load_asset_files(&project, &dir).unwrap();
    let image = render_project_with(
        &project,
        &assets,
        Presentation::Player,
        (550, 400),
        Time::ZERO,
        1.0,
        |_| None,
        |_| Vec::new(),
        None,
    );
    check("remade_sample_550x400_1x", image);
}

/// A lit project as the editor's stage shows it in `view` (DE-51), with the
/// preview light at `preview` (DE-50).
fn render_view(
    project: &backstage_core::Project,
    view: backstage_core::ViewMode,
    preview: Option<backstage_core::Vec2>,
) -> RgbaImage {
    let scene = evaluate(project, &World::default(), Time::ZERO);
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
        view,
        preview_light: preview,
    };
    golden::render(&frame, (400, 300))
}

/// Unlit (DE-51): the art in its own colours, as if the project had no
/// lighting.
#[test]
fn the_unlit_view_draws_as_without_lighting() {
    let project = lit_project();
    let mut unlit = project.clone();
    unlit.settings.lighting = None;
    let image = render_view(&project, backstage_core::ViewMode::Unlit, None);
    assert!(image == render_view(&unlit, backstage_core::ViewMode::Lit, None), "unlit is the art alone");
    assert!(image != render_view(&project, backstage_core::ViewMode::Lit, None), "and lit isn't");
}

/// The height view (DE-51): the plates' pillows and groove, the disc's dome,
/// in grey; the flat stripe and background black.
#[test]
fn height_view() {
    check("view_height_400x300", render_view(&lit_project(), backstage_core::ViewMode::Height, None));
}

/// The normals view (DE-51): a normal map's colours, flat as lavender, the
/// plates' edges tilting red and green both ways (one plate turned).
#[test]
fn normals_view() {
    check("view_normals_400x300", render_view(&lit_project(), backstage_core::ViewMode::Normals, None));
}

/// The materials view (DE-51): glossy plates green, the glowing stripe red,
/// the matte disc grey; in the glass project, panes cyan (glass and gloss).
#[test]
fn materials_view() {
    use backstage_core::ViewMode::Materials;
    check("view_materials_400x300", render_view(&lit_project(), Materials, None));
    check("view_materials_glass_400x300", render_view(&glass_project(), Materials, None));
}

/// The preview light (DE-50): a low white light at the pointer, beside the
/// lamp, rakes across the disc's dome from its lower left.
#[test]
fn preview_light() {
    let project = lit_project();
    let at = backstage_core::Vec2::new(250.0, 170.0);
    let image = render_view(&project, backstage_core::ViewMode::Lit, Some(at));
    assert!(image != render_view(&project, backstage_core::ViewMode::Lit, None), "the light shows");
    check("preview_light_400x300", image);
}

/// Lights on the editor's stage (DE-40): a white light hovered, with its
/// radius ring and its height as a fainter dashed ring, and an orange one
/// unmarked but for its sun; at 2x the marks keep their size on screen.
#[test]
fn light_markers() {
    use backstage_core::Vec2;
    let marks = |_: &backstage_core::Scene| {
        let at = Vec2::new(150.0, 120.0);
        vec![
            Overlay::Circle { center: at, radius: 90.0, color: SELECTION, dashed: false },
            Overlay::Circle { center: at, radius: 40.0, color: HOVER, dashed: true },
            Overlay::LightMarker { at, color: [1.0, 1.0, 1.0, 1.0] },
            Overlay::LightMarker { at: Vec2::new(420.0, 300.0), color: [1.0, 0.6, 0.2, 1.0] },
        ]
    };
    check(
        "light_markers_550x400_1x",
        render_with(Presentation::Editor, (550, 400), Time::ZERO, 1.0, |_| None, marks),
    );
    check(
        "light_markers_1100x800_2x",
        render_with(Presentation::Editor, (1100, 800), Time::ZERO, 2.0, |_| None, marks),
    );
}

/// A path being edited (DE-4): corners as squares, smooth points as discs,
/// selected ones filled, and a handle on its arm; the same size at 2x.
#[test]
fn point_marks() {
    use backstage_core::Vec2;
    use backstage_render::PointMark;
    let marks = |_: &backstage_core::Scene| {
        let at = |x: f32, y: f32| Vec2::new(x, y);
        let line = |from, to| Overlay::Segment { from, to, color: SELECTION };
        let point = |at, kind| Overlay::Point { at, kind };
        vec![
            line(at(60.0, 60.0), at(200.0, 60.0)),
            line(at(200.0, 60.0), at(260.0, 140.0)),
            line(at(140.0, 200.0), at(260.0, 140.0)),
            line(at(140.0, 200.0), at(60.0, 60.0)),
            line(at(260.0, 140.0), at(280.0, 200.0)),
            point(at(280.0, 200.0), PointMark::Handle),
            point(at(60.0, 60.0), PointMark::Corner { selected: false }),
            point(at(200.0, 60.0), PointMark::Corner { selected: true }),
            point(at(260.0, 140.0), PointMark::Smooth { selected: true }),
            point(at(140.0, 200.0), PointMark::Smooth { selected: false }),
        ]
    };
    for (name, size, scale) in
        [("point_marks_550x400_1x", (550, 400), 1.0), ("point_marks_1100x800_2x", (1100, 800), 2.0)]
    {
        check(name, render_with(Presentation::Editor, size, Time::ZERO, scale, |_| None, marks));
    }
}

/// A shape edited in place, as a drag's preview does, is drawn as it is now
/// once the renderer is told, though its address is the same.
#[test]
fn a_shape_changed_in_place_is_redrawn() {
    use backstage_core::{NodeKind, Vec2, sample::ids};
    use backstage_edit::outline;
    use backstage_render::{OFFSCREEN_FORMAT, OffscreenTarget, Renderer};
    let gpu = golden::gpu();
    let mut renderer = Renderer::new(&gpu.device, OFFSCREEN_FORMAT);
    let mut project = sample::lit();
    let draw = |renderer: &mut Renderer, project: &backstage_core::Project| {
        let mut target = OffscreenTarget::new(&gpu.device, (550, 400));
        let scene = evaluate(project, &World::default(), Time::ZERO);
        let assets = AssetFiles::new();
        let frame = Frame {
            project,
            assets: &assets,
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
        let mut pixels = Vec::new();
        target.render_and_read(&gpu, renderer, &frame, |p| pixels = p.to_vec()).unwrap();
        pixels
    };
    let before = draw(&mut renderer, &project);
    let root = project.compositions.get_mut(&ids::STAGE).unwrap();
    let NodeKind::Shape(ground) = &mut root.nodes.get_mut(&ids::GROUND).unwrap().kind else { panic!() };
    let points = vec![outline::PointId { path: 0, contour: 0, point: 0 }];
    let edit = outline::PointEdit::Move { points, delta: Vec2::new(60.0, -40.0) };
    *ground = outline::edited(ground, &edit).unwrap();
    renderer.redraft_shape(&project, ground_of(&project));
    let after = draw(&mut renderer, &project);
    assert!(before != after);
    let fresh = draw(&mut Renderer::new(&gpu.device, OFFSCREEN_FORMAT), &project);
    assert!(after == fresh, "the art and its relief both");

    // A copy a drag has just made, with relief too slow to keep up with: a
    // draft from its first frame.
    let mut copy = Box::new(project.clone());
    let root = copy.compositions.get_mut(&ids::STAGE).unwrap();
    let NodeKind::Shape(ground) = &mut root.nodes.get_mut(&ids::GROUND).unwrap().kind else { panic!() };
    let path = backstage_core::shape::ellipse_path(Vec2::ZERO, Vec2::splat(400.0));
    ground.paths[0].path.clone_from(&path);
    ground.relief = vec![backstage_core::ReliefLayer::Soft { path, lift: 30.0, width: 60.0 }];
    renderer.redraft_shape(&copy, ground_of(&copy));
    let first = draw(&mut renderer, &copy);
    renderer.redraft_shape(&copy, ground_of(&copy));
    assert!(first == draw(&mut renderer, &copy), "the first frame is a draft, as the next is");
    assert!(first != draw(&mut Renderer::new(&gpu.device, OFFSCREEN_FORMAT), &copy));
}

fn ground_of(project: &backstage_core::Project) -> &backstage_core::Shape {
    use backstage_core::{NodeKind, sample::ids};
    let NodeKind::Shape(shape) = &project.compositions[&ids::STAGE].nodes[&ids::GROUND].kind else {
        panic!()
    };
    shape
}

/// Zoomed to 1600% (EP-18) on a disc's edge, beside an outlined one, with a
/// handle and the grid: the curve is smooth, and the outline, handle, and
/// grid lines are as thin as at 100%.
#[test]
fn zoomed_in() {
    use backstage_core::{Color, Paint, Vec2, sample::ids};
    use backstage_render::{Framing, Grid, HandleKind};
    let mut project = sample::bounce();
    let root = project.compositions.get_mut(&ids::STAGE).unwrap();
    let disc = |x: f32, color| {
        backstage_core::Shape::ellipse(
            Vec2::new(x, 100.0),
            Vec2::splat(40.0),
            Some(Paint::Solid(color)),
            None,
        )
    };
    let mut shape = disc(100.0, Color::rgb8(0xe0, 0x70, 0x30));
    shape.paths.truncate(1);
    root.nodes.get_mut(&ids::GROUND).unwrap().kind = backstage_core::NodeKind::Shape(shape);
    let mut scene = evaluate(&project, &World::default(), Time::ZERO);
    scene.items.retain(|i| i.node == ids::GROUND);
    let mut other = scene.items[0].clone();
    let outlined = disc(100.0, Color::BLACK);
    other.content = backstage_core::DrawContent::Shape(&outlined);
    other.transform.translation.x += 4.0;
    scene.items.push(other);
    // The disc's right edge, wherever the node puts it.
    let edge = scene.items[0].transform.transform_point2(Vec2::new(140.0, 100.0));
    let size = (400, 300);
    let frame = Frame {
        project: &project,
        assets: &AssetFiles::new(),
        scene: &scene,
        scale: 1.0,
        presentation: Presentation::Editor,
        framing: Some(Framing::around(size, (550.0, 400.0), edge, 16.0)),
        outlines: &[None, Some(Color::rgb8(0x2f, 0x6f, 0xff))],
        origin_marker: None,
        overlay: &[Overlay::Handle { at: edge, kind: HandleKind::Square }],
        grid: Some(Grid { spacing: Vec2::splat(5.0), origin: Vec2::ZERO }),
        view: backstage_core::ViewMode::Lit,
        preview_light: None,
    };
    check("zoomed_in_400x300_16x", golden::render(&frame, size));
}
