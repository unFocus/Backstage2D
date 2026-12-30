//! How the stage's frames reach the window (ADR 0002): in textures shared with
//! the stage, or copied through shared memory.

use crate::supervisor::Frame;
use gtk::{gdk, gsk, prelude::*};
use relm4::gtk;

/// `shared` or `copied` decides it. Otherwise it's [`Wanted::Best`].
pub const FRAMES_ENV: &str = "BACKSTAGE_FRAMES";

/// Which way frames should travel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    /// Shared where that works and is faster.
    Best,
    Shared,
    Copied,
}

impl Wanted {
    fn from_env() -> Self {
        Self::parse(std::env::var(FRAMES_ENV).ok().as_deref())
    }

    fn parse(value: Option<&str>) -> Self {
        match value {
            None | Some("") => Self::Best,
            Some("shared") => Self::Shared,
            Some("copied") => Self::Copied,
            Some(other) => {
                eprintln!("{FRAMES_ENV}={other:?} is neither \"shared\" nor \"copied\"");
                Self::Best
            }
        }
    }
}

/// The texture layouts to offer the stage. None: copy.
pub fn layouts(display: &gdk::Display) -> Vec<u64> {
    match Wanted::from_env() {
        Wanted::Copied => Vec::new(),
        wanted => shareable(display, wanted),
    }
}

/// Checks the first shared frame, which `renderer` is to draw. The error says
/// why frames had better be copied.
pub fn check(texture: &gdk::Texture, renderer: Option<&gsk::Renderer>) -> Result<(), String> {
    // It would copy the frame back from the GPU, more slowly than the stage does.
    if Wanted::from_env() == Wanted::Best && renderer.is_some_and(|r| r.is::<gsk::CairoRenderer>()) {
        return Err("GTK draws without the GPU".into());
    }
    // GTK may find that it can't read a texture only once it draws it, and then
    // it tells nobody: it warns in the log, and shows nothing. Reading one back
    // tries the same, and leaves `pixels` as they are if it fails.
    let stride = texture.width() as usize * 4;
    let mut pixels = vec![0; stride * texture.height() as usize];
    texture.download(&mut pixels, stride);
    if pixels.iter().all(|&byte| byte == 0) {
        return Err("GTK can't read the stage's textures".into()); // a real frame is opaque
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn shareable(display: &gdk::Display, _wanted: Wanted) -> Vec<u64> {
    let layouts = backstage_show::modifiers(display);
    if layouts.is_empty() {
        eprintln!("copying frames: GTK can't show shared textures here");
    }
    layouts
}

#[cfg(not(target_os = "linux"))]
fn shareable(_display: &gdk::Display, wanted: Wanted) -> Vec<u64> {
    if wanted == Wanted::Shared {
        eprintln!("copying frames: sharing them isn't built for this system yet");
    }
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
    use super::Wanted;

    #[test]
    fn the_variable_decides_and_a_wrong_one_does_not() {
        for (value, wanted) in [
            (None, Wanted::Best),
            (Some(""), Wanted::Best),
            (Some("shared"), Wanted::Shared),
            (Some("copied"), Wanted::Copied),
            (Some("fast"), Wanted::Best),
        ] {
            assert_eq!(Wanted::parse(value), wanted, "{value:?}");
        }
    }
}
