//! Makes the brick breaker's project, art and all ([`project`]), and tests the
//! game. The game's code is the project's own, in
//! `samples/brick_breaker.bs2d/src/`: a complete project, which a copy of
//! works anywhere. This crate builds both into one program, for the web too.

#![forbid(unsafe_code)]

pub mod project;

pub use brick_breaker_project::*;
pub use project::{asset_files, project};
