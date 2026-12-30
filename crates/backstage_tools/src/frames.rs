//! How the stage's frames reach the window (ADR 0002): in textures shared with
//! the stage, or copied through shared memory.

use crate::supervisor::Frame;
use gtk::{gdk, prelude::*};
use relm4::gtk;

/// `shared` asks the stage for shared textures, and `copied` doesn't. Copying
/// is still the default.
pub const FRAMES_ENV: &str = "BACKSTAGE_FRAMES";

/// Whether to ask for shared textures. The error is for a value we don't know.
fn wanted(value: Option<&str>) -> Result<bool, String> {
    match value {
        None | Some("" | "copied") => Ok(false),
        Some("shared") => Ok(true),
        Some(other) => Err(format!("{FRAMES_ENV}={other:?} is neither \"shared\" nor \"copied\"")),
    }
}

/// The texture layouts to offer the stage. None: copy.
pub fn layouts(display: &gdk::Display) -> Vec<u64> {
    let value = std::env::var(FRAMES_ENV).ok();
    match wanted(value.as_deref()) {
        Ok(true) => shareable(display),
        Ok(false) => Vec::new(),
        Err(e) => {
            eprintln!("{e}");
            Vec::new()
        }
    }
}

#[cfg(target_os = "linux")]
fn shareable(display: &gdk::Display) -> Vec<u64> {
    let layouts = backstage_show::modifiers(display);
    if layouts.is_empty() {
        eprintln!("copying frames: GTK can't show shared textures here");
    }
    layouts
}

#[cfg(not(target_os = "linux"))]
fn shareable(_display: &gdk::Display) -> Vec<u64> {
    eprintln!("copying frames: sharing them isn't built for this system yet");
    Vec::new()
}

/// The frame for GTK. Only a shared one can fail.
#[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
pub fn texture(frame: Frame, display: &gdk::Display) -> Result<gdk::Texture, String> {
    match frame {
        Frame::Copied { pixels, width, height, stride } => {
            let format = gdk::MemoryFormat::R8g8b8a8;
            Ok(gdk::MemoryTexture::new(width as i32, height as i32, format, &pixels, stride as usize)
                .upcast())
        }
        #[cfg(target_os = "linux")]
        Frame::Shared { texture, in_use } => backstage_show::show(display, &texture, move || drop(in_use)),
    }
}

#[cfg(test)]
mod tests {
    use super::wanted;

    #[test]
    fn frames_are_copied_unless_asked_otherwise() {
        assert_eq!(wanted(None), Ok(false));
        assert_eq!(wanted(Some("copied")), Ok(false));
        assert_eq!(wanted(Some("shared")), Ok(true));
        assert!(wanted(Some("fast")).unwrap_err().contains("fast"));
    }
}
