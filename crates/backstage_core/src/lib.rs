//! Backstage2D core: the document model (projects, compositions, animations)
//! and time. See `docs/adr/0003-document-model.md`.
//!
//! This crate must not depend on any renderer or GUI framework. See
//! `docs/architecture.md`.

pub mod animation;
pub mod assets;
pub mod collide;
pub mod command;
pub mod document;
pub mod edit;
pub mod editor;
pub mod eval;
mod fnv;
pub mod game;
pub mod geom;
pub mod graph;
pub mod id;
pub mod input;
pub mod io;
pub mod lighting;
pub mod movie;
pub mod node;
pub mod outline;
pub mod portable_path;
pub mod project;
pub mod rate;
pub mod replay;
pub mod sample;
pub mod shape;
pub mod song;
pub mod sound;
pub mod step;
pub mod synth;
pub mod time;
pub mod validate;
pub mod world;

pub use animation::{Animation, Ease, EasePreset, Key, LoopMode, Marker, Property, Track, Value, ValueKind};
pub use assets::AssetFiles;
pub use collide::{Aabb, Circle, Collider, Contact, Hit};
pub use command::{Command, CommandError};
pub use document::{Document, Entry, EntryError, ReplayError};
pub use eval::{DrawContent, DrawItem, LightItem, NodeState, Scene, evaluate, evaluate_from};
pub use game::{Cx, Game, NoGame};
pub use geom::{Color, ColorTransform, Transform, Vec2};
pub use graph::{Fired, Graph, Transition, Trigger};
pub use id::{
    AnimId, AssetId, ClockId, CompId, DrawingId, MaterialId, NodeId, ParseIdError, SoundId, StateId,
};
pub use input::{Binding, InputEvent, InputFrame, InputState, PointerButton};
pub use io::{
    LoadError, SaveError, from_files, load, load_asset_files, load_editor_prefs, save, save_asset_files,
    save_with_prefs, to_files, to_files_with_prefs,
};
pub use lighting::{Bloom, Glass, Light, Lighting, Material};
pub use movie::{
    MOVIE_EXTENSION, MOVIE_VERSION, Movie, MovieError, PublishError, default_movie_name, movie_path, publish,
    publish_to, read_movie,
};
pub use node::{
    Align, BlendMode, Drawing, Figures, Instance, Node, NodeFlags, NodeKind, Props, Repeat, Text, TimeMode,
};
pub use project::{
    Asset, AssetKind, ClockDef, Composition, DEFAULT_TICK_RATE, EditorPrefs, FORMAT_VERSION, Project,
    ProjectSettings, PublishSettings, ViewMode,
};
pub use rate::{Accumulator, ParseRateError, Rate};
pub use shape::{
    FillRule, GradientStop, LineCap, LineJoin, Paint, PathCmd, ReliefLayer, Shape, Stroke, StyledPath,
};
pub use song::{Beats, Instrument, Part, Pattern, Song, SongNote};
pub use sound::{Bus, Music, MusicId, Sound, SoundSource};
pub use step::{Elapsed, MAX_TICKS_PER_FRAME, Ticker, step};
pub use synth::{Envelope, Note, Pitch, Synth, Vibrato, Voice, Wave};
pub use time::{FLICKS_PER_SECOND, ParseTimeError, Time, TimeGrid};
pub use validate::ValidationError;
pub use world::{ClockState, Handle, Instance as InstanceState, Layer, Mixer, Weight, World};

#[cfg(test)]
pub(crate) mod test_util;
