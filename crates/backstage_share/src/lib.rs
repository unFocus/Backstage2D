//! Textures that this process draws into with wgpu and another process shows,
//! with no copy between them (ADR 0002, option C). wgpu can't make one, so
//! this crate asks Vulkan or Direct3D 12 for it and gives it to wgpu.
//!
//! It holds the stage's half of the `unsafe` code for that, and nothing else:
//! which frame is in which texture, and when one may be drawn into again, is up
//! to the stage.

#[cfg(target_os = "linux")]
mod dmabuf;

#[cfg(target_os = "linux")]
pub use dmabuf::{FORMAT, Plane, SharedTexture, create, modifiers};

#[cfg(windows)]
mod d3d12;

#[cfg(windows)]
pub use d3d12::{FORMAT, SharedTexture, adapter, create, hand_over};

#[cfg(target_os = "macos")]
mod iosurface;

#[cfg(target_os = "macos")]
pub use iosurface::{FORMAT, OwnedIoSurface, SharedTexture, create};

#[cfg(all(target_os = "macos", feature = "testing"))]
pub mod testing {
    pub use crate::iosurface::lookup_and_read;
}

#[cfg(all(windows, feature = "testing"))]
pub mod testing;
