//! Text: lines shaped with harfrust (HarfBuzz's Rust port) and drawn as
//! glyph outlines read with skrifa, tessellated like any other shape
//! (ADR 0010's first path for text). CPU only; the renderer turns each
//! glyph outline into a cached mesh.
//!
//! Fonts come from the project's asset files. A font that is missing or
//! can't be read draws nothing, and says so once.

use backstage_core::{Align, AssetFiles, AssetId, Figures, Paint, PathCmd, Shape, StyledPath, Text, Vec2};
use harfrust::{Buffer, Feature, ShapeOptions, ShaperFont};
use skrifa::{DrawMemory, Font, GlyphId, PathSink, ScalerFont, Tag};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Past this many cached layouts, the cache starts over (a game that shows
/// a new string every tick shouldn't grow without bound).
const MAX_LAYOUTS: usize = 4096;

/// One shaped line of text, in stage pixels at the text's size, with the
/// origin on the baseline at the text's start (y down).
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub glyphs: Vec<PlacedGlyph>,
    /// The pen's travel from the first glyph to after the last.
    pub advance: f32,
    /// How far the font's line reaches above the baseline (positive).
    pub ascent: f32,
    /// How far it reaches below the baseline (positive).
    pub descent: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlacedGlyph {
    pub id: u32,
    /// Where the glyph's origin sits, from the line's origin.
    pub offset: Vec2,
}

impl Layout {
    /// How far the line moves along x so that `align` holds at the origin.
    pub fn shift(&self, align: Align) -> f32 {
        match align {
            Align::Start => 0.0,
            Align::Center => -self.advance / 2.0,
            Align::End => -self.advance,
        }
    }

    /// The line's box in the text node's own space: the advance across,
    /// and the font's ascent to its descent.
    pub fn bounds(&self, align: Align) -> (Vec2, Vec2) {
        let x = self.shift(align);
        (Vec2::new(x, -self.ascent), Vec2::new(x + self.advance, self.descent))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct LayoutKey {
    font: AssetId,
    string: String,
    size: u32,
    weight: u32,
    figures: Figures,
}

/// Shapes and outlines text from a project's fonts, caching what it can.
/// Shared by the renderer and hit testing, so what's drawn is what's hit.
#[derive(Default)]
pub struct Typesetter {
    files: RefCell<AssetFiles>,
    /// Fonts by asset and weight (as bits). `None`: unreadable.
    fonts: RefCell<HashMap<(AssetId, u32), Option<Font>>>,
    layouts: RefCell<HashMap<LayoutKey, Option<Rc<Layout>>>>,
    /// Fonts already reported unusable.
    warned: RefCell<HashSet<AssetId>>,
}

impl Typesetter {
    pub fn new() -> Self {
        Self::default()
    }

    /// Uses `files` for fonts from now on. Caches are kept while the files
    /// stay the same ones.
    pub fn set_files(&self, files: &AssetFiles) {
        if self.files.borrow().same_as(files) {
            return;
        }
        *self.files.borrow_mut() = files.clone();
        self.fonts.borrow_mut().clear();
        self.layouts.borrow_mut().clear();
        self.warned.borrow_mut().clear();
    }

    /// `text` showing `string`, shaped. `None` if its font can't be used.
    pub fn layout(&self, text: &Text, string: &str) -> Option<Rc<Layout>> {
        let key = LayoutKey {
            font: text.font,
            string: string.to_owned(),
            size: text.size.to_bits(),
            weight: text.weight.to_bits(),
            figures: text.figures,
        };
        if let Some(layout) = self.layouts.borrow().get(&key) {
            return layout.clone();
        }
        let layout = self.font(text.font, text.weight).map(|font| Rc::new(shape_line(&font, text, string)));
        let mut layouts = self.layouts.borrow_mut();
        if layouts.len() >= MAX_LAYOUTS {
            layouts.clear();
        }
        layouts.insert(key, layout.clone());
        layout
    }

    /// The outline of glyph `glyph` of `text`'s font, at its size and
    /// weight, filled with its colour, origin on the baseline (y down).
    /// `None` for a glyph with no outline (a space) or an unusable font.
    pub fn glyph_shape(&self, text: &Text, glyph: u32) -> Option<Shape> {
        let font = self.font(text.font, text.weight)?;
        let scaler = ScalerFont::unhinted(font, Some(text.size));
        let outline = scaler.outline(GlyphId::new(glyph))?;
        let mut sink = Sink::default();
        outline.draw(DrawMemory::Scratch, &mut sink).ok()?;
        if sink.path.is_empty() {
            return None;
        }
        Some(Shape {
            paths: vec![StyledPath {
                material: text.material,
                ..StyledPath::new(sink.path, Some(Paint::Solid(text.color)), None)
            }],
            relief: Vec::new(),
        })
    }

    fn font(&self, id: AssetId, weight: f32) -> Option<Font> {
        let key = (id, weight.to_bits());
        if let Some(font) = self.fonts.borrow().get(&key) {
            return font.clone();
        }
        let font = self.read_font(id).map(|base| {
            if base.axes().is_empty() {
                base
            } else {
                base.instance_builder().variations([("wght", weight)]).build()
            }
        });
        self.fonts.borrow_mut().insert(key, font.clone());
        font
    }

    fn read_font(&self, id: AssetId) -> Option<Font> {
        let bytes = self.files.borrow().get(id).map(<[u8]>::to_vec);
        let font = bytes.as_ref().and_then(|bytes| Font::new(bytes.clone(), 0));
        if font.is_none() && self.warned.borrow_mut().insert(id) {
            match bytes {
                None => eprintln!("backstage_render: font {id} has no file; its text isn't drawn"),
                Some(_) => eprintln!("backstage_render: font {id} can't be read; its text isn't drawn"),
            }
        }
        font
    }
}

fn shape_line(font: &Font, text: &Text, string: &str) -> Layout {
    let per_unit = text.size / f32::from(font.units_per_em());
    let mut buffer = Buffer::new();
    buffer.push_str(string);
    buffer.guess_segment_properties();
    let features = match text.figures {
        Figures::Proportional => vec![],
        Figures::Tabular => vec![Feature::new(Tag::new(b"tnum"), 1, ..)],
    };
    let shaper = ShaperFont::new(font);
    let shaped = harfrust::shape(&shaper, &mut buffer, ShapeOptions::new().features(&features));
    let mut glyphs = Vec::new();
    let mut pen = 0.0;
    if shaped.is_ok() {
        for (info, pos) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
            let offset = Vec2::new(pen + pos.x_offset as f32, -(pos.y_offset as f32)) * per_unit;
            glyphs.push(PlacedGlyph { id: info.glyph_id, offset });
            pen += pos.x_advance as f32;
        }
    }
    let metrics = font.metrics();
    let line = match (metrics.use_typo_metrics, metrics.typo_line, metrics.hhea_line) {
        (true, Some(typo), _) | (_, None, Some(typo)) => Some(typo),
        (_, _, Some(hhea)) => Some(hhea),
        _ => metrics.typo_line,
    };
    let (ascent, descent) =
        line.map_or((f32::from(font.units_per_em()), 0.0), |l| (l.ascender.to_f32(), -l.descender.to_f32()));
    Layout { glyphs, advance: pen * per_unit, ascent: ascent * per_unit, descent: descent * per_unit }
}

/// Collects an outline as path commands, flipping y (fonts are y up).
#[derive(Default)]
struct Sink {
    path: Vec<PathCmd>,
}

impl PathSink for Sink {
    fn move_to(&mut self, x: f32, y: f32) {
        self.path.push(PathCmd::MoveTo(Vec2::new(x, -y)));
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.path.push(PathCmd::LineTo(Vec2::new(x, -y)));
    }
    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        self.path.push(PathCmd::QuadTo(Vec2::new(cx, -cy), Vec2::new(x, -y)));
    }
    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.path.push(PathCmd::CubicTo(Vec2::new(cx0, -cy0), Vec2::new(cx1, -cy1), Vec2::new(x, -y)));
    }
    fn close(&mut self) {
        self.path.push(PathCmd::Close);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use backstage_core::Color;

    pub const FONT: AssetId = AssetId::from_raw(7);

    /// The repository's font (Atkinson Hyperlegible Next, variable weight).
    pub fn files() -> AssetFiles {
        let bytes = include_bytes!(
            "../../../assets/fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-wght.ttf"
        );
        let mut files = AssetFiles::new();
        files.insert(FONT, &bytes[..]);
        files
    }

    pub fn typesetter() -> Typesetter {
        let t = Typesetter::new();
        t.set_files(&files());
        t
    }

    fn text(size: f32) -> Text {
        Text::new("", FONT, size, Color::BLACK)
    }

    #[test]
    fn a_line_is_shaped_in_stage_pixels() {
        let t = typesetter();
        let layout = t.layout(&text(40.0), "Hi 7").unwrap();
        assert_eq!(layout.glyphs.len(), 4);
        assert!(layout.glyphs.windows(2).all(|w| w[0].offset.x < w[1].offset.x), "{layout:?}");
        assert!(layout.glyphs.iter().all(|g| g.offset.y == 0.0));
        assert!(layout.advance > 40.0 && layout.advance < 160.0, "{}", layout.advance);
        assert!(layout.ascent > 25.0 && layout.ascent < 50.0, "{}", layout.ascent);
        assert!(layout.descent > 0.0 && layout.descent < 20.0, "{}", layout.descent);
        // Twice the size, twice the layout.
        let big = t.layout(&text(80.0), "Hi 7").unwrap();
        assert!((big.advance - 2.0 * layout.advance).abs() < 0.01);
        assert!((big.glyphs[3].offset.x - 2.0 * layout.glyphs[3].offset.x).abs() < 0.01);
        assert_eq!(t.layout(&text(40.0), "").unwrap().advance, 0.0);
    }

    #[test]
    fn alignment_shifts_the_line_onto_the_origin() {
        let layout = typesetter().layout(&text(30.0), "Score").unwrap();
        assert_eq!(layout.shift(Align::Start), 0.0);
        assert_eq!(layout.shift(Align::Center), -layout.advance / 2.0);
        assert_eq!(layout.shift(Align::End), -layout.advance);
        let (min, max) = layout.bounds(Align::End);
        assert_eq!((min.x, max.x), (-layout.advance, 0.0));
        assert_eq!((min.y, max.y), (-layout.ascent, layout.descent));
    }

    #[test]
    fn tabular_digits_share_one_advance() {
        let t = typesetter();
        let mut tabular = text(40.0);
        tabular.figures = Figures::Tabular;
        let width = |s: &str, text: &Text| t.layout(text, s).unwrap().advance;
        let ones = width("111", &tabular);
        assert!((ones - width("888", &tabular)).abs() < 0.01, "tabular: {ones}");
        assert!(
            (width("111", &text(40.0)) - width("888", &text(40.0))).abs() > 1.0,
            "proportional ones are narrow"
        );
    }

    #[test]
    fn weight_changes_the_letters() {
        let t = typesetter();
        let mut bold = text(40.0);
        bold.weight = 800.0;
        let regular = t.layout(&text(40.0), "Wow").unwrap().advance;
        assert!(t.layout(&bold, "Wow").unwrap().advance > regular + 1.0);
        let glyph = t.layout(&text(40.0), "o").unwrap().glyphs[0].id;
        assert_ne!(t.glyph_shape(&text(40.0), glyph), t.glyph_shape(&bold, glyph));
    }

    #[test]
    fn glyph_outlines_sit_on_the_baseline_y_down() {
        let t = typesetter();
        let layout = t.layout(&text(100.0), "H ").unwrap();
        let shape = t.glyph_shape(&text(100.0), layout.glyphs[0].id).unwrap();
        let ys: Vec<f32> = shape.paths[0]
            .path
            .iter()
            .filter_map(|c| match c {
                PathCmd::MoveTo(p) | PathCmd::LineTo(p) => Some(p.y),
                _ => None,
            })
            .collect();
        let (top, bottom) = ys.iter().fold((f32::MAX, f32::MIN), |(a, b), &y| (a.min(y), b.max(y)));
        assert!((-80.0..-60.0).contains(&top), "an H's top is above the baseline: {top}");
        assert!(bottom.abs() < 0.5, "and its feet on it: {bottom}");
        assert_eq!(shape.paths[0].fill, Some(Paint::Solid(Color::BLACK)));
        assert_eq!(t.glyph_shape(&text(100.0), layout.glyphs[1].id), None, "a space has no outline");
    }

    #[test]
    fn an_unusable_font_lays_out_nothing() {
        let t = typesetter();
        let mut other = text(20.0);
        other.font = AssetId::from_raw(99);
        assert_eq!(t.layout(&other, "x"), None, "no file");
        let mut junk = AssetFiles::new();
        junk.insert(FONT, &b"not a font"[..]);
        t.set_files(&junk);
        assert_eq!(t.layout(&text(20.0), "x"), None, "not a font");
        assert_eq!(t.glyph_shape(&text(20.0), 1), None);
        t.set_files(&files());
        assert!(t.layout(&text(20.0), "x").is_some(), "new files, fresh caches");
    }
}
