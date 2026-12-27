//! Backstage2D game code: the checker and, later, the interpreter for ADR
//! 0009's value-semantics subset of Rust. See `docs/scripting.md`.
//!
//! So far: [`subset`], an early lint of the rules visible in the syntax.

#![forbid(unsafe_code)]

pub mod subset;
