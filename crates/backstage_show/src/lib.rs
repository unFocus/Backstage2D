//! Shows textures that another process draws into in GTK, with no copy between
//! them (ADR 0002, option C). `backstage_share` makes them.
//!
//! It holds the editor's half of the `unsafe` code for that, two calls to GTK,
//! and nothing else: only the editor links it. Linux only so far; empty
//! elsewhere.

#[cfg(target_os = "linux")]
mod dmabuf;

#[cfg(target_os = "linux")]
pub use dmabuf::{SharedTexture, modifiers, show};
