//! How the stage's frames reach the window (ADR 0002): in textures shared with
//! the stage, or copied through shared memory.

use crate::supervisor::Frame;
use backstage_protocol::ToStage;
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

/// What asks the stage to share its textures. `None`: copy.
pub fn offer(display: &gdk::Display) -> Option<ToStage> {
    match Wanted::from_env() {
        Wanted::Copied => None,
        wanted => shareable(display, wanted),
    }
}

/// On Windows, whether sharing will be tried, and if so, what
/// `VK_LOADER_DRIVERS_SELECT` has to be for GTK to draw on the stage's GPU, the
/// fast one, as sharing needs. `Some(None)` where GTK does already, or can't.
pub fn gtk_driver() -> Option<Option<&'static str>> {
    #[cfg(windows)]
    if Wanted::from_env() != Wanted::Copied {
        return Some(backstage_show::fast_gpu_driver());
    }
    None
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
    let pixels = pixels(texture);
    if pixels.iter().all(|&byte| byte == 0) {
        return Err("GTK can't read the stage's textures".into()); // a real frame is opaque
    }
    #[cfg(windows)]
    drawn(texture, &pixels, renderer)?;
    Ok(())
}

fn pixels(texture: &gdk::Texture) -> Vec<u8> {
    let stride = texture.width() as usize * 4;
    let mut pixels = vec![0; stride * texture.height() as usize];
    texture.download(&mut pixels, stride);
    pixels
}

/// Reading a texture back goes through Direct3D here, not through Vulkan, which
/// GTK draws with and which could be on another GPU. So this draws it too, and
/// compares that with its `pixels`.
#[cfg(windows)]
fn drawn(texture: &gdk::Texture, pixels: &[u8], renderer: Option<&gsk::Renderer>) -> Result<(), String> {
    let vulkan = renderer.filter(|r| r.type_().name() == "GskVulkanRenderer");
    let renderer = vulkan.ok_or("GTK doesn't draw with Vulkan")?;
    let area = gtk::graphene::Rect::new(0.0, 0.0, texture.width() as f32, texture.height() as f32);
    let drawn = renderer.render_texture(gsk::TextureNode::new(texture, &area), Some(&area));
    if !alike(pixels, &self::pixels(&drawn)) {
        return Err("GTK draws the stage's textures wrong".into());
    }
    Ok(())
}

/// Whether two images are the same, but for rounding.
#[cfg_attr(not(windows), allow(dead_code))]
fn alike(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 2)
}

#[cfg(target_os = "linux")]
fn shareable(display: &gdk::Display, _wanted: Wanted) -> Option<ToStage> {
    let modifiers = backstage_show::modifiers(display);
    if modifiers.is_empty() {
        eprintln!("copying frames: GTK can't show shared textures here");
        return None;
    }
    Some(ToStage::ShareFrames { modifiers })
}

#[cfg(windows)]
fn shareable(_display: &gdk::Display, _wanted: Wanted) -> Option<ToStage> {
    match backstage_show::gtk_gpu() {
        Ok(adapter) => Some(ToStage::ShareD3d12 { adapter }),
        Err(why) => {
            eprintln!("copying frames: {why}");
            None
        }
    }
}

#[cfg(target_os = "macos")]
fn shareable(_display: &gdk::Display, wanted: Wanted) -> Option<ToStage> {
    // Opt-in until Mach-port handoff replaces `kIOSurfaceIsGlobal`.
    (wanted == Wanted::Shared).then_some(ToStage::ShareIoSurface)
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
fn shareable(_display: &gdk::Display, wanted: Wanted) -> Option<ToStage> {
    if wanted == Wanted::Shared {
        eprintln!("copying frames: sharing them isn't built for this system yet");
    }
    None
}

/// The frame for GTK. Only a shared one can fail.
#[cfg_attr(not(any(target_os = "linux", target_os = "macos")), allow(unused_variables))]
pub fn texture(frame: Frame, display: &gdk::Display) -> Result<gdk::Texture, String> {
    match frame {
        Frame::Copied { pixels, width, height, stride } => {
            let format = gdk::MemoryFormat::R8g8b8a8;
            Ok(gdk::MemoryTexture::new(width as i32, height as i32, format, &pixels, stride as usize)
                .upcast())
        }
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        Frame::Shared { texture, in_use } => backstage_show::show(display, &texture, move || drop(in_use)),
        #[cfg(windows)]
        Frame::Shared { texture, in_use } => backstage_show::show(&texture, move || drop(in_use)),
    }
}

#[cfg(test)]
mod tests {
    use super::{Wanted, alike};

    #[test]
    fn images_are_alike_but_for_rounding() {
        assert!(alike(&[0, 100, 255], &[2, 99, 254]));
        assert!(!alike(&[0, 100, 255], &[0, 103, 255]));
        assert!(!alike(&[0, 100], &[0, 100, 255]));
    }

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
