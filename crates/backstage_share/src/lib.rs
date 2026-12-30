//! Textures that this process draws into with wgpu and another process shows,
//! with no copy between them (ADR 0002, option C). wgpu can't make one, so
//! this crate asks Vulkan for the image and gives it to wgpu.
//!
//! It holds the stage's half of the `unsafe` code for that, and nothing else:
//! which frame is in which texture, and when one may be drawn into again, is up
//! to the stage. Linux only so far; empty elsewhere.

#[cfg(target_os = "linux")]
mod dmabuf;

#[cfg(target_os = "linux")]
pub use dmabuf::{FORMAT, Plane, SharedTexture, create, modifiers};
