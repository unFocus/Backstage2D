//! Importing the fixtures: the tree, names, styles, gradients, and what's
//! dropped. `render.rs` checks they also look like the SVG.

use backstage_core::eval::local_matrix;
use backstage_core::{
    BlendMode, CompId, FillRule, LineCap, LineJoin, Node, NodeId, NodeKind, Paint, StyledPath, Vec2,
};
use backstage_svg::{
    ImportError, Imported, Item, Warning, WarningKind, decompose, import, linear_in_user_space,
};
use proptest::prelude::*;
use std::io::Write;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!("{}/tests/fixtures/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap()
}

fn imported(name: &str) -> Imported {
    import(&fixture(name), name.trim_end_matches(".svg")).unwrap()
}

/// The item named `name`, anywhere in the tree.
fn find<'a>(item: &'a Item, name: &str) -> &'a Item {
    fn walk<'a>(item: &'a Item, name: &str) -> Option<&'a Item> {
        if item.node.name == name {
            return Some(item);
        }
        item.children.iter().find_map(|c| walk(c, name))
    }
    walk(item, name).unwrap_or_else(|| panic!("no {name}"))
}

fn styled(item: &Item) -> &StyledPath {
    let NodeKind::Shape(shape) = &item.node.kind else { panic!("{} isn't a shape", item.node.name) };
    assert_eq!(shape.paths.len(), 1);
    &shape.paths[0]
}

fn names(item: &Item) -> Vec<&str> {
    item.children.iter().map(|c| c.node.name.as_str()).collect()
}

fn close(a: Vec2, b: Vec2) -> bool {
    (a - b).length() < 1e-3
}

#[test]
fn groups_and_paths_keep_their_names_and_order() {
    let svg = imported("transforms.svg");
    assert_eq!(svg.size, Vec2::new(200.0, 200.0));
    assert_eq!(svg.root.node.name, "transforms");
    assert!(matches!(svg.root.node.kind, NodeKind::Group));
    assert_eq!(names(&svg.root), ["moved", "skewed", "mirrored"]);
    assert_eq!(names(find(&svg.root, "moved")), ["red", "turned"]);
    assert_eq!(names(find(&svg.root, "turned")), ["green"]);
    assert!(svg.warnings.is_empty(), "{:?}", svg.warnings);
}

#[test]
fn group_transforms_land_on_their_nodes() {
    let svg = imported("transforms.svg");
    let at =
        |name: &str, p: Vec2| local_matrix(&find(&svg.root, name).node.rest.transform).transform_point2(p);
    assert!(close(at("moved", Vec2::ZERO), Vec2::new(20.0, 20.0)));
    // translate(100 10) rotate(30) scale(1.5 0.75): (40, 0) goes 60 along 30°.
    let (sin, cos) = 30f32.to_radians().sin_cos();
    assert!(close(at("turned", Vec2::new(40.0, 0.0)), Vec2::new(100.0 + 60.0 * cos, 10.0 + 60.0 * sin)));
    // skewX(25): y leans x by tan 25°.
    let lean = 25f32.to_radians().tan();
    assert!(close(at("skewed", Vec2::new(0.0, 50.0)), Vec2::new(30.0 + 50.0 * lean, 170.0)));
    // A mirror: x flips about 180.
    assert!(close(at("mirrored", Vec2::new(50.0, 0.0)), Vec2::new(130.0, 120.0)));
    // Paths keep their own coordinates under their group.
    assert!(find(&svg.root, "red").node.rest.transform.position == Vec2::ZERO);
}

/// Found by fuzzing (docs/testing.md#fuzzing): an arc this large took all the
/// memory there was.
#[test]
fn radii_too_large_to_draw_are_refused() {
    let svg = |body: &str| {
        let file = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">{body}</svg>"#);
        import(file.as_bytes(), "x")
    };
    let long = format!("1{}", "0".repeat(110));
    for number in [long.as_str(), "1e13", "1E+38", ".1e14", "10000000000000.5"] {
        for body in [
            format!(r#"<path d="M1,1a{number},1 30 1 1 -2,0z"/>"#),
            format!(r#"<path d="M1-1a1-{number} 30 1 1-2,0z"/>"#),
            format!(r#"<ellipse cx="1" cy="1" rx="{number}" ry="1"/>"#),
            format!(r#"<circle r="{number}"/>"#),
        ] {
            assert!(matches!(svg(&body), Err(ImportError::HugeRadius)), "{body}");
        }
    }
    // In a file whose sizes are relative too, and one enlarged to reach its end.
    for file in [
        &include_bytes!("fixtures/fuzz/radius-in-em.svg")[..],
        include_bytes!("fixtures/fuzz/radius-in-nested-css-em.svg"),
        include_bytes!("fixtures/fuzz/radius-in-percent.svg"),
        include_bytes!("fixtures/fuzz/arc-enlarged.svg"),
    ] {
        let result = import(file, "x");
        assert!(matches!(result, Err(ImportError::HugeRadius)), "{}", String::from_utf8_lossy(file));
    }
    // Ordinary relative ones, among CSS with other numbers in it.
    let css = "<style>.st1e99{fill:#1e9999;font-size:120%}.b{font:1.5em serif}/* 2em */</style>";
    for body in [r#"<circle r="50%"/>"#, r#"<g><g class="b"><rect width="5" height="5" rx=".1em"/></g></g>"#]
    {
        assert!(svg(&format!("{css}{body}")).is_ok(), "{body}");
    }
    let sprite =
        r##"<symbol id="s" viewBox="0 0 16 9"><circle r="50%"/></symbol><use href="#s" width="50%"/>"##;
    assert!(svg(&sprite.repeat(200)).is_ok());
    // As large as is let through, and numbers that only look large.
    for d in
        ["M1 1L5 5Б", "M1,1a1e12,1 30 1 1 -2,0z", "M1,1a1e-13,1 30 1 1 -2,0L5,5", "M1.5.5.5 1L99999-99999z"]
    {
        assert!(svg(&format!(r#"<path d="{d}"/>"#)).is_ok(), "{d}");
    }
}

/// Found by fuzzing: it overflowed the stack.
#[test]
fn a_path_closed_over_and_over_is_refused() {
    let svg = |close: &str, times: usize| {
        let d = format!("M0 0L5 5{}", close.repeat(times));
        import(
            format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9"><path d="{d}"/></svg>"#)
                .as_bytes(),
            "x",
        )
    };
    for close in ["z", " Z", "\n z"] {
        assert!(matches!(svg(close, 100_000), Err(ImportError::ManyEmpty)), "{close:?}");
        assert!(svg(close, 100).is_ok(), "{close:?}");
    }
    assert!(svg("zM0 0L5 5", 5000).is_ok(), "many parts, each closed once");
    // The real path isn't the first attribute named `d`.
    let hidden = include_bytes!("fixtures/fuzz/closes-behind-another-d.svg");
    assert!(matches!(import(hidden, "x"), Err(ImportError::ManyEmpty)));
    // Arcs can draw nothing too. Straight or small ones do draw.
    let short = include_bytes!("fixtures/fuzz/arcs-too-short-to-turn.svg");
    assert!(matches!(import(short, "x"), Err(ImportError::ManyEmpty)));
    for arc in ["a1e-200 1e-200 0 0 1 1 1", "a9 9 0 0 1 1e-9 0", "a1e6 1e6 0 0 1 .01 0"] {
        assert!(svg(arc, 5000).is_ok(), "{arc}");
    }
}

#[test]
fn styles_from_css_and_attributes() {
    let svg = imported("styles.svg");
    assert_eq!(names(&svg.root), ["path 1", "ring", "zigzag", "faded", "butt"]);

    let plum = styled(find(&svg.root, "path 1"));
    assert_eq!(plum.fill, Some(Paint::Solid(backstage_core::Color::rgb8(0x80, 0x30, 0x80))));
    let stroke = plum.stroke.as_ref().unwrap();
    assert_eq!((stroke.width, stroke.join, stroke.cap), (6.0, LineJoin::Bevel, LineCap::Butt));

    assert_eq!(styled(find(&svg.root, "ring")).fill_rule, FillRule::EvenOdd);
    assert_eq!(styled(find(&svg.root, "path 1")).fill_rule, FillRule::NonZero);

    let zigzag = styled(find(&svg.root, "zigzag"));
    assert_eq!(zigzag.fill, None);
    let stroke = zigzag.stroke.as_ref().unwrap();
    assert_eq!((stroke.cap, stroke.join), (LineCap::Round, LineJoin::Round));

    // Group opacity on the group; fill and stroke opacity in the colours.
    let faded = find(&svg.root, "faded");
    assert_eq!(faded.node.rest.opacity, 0.5);
    let dot = styled(find(&svg.root, "dot"));
    let Some(Paint::Solid(fill)) = dot.fill else { panic!() };
    let Paint::Solid(stroke) = dot.stroke.as_ref().unwrap().paint else { panic!() };
    assert!((fill.a - 0.8).abs() < 1e-6 && (stroke.a - 0.25).abs() < 1e-6, "{fill:?} {stroke:?}");
    assert_eq!(find(&svg.root, "butt").node.rest.blend, BlendMode::Normal);
}

#[test]
fn gradients_land_in_the_paths_space() {
    let svg = imported("gradients.svg");
    let paint = |n: usize| styled(&svg.root.children[n]).fill.clone().unwrap();

    let Paint::LinearGradient { start, end, stops } = paint(0) else { panic!() };
    assert!(close(start, Vec2::new(10.0, 10.0)) && close(end, Vec2::new(110.0, 10.0)));
    assert_eq!(stops.len(), 2);
    assert!((stops[1].color.a - 0.5).abs() < 1e-6);

    // User-space radial: as written.
    let Paint::RadialGradient { center, radius, .. } = paint(1) else { panic!() };
    assert!(close(center, Vec2::new(185.0, 60.0)) && (radius - 50.0).abs() < 1e-3);

    // A bounding-box gradient on a bar: top to bottom of the bar, down
    // its left edge.
    let Paint::LinearGradient { start, end, .. } = paint(4) else { panic!() };
    assert!(close(start, Vec2::new(120.0, 120.0)) && close(end, Vec2::new(120.0, 230.0)), "{start} {end}");

    // A bounding-box radial on a wide rect is an ellipse: drawn circular,
    // with the same area, and a warning.
    let Paint::RadialGradient { center, radius, .. } = paint(3) else { panic!() };
    assert!(close(center, Vec2::new(180.0, 180.0)));
    assert!((radius - (50.0f32 * 30.0).sqrt()).abs() < 1e-2, "{radius}");
    assert_eq!(svg.warnings, [Warning { kind: WarningKind::EllipticalGradient, count: 1 }]);
}

#[test]
fn what_is_dropped_is_counted() {
    use WarningKind::*;
    let svg = imported("unsupported.svg");
    let got: Vec<_> = svg.warnings.iter().map(|w| (w.kind, w.count)).collect();
    assert_eq!(
        got,
        [
            (Text, 2),
            (Image, 1),
            (Filter, 1),
            (ClipPath, 1),
            (Mask, 1),
            (Pattern, 1),
            (Dash, 1),
            (Spread, 1),
            (BlendMode, 1),
            (StrokeFirst, 1),
            // The focal gradient fills a 50 × 20 box: an ellipse too.
            (EllipticalGradient, 1),
            (FocalPoint, 1),
        ]
    );
    assert_eq!(svg.warnings[0].to_string(), "2 text elements dropped (text needs a font)");
    assert_eq!(svg.warnings[1].to_string(), "1 image dropped");
}

#[test]
fn files_that_draw_nothing_or_are_not_svg_are_refused() {
    let empty = br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><text>hi</text></svg>"#;
    assert!(matches!(import(empty, "e"), Err(ImportError::Empty)));
    assert!(matches!(import(b"not svg", "x"), Err(ImportError::Parse(_))));
}

#[test]
fn svgz_reads_like_svg() {
    use std::io::Write;
    let mut gz = flate2_gzip(&fixture("styles.svg"));
    gz.flush().unwrap();
    assert_eq!(import(gz.get_ref(), "styles").unwrap(), imported("styles.svg"));

    fn flate2_gzip(bytes: &[u8]) -> std::io::Cursor<Vec<u8>> {
        // A stored (uncompressed) gzip member: enough for usvg to unzip.
        let mut out = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
        for (i, chunk) in bytes.chunks(0xffff).enumerate() {
            let last = (i + 1) * 0xffff >= bytes.len();
            out.push(last as u8);
            out.extend((chunk.len() as u16).to_le_bytes());
            out.extend((!(chunk.len() as u16)).to_le_bytes());
            out.extend(chunk);
        }
        out.extend(crc32(bytes).to_le_bytes());
        out.extend((bytes.len() as u32).to_le_bytes());
        std::io::Cursor::new(out)
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                crc = if crc & 1 == 1 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
            }
        }
        !crc
    }
}

#[test]
fn a_composition_numbers_nodes_parents_first() {
    let svg = imported("transforms.svg");
    let mut next = 0x100;
    let comp = svg.into_composition(CompId::from_raw(1), NodeId::from_raw(0x10), || {
        next += 1;
        NodeId::from_raw(next)
    });
    let root = &comp.nodes[&comp.root];
    assert_eq!(comp.name, "transforms");
    assert_eq!(root.children, [0x101, 0x102, 0x103].map(NodeId::from_raw));
    let moved: &Node = &comp.nodes[&NodeId::from_raw(0x101)];
    assert_eq!(moved.name, "moved");
    assert_eq!(moved.children, [0x104, 0x105].map(NodeId::from_raw));
    // The root, four groups, and four paths.
    assert_eq!(comp.nodes.len(), 1 + 4 + 4);
}

/// A random invertible matrix.
fn matrix() -> impl Strategy<Value = usvg::Transform> {
    let v = -4.0f32..4.0;
    (v.clone(), v.clone(), v.clone(), v.clone(), -100.0f32..100.0, -100.0f32..100.0)
        .prop_filter("invertible", |(a, b, c, d, _, _)| (a * d - b * c).abs() > 0.05)
        .prop_map(|(a, b, c, d, e, f)| usvg::Transform::from_row(a, b, c, d, e, f))
}

proptest! {
    #[test]
    fn decompose_rebuilds_the_matrix(m in matrix()) {
        let t = decompose(m).unwrap();
        let back = local_matrix(&t);
        for p in [Vec2::ZERO, Vec2::X, Vec2::Y, Vec2::new(3.0, -7.0)] {
            let want = Vec2::new(m.sx * p.x + m.kx * p.y + m.tx, m.ky * p.x + m.sy * p.y + m.ty);
            let got = back.transform_point2(p);
            prop_assert!((want - got).length() < 1e-3 * (1.0 + want.length()), "{want} vs {got}");
        }
    }

    /// The converted gradient gives every point the value the original
    /// does: the original's `t` at the point mapped back into gradient space.
    #[test]
    fn linear_gradients_convert_exactly(
        m in matrix(),
        s in (-50.0f32..50.0, -50.0f32..50.0),
        d in (-50.0f32..50.0, -50.0f32..50.0).prop_filter("long enough", |(x, y)| x.hypot(*y) > 1.0),
        u in (-200.0f32..200.0, -200.0f32..200.0),
    ) {
        let (start, d, u) = (Vec2::new(s.0, s.1), Vec2::new(d.0, d.1), Vec2::new(u.0, u.1));
        let (from, to) = linear_in_user_space(m, start, start + d);
        let inv = m.invert().unwrap();
        let back = Vec2::new(inv.sx * u.x + inv.kx * u.y + inv.tx, inv.ky * u.x + inv.sy * u.y + inv.ty);
        let want = (back - start).dot(d) / d.length_squared();
        let axis = to - from;
        let got = (u - from).dot(axis) / axis.length_squared();
        // The ends are stored as `f32`s, so each is a little off. A matrix that
        // nearly flattens the art leaves them close together, and being off
        // counts for more the shorter the axis is and the farther away `u` is.
        let off = 8.0 * f32::EPSILON * (from.abs().max_element() + axis.length() + 200.0);
        let rounding = off * (1.0 + (u - from).length() / axis.length()) / axis.length();
        let allowed = 1e-3 * (1.0 + want.abs()) + rounding;
        prop_assert!((want - got).abs() < allowed, "{want} vs {got}, {allowed} allowed");
    }
}

#[test]
fn a_zipped_file_cant_fill_the_memory() {
    let zip = |spaces: usize| {
        let mut zip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        zip.write_all(br#"<svg xmlns="http://www.w3.org/2000/svg" width="9" height="9">"#).unwrap();
        zip.write_all(&vec![b' '; spaces]).unwrap();
        zip.write_all(br#"<circle r="4"/></svg>"#).unwrap();
        zip.finish().unwrap()
    };
    assert!(import(&zip(1 << 20), "x").is_ok());
    let large = zip(64 << 20);
    assert!(large.len() < 100_000, "{} bytes", large.len());
    assert!(matches!(import(&large, "x"), Err(ImportError::TooLarge)));
    assert!(matches!(import(&large[..99], "x"), Err(ImportError::Parse(_))), "cut off");
}
