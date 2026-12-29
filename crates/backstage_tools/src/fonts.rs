//! Reading a font file for the editor: whether text can be drawn with it,
//! what to call it, and what its maker lets others do with it. The renderer
//! reads fonts with the same library, so what's accepted here draws there.

use skrifa::raw::TableProvider;
use skrifa::raw::types::NameId;
use skrifa::{DrawMemory, Font, PathSink, ScalerFont};

/// The files File → Import… reads as fonts. The ones we can't use are here
/// too, so that they're refused for what they are.
pub fn is_font_file(extension: &str) -> bool {
    ["ttf", "otf", "ttc", "otc", "woff", "woff2"].iter().any(|e| extension.eq_ignore_ascii_case(e))
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontInfo {
    /// Its family, with its style unless that's Regular or it's a variable
    /// font, whose weight is picked per text: "Lato", "Lato Bold".
    pub name: String,
    /// What its embedding flags say of it ("may be carried only by …"), for
    /// a font that games may not be free to carry.
    pub restriction: Option<&'static str>,
}

/// Reads the font file `bytes`, or says why text can't use it.
pub fn read(bytes: &[u8]) -> Result<FontInfo, String> {
    match bytes.get(..4) {
        Some(b"ttcf") => {
            return Err("it's a collection of several fonts; import one .ttf or .otf file".into());
        }
        Some(b"wOFF" | b"wOF2") => {
            return Err("it's a web font (WOFF); import the .ttf or .otf file instead".into());
        }
        Some(b"\0\x01\0\0" | b"true" | b"OTTO") => {}
        _ => return Err("it isn't a TrueType or OpenType font".into()),
    }
    let font = Font::new(bytes.to_vec(), 0).ok_or("the font is damaged")?;
    if !draws(&font) {
        return Err(
            "none of its characters has an outline to draw; the font is damaged, or made of images".into()
        );
    }
    let restriction = font.tables().os2().ok().and_then(|os2| restriction(os2.fs_type()));
    Ok(FontInfo { name: name(&font), restriction })
}

/// Whether any character draws something.
fn draws(font: &Font) -> bool {
    struct Any(bool);
    impl PathSink for Any {
        fn move_to(&mut self, _: f32, _: f32) {}
        fn line_to(&mut self, _: f32, _: f32) {
            self.0 = true;
        }
        fn quad_to(&mut self, _: f32, _: f32, _: f32, _: f32) {
            self.0 = true;
        }
        fn curve_to(&mut self, _: f32, _: f32, _: f32, _: f32, _: f32, _: f32) {
            self.0 = true;
        }
        fn close(&mut self) {}
    }
    let scaler = ScalerFont::unhinted(font.clone(), Some(16.0));
    font.charmap().unicodes().any(|(_, glyph)| {
        let mut any = Any(false);
        scaler.outline(glyph).is_some_and(|o| o.draw(DrawMemory::Scratch, &mut any).is_ok()) && any.0
    })
}

fn name(font: &Font) -> String {
    let names = font.names();
    let get = |ids: [NameId; 2]| {
        ids.into_iter().find_map(|id| {
            let text: String = names.get(id)?.english_or_first()?.name().chars().collect();
            let text = text.trim().to_owned();
            (!text.is_empty()).then_some(text)
        })
    };
    let family = get([NameId::TYPOGRAPHIC_FAMILY_NAME, NameId::FAMILY_NAME]).unwrap_or_default();
    let style = get([NameId::TYPOGRAPHIC_SUBFAMILY_NAME, NameId::SUBFAMILY_NAME])
        .filter(|s| font.axes().is_empty() && !s.eq_ignore_ascii_case("regular"));
    match style {
        Some(style) if !family.is_empty() => format!("{family} {style}"),
        _ => family,
    }
}

/// What the OS/2 table's `fsType` forbids. Of several permissions, the
/// loosest holds.
fn restriction(fs_type: u16) -> Option<&'static str> {
    match fs_type {
        t if t & 0x8 != 0 => Some("may be carried only by documents, for viewing and editing"),
        t if t & 0x4 != 0 => Some("may be carried only by documents, for viewing and printing"),
        t if t & 0x2 != 0 => Some("may not be carried by anything without its maker's permission"),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const ATKINSON: &[u8] =
        include_bytes!("../../../assets/fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-wght.ttf");

    /// Where `table`'s data starts, and its length.
    fn table(font: &[u8], table: &[u8; 4]) -> (usize, usize) {
        let u32_at = |at: usize| u32::from_be_bytes(font[at..at + 4].try_into().unwrap()) as usize;
        let count = u16::from_be_bytes([font[4], font[5]]) as usize;
        let record = (0..count).map(|i| 12 + 16 * i).find(|&r| &font[r..r + 4] == table).unwrap();
        (u32_at(record + 8), u32_at(record + 12))
    }

    /// The repository's font with these embedding flags.
    pub fn with_flags(fs_type: u16) -> Vec<u8> {
        let mut font = ATKINSON.to_vec();
        let (os2, _) = table(&font, b"OS/2");
        font[os2 + 8..os2 + 10].copy_from_slice(&fs_type.to_be_bytes());
        font
    }

    #[test]
    fn a_font_is_named_by_its_family() {
        let info = read(ATKINSON).unwrap();
        assert_eq!(info, FontInfo { name: "Atkinson Hyperlegible Next".into(), restriction: None });
    }

    #[test]
    fn a_style_is_named_only_in_a_font_with_one_weight() {
        // Not variable any more, and its style (name 2) says Bold.
        let mut font = ATKINSON.to_vec();
        let count = u16::from_be_bytes([font[4], font[5]]) as usize;
        for record in (0..count).map(|i| 12 + 16 * i) {
            if &font[record..record + 4] == b"fvar" {
                font[record..record + 4].copy_from_slice(b"fvax");
            }
        }
        assert_eq!(read(&font).unwrap().name, "Atkinson Hyperlegible Next", "Regular goes without saying");
        let regular: Vec<u8> = "Regular".encode_utf16().flat_map(u16::to_be_bytes).collect();
        let oblique: Vec<u8> = "Oblique".encode_utf16().flat_map(u16::to_be_bytes).collect();
        let (names, len) = table(&font, b"name");
        for at in names..names + len - regular.len() {
            if font[at..].starts_with(&regular) {
                font[at..at + regular.len()].copy_from_slice(&oblique);
            }
        }
        assert_eq!(read(&font).unwrap().name, "Atkinson Hyperlegible Next Oblique");
    }

    #[test]
    fn files_text_cant_use_are_refused_for_what_they_are() {
        let why = |bytes: &[u8]| read(bytes).unwrap_err();
        assert!(why(b"ttcf\0\x01\0\0").contains("collection"));
        assert!(why(b"wOF2\0\x01\0\0").contains("web font"));
        assert!(why(b"wOFF\0\x01\0\0").contains("web font"));
        for other in [&b""[..], b"\0\x01", b"<svg/>", b"%!PS-AdobeFont-1.0"] {
            assert!(why(other).contains("isn't a TrueType"), "{other:?}");
        }
        assert!(why(&ATKINSON[..4]).contains("damaged"));
        // The table directory is whole, but the outlines are cut off.
        let (glyf, _) = table(ATKINSON, b"glyf");
        assert!(why(&ATKINSON[..glyf.min(2000)]).contains("damaged"));
    }

    #[test]
    fn embedding_flags_warn_and_the_loosest_holds() {
        let restriction = |flags| read(&with_flags(flags)).unwrap().restriction;
        assert_eq!(restriction(0), None);
        // Only about subsetting, which we don't do.
        assert_eq!(restriction(0x100), None);
        assert!(restriction(0x2).unwrap().contains("permission"));
        assert!(restriction(0x4).unwrap().contains("printing"));
        assert!(restriction(0x8).unwrap().contains("editing"));
        assert!(restriction(0x2 | 0x8).unwrap().contains("editing"));
    }
}
