//! DMA-BUF, Linux's handle to GPU memory that processes can pass around.

use gtk::{gdk, prelude::*};
use std::fs::File;
use std::io::{Seek, SeekFrom};
use std::os::fd::{AsRawFd, OwnedFd};
use std::sync::{Arc, Mutex, PoisonError};

/// `DRM_FORMAT_ABGR8888`: one byte each of red, green, blue, and alpha, in that
/// order. What `backstage_share` makes.
const FOURCC: u32 = u32::from_le_bytes(*b"AB24");

/// Another process's texture.
#[derive(Debug, Clone)]
pub struct SharedTexture {
    pub fd: Arc<OwnedFd>,
    pub width: u32,
    pub height: u32,
    /// How the pixels are arranged: one of [`modifiers`].
    pub modifier: u64,
    /// Where they start in its memory.
    pub offset: u32,
    /// Bytes from one row to the next.
    pub stride: u32,
}

/// The arrangements of pixels (DRM modifiers) that GTK can show here.
pub fn modifiers(display: &gdk::Display) -> Vec<u64> {
    let formats = display.dmabuf_formats();
    let all = (0..formats.n_formats()).map(|i| formats.format(i));
    let mut modifiers: Vec<u64> = all.filter(|(fourcc, _)| *fourcc == FOURCC).map(|(_, m)| m).collect();
    modifiers.sort_unstable();
    modifiers.dedup();
    modifiers
}

/// The texture for GTK, which calls `released` when it's done with it, maybe on
/// another thread. Nothing may draw into it until then. If GTK refuses it,
/// `released` is dropped, not called.
pub fn show(
    display: &gdk::Display,
    texture: &SharedTexture,
    released: impl FnOnce() + Send + 'static,
) -> Result<gdk::Texture, String> {
    fits(texture)?;
    let builder = gdk::DmabufTextureBuilder::new()
        .set_display(display)
        .set_width(texture.width)
        .set_height(texture.height)
        .set_fourcc(FOURCC)
        .set_modifier(texture.modifier)
        .set_n_planes(1)
        .set_offset(0, texture.offset)
        .set_stride(0, texture.stride);
    // gtk4-rs leaks the release function when GTK refuses the texture, so what
    // it holds has to be reachable from here too.
    let held = Arc::new(Mutex::new(Some((texture.fd.clone(), released))));
    let take = |held: &Mutex<Option<_>>| held.lock().unwrap_or_else(PoisonError::into_inner).take();
    let theirs = held.clone();
    // SAFETY: the descriptor has to stay open until GTK is done with the
    // texture. The release function owns a share of it, and closes it only
    // then.
    let result = unsafe {
        builder.set_fd(0, texture.fd.as_raw_fd()).build_with_release_func(move || {
            if let Some((fd, released)) = take(&theirs) {
                drop(fd);
                released();
            }
        })
    };
    result.map_err(|e| {
        drop(take(&held));
        format!("GTK can't show a shared texture: {e}")
    })
}

/// Refuses a texture that would reach past its memory.
fn fits(texture: &SharedTexture) -> Result<(), String> {
    let SharedTexture { width, height, offset, stride, .. } = *texture;
    let copy = texture.fd.try_clone().map_err(|e| format!("a shared texture's descriptor: {e}"))?;
    let len =
        File::from(copy).seek(SeekFrom::End(0)).map_err(|e| format!("measuring a shared texture: {e}"))?;
    let end = offset as u64 + stride as u64 * height as u64;
    if width == 0 || height == 0 || (stride as u64) < width as u64 * 4 || end > len {
        return Err(format!("a shared texture of {width}x{height} doesn't fit its {len} bytes"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_texture_must_fit_its_memory() {
        let path = std::env::temp_dir().join(format!("backstage-show-{}", std::process::id()));
        let file = File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        file.set_len(16 + 40 * 5).unwrap();
        let good = SharedTexture {
            fd: Arc::new(file.into()),
            width: 10,
            height: 5,
            modifier: 0,
            offset: 16,
            stride: 40,
        };
        assert_eq!(fits(&good), Ok(()));
        for bad in [
            SharedTexture { offset: 17, ..good.clone() },
            SharedTexture { height: 6, ..good.clone() },
            SharedTexture { width: 11, ..good.clone() },
            SharedTexture { height: 0, ..good.clone() },
            SharedTexture { stride: u32::MAX, height: u32::MAX, ..good.clone() },
        ] {
            assert!(fits(&bad).unwrap_err().contains("doesn't fit"), "{bad:?}");
        }
    }
}
