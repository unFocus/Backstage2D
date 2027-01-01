//! Backstage2D tools: the editor GUI (GTK 4 + Relm4).
//!
//! Hosts the panels and shows the stage section, whose frames come from a
//! separate `backstage_stage` process. See `docs/adr/0001-gui-framework.md`
//! and `docs/adr/0002-stage-process-isolation.md`.

#![forbid(unsafe_code)]

pub mod actions;
pub mod animation_menu;
pub mod app;
pub mod appearance;
mod arrange;
pub mod build_view;
pub mod bundle;
pub mod cli;
pub mod clocks;
pub mod code_editor;
pub mod code_files;
mod context_menu;
pub mod delete_key;
pub mod direct_composition;
pub mod fonts;
pub mod frames;
pub mod game_build;
pub mod game_publish;
pub mod health;
pub mod import;
pub mod imports;
mod keys;
mod layer_drop;
pub mod layers;
pub mod library;
pub mod names;
pub mod open_document;
pub mod paint;
pub mod path;
pub mod pen;
pub mod play;
pub mod preferences;
mod process_tree;
pub mod project_code;
pub mod properties;
pub mod recovery;
pub mod relief;
pub mod scenes;
pub mod selection;
pub mod smoke;
pub mod song_editor;
pub mod songs;
pub mod sounds;
pub mod stage_view;
pub mod starter;
pub mod stderr_tail;
pub mod supervisor;
pub mod synths;
pub mod text;
pub mod timeline;
pub mod tool_options;
pub mod tools;
pub mod tree;
pub mod trust;
pub mod ui_driver;
pub mod update;
pub mod view_bar;
pub mod web_publish;
pub mod welcome;
pub mod working_copy;
pub mod zoom;
