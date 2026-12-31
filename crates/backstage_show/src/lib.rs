//! Shows textures that another process draws into in GTK, with no copy between
//! them (ADR 0002, option C). `backstage_share` makes them.
//!
//! It holds the editor's half of the `unsafe` code for that, and nothing else:
//! only the editor links it.

#[cfg(target_os = "linux")]
mod dmabuf;

#[cfg(target_os = "linux")]
pub use dmabuf::{SharedTexture, modifiers, show};

#[cfg(windows)]
mod d3d12;
#[cfg(windows)]
mod gpus;

#[cfg(windows)]
pub use d3d12::{Reader, SharedTexture, show};
#[cfg(windows)]
pub use gpus::{Gpu, fast_gpu_driver, gpus, gtk_gpu};

#[cfg(target_os = "macos")]
mod iosurface;

#[cfg(target_os = "macos")]
pub use iosurface::{SharedTexture, lookup, show};
