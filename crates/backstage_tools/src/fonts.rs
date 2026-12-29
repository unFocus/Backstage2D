//! Reading a font file for the editor: whether text can be drawn with it,
//! what to call it, and what its maker lets others do with it. The renderer
//! reads fonts with the same library, so what's accepted here draws there.

use backstage_core::{AssetFiles, AssetKind, Project};
use skrifa::raw::TableProvider;
use skrifa::raw::types::NameId;
use skrifa::{DrawMemory, Font, PathSink, ScalerFont, Tag};
use std::path::Path;
use std::{fs, io};

/// The files File → Import… offers and reads as fonts. The ones we can't use
/// are here too, so that they're refused for what they are.
pub const EXTENSIONS: [&str; 6] = ["ttf", "otf", "ttc", "otc", "woff", "woff2"];

pub fn is_font_file(extension: &str) -> bool {
    EXTENSIONS.iter().any(|e| extension.eq_ignore_ascii_case(e))
}

#[derive(Debug, Clone, PartialEq)]
pub struct FontInfo {
    /// Its family, with its style unless that's Regular: "Lato", "Lato Bold".
    /// A font with a range of weights isn't named for one, since each text
    /// picks its own: "Inter", "Inter Italic".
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

/// The lightest and heaviest weight the font file `bytes` can draw. `None`
/// if it has only one, or can't be read.
pub fn weights(bytes: &[u8]) -> Option<(f32, f32)> {
    let axis = Font::new(bytes.to_vec(), 0)?.axes().get_by_tag(Tag::new(b"wght"))?;
    let (lightest, heaviest) = (axis.min_value(), axis.max_value());
    (lightest < heaviest).then_some((lightest, heaviest))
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
    let style = get([NameId::TYPOGRAPHIC_SUBFAMILY_NAME, NameId::SUBFAMILY_NAME]).unwrap_or_default();
    let any_weight = font.axes().get_by_tag(Tag::new(b"wght")).is_some();
    let slanted = |word: &&str| ["italic", "oblique"].iter().any(|s| word.eq_ignore_ascii_case(s));
    let style: Vec<&str> = match style.split_whitespace() {
        words if any_weight => words.filter(slanted).collect(),
        words => words.filter(|w| !w.eq_ignore_ascii_case("regular")).collect(),
    };
    match family {
        family if family.is_empty() || style.is_empty() => family,
        family => format!("{family} {}", style.join(" ")),
    }
}

/// What the OS/2 table's `fsType` forbids. Of several permissions, the
/// loosest holds.
fn restriction(fs_type: u16) -> Option<&'static str> {
    match fs_type {
        t if t & 0x200 != 0 => Some("may be carried only as pictures of its letters"),
        t if t & 0x8 != 0 => Some("may be carried only by documents, for viewing and editing"),
        t if t & 0x4 != 0 => Some("may be carried only by documents, for viewing and printing"),
        t if t & 0x2 != 0 => Some("may not be carried by anything without its maker's permission"),
        _ => None,
    }
}

/// The font a project without one gets with its first text (EP-35):
/// Atkinson Hyperlegible Next, from the editor itself.
pub const DEFAULT: &[u8] =
    include_bytes!("../../../assets/fonts/atkinson-hyperlegible-next/AtkinsonHyperlegibleNext-wght.ttf");
/// What its file is called in a project.
pub const DEFAULT_FILE: &str = "AtkinsonHyperlegibleNext-wght.ttf";
/// The licence that goes with every copy of it (the SIL Open Font License).
const DEFAULT_LICENCE: &str = include_str!("../../../assets/fonts/atkinson-hyperlegible-next/OFL.txt");

/// Puts the default font's licence beside each copy of it that `project`
/// saved in `dir`, unless there's a file of that name.
pub fn write_licences(project: &Project, assets: &AssetFiles, dir: &Path) -> io::Result<()> {
    for (id, asset) in &project.assets {
        if asset.kind != AssetKind::Font || assets.get(*id) != Some(DEFAULT) {
            continue;
        }
        let stem = asset.path.file_stem().unwrap_or_default().to_string_lossy();
        let path = dir.join(asset.path.with_file_name(format!("{stem}-OFL.txt")));
        if !path.exists() {
            fs::write(path, DEFAULT_LICENCE)?;
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub use super::DEFAULT as ATKINSON;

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

    /// The repository's font as another: with this style, as long as
    /// "Regular", in place of that, and, if not `variable`, with one weight.
    fn styled(style: &str, variable: bool) -> Vec<u8> {
        let mut font = ATKINSON.to_vec();
        let utf16 = |s: &str| s.encode_utf16().flat_map(u16::to_be_bytes).collect::<Vec<u8>>();
        let (regular, style) = (utf16("Regular"), utf16(style));
        assert_eq!(regular.len(), style.len());
        let (names, len) = table(&font, b"name");
        for at in names..names + len - regular.len() {
            if font[at..].starts_with(&regular) {
                font[at..at + style.len()].copy_from_slice(&style);
            }
        }
        let count = u16::from_be_bytes([font[4], font[5]]) as usize;
        for record in (0..count).map(|i| 12 + 16 * i) {
            if !variable && &font[record..record + 4] == b"fvar" {
                font[record..record + 4].copy_from_slice(b"fvax");
            }
        }
        font
    }

    #[test]
    fn a_style_is_named_but_not_a_weight_each_text_picks() {
        let name = |style, variable| read(&styled(style, variable)).unwrap().name;
        assert_eq!(name("Regular", false), "Atkinson Hyperlegible Next", "that goes without saying");
        assert_eq!(name("Heavier", false), "Atkinson Hyperlegible Next Heavier");
        assert_eq!(name("Heavier", true), "Atkinson Hyperlegible Next");
        assert_eq!(name("Oblique", true), "Atkinson Hyperlegible Next Oblique", "a file of its own");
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
    fn only_a_variable_font_has_a_range_of_weights() {
        assert_eq!(weights(ATKINSON), Some((200.0, 800.0)));
        assert_eq!(weights(&styled("Regular", false)), None);
        assert_eq!(weights(b"no font"), None);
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
        assert!(restriction(0x200).unwrap().contains("pictures"));
        assert!(restriction(0x2 | 0x8).unwrap().contains("editing"));
    }
}
