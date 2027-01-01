//! Editing a project: commands and their inverses, the document (a project
//! plus its undo history), and the pure functions that turn work on the
//! stage into commands. The editor's tools and stage share it. Games and the
//! player never link it. See `docs/adr/0004-commands-and-document-authority.md`.
//!
//! What a project *is* lives in `backstage_core`; this crate only changes one.

#![forbid(unsafe_code)]

mod animations;
mod arrange;
mod carve;
mod combine;
mod command;
mod compositions;
mod document;
mod draw_into;
mod edit;
mod instances;
mod keys;
pub mod level_grid;
pub mod outline;
mod region;

pub use animations::{
    AnimationError, MIN_DURATION, Timing, add_animation, duplicate_animation, remove_animation,
    rename_animation, set_default_animation, shortest_duration, time_animation,
};
pub use arrange::{
    ArrangeError, Clip, Cost, MadeIds, Placed, Regrouped, Restack, Spot, copy_nodes, cut_nodes,
    duplicate_nodes, group_nodes, make_composition, paste_nodes, put_back_nodes, rearrange_nodes, restack,
    selectable_nodes, shows, ungroup_nodes,
};
pub use carve::{CarveError, Carved, carve_lines};
pub use combine::{Combine, CombineError, Combined, combine_shapes};
pub use command::{Command, CommandError};
pub use compositions::{
    CompositionError, add_composition, place_composition, remove_composition, rename_composition,
    shown_origin,
};
pub use document::{Document, Entry, EntryError, ReplayError};
pub use draw_into::{DrawMode, Drawn, draw_into};
pub use edit::{
    At, DrawPaint, Figure, PenPoint, draw_path, draw_shape, edit_points, fill_path, move_nodes, new_light,
    new_name, pen_path, place_light, place_text, remove_nodes, rotate_node, scale_node, set_values, snap,
    snapped_move, transform_nodes,
};
pub use instances::{PlayEdit, play_edit, rest_offset};
pub use keys::{
    KeyAt, KeysError, ease_keys, key_here, limited_move, locked_nodes, move_keys, remove_keys, rest_from_here,
};
pub use level_grid::{
    cell_at, cell_center, cell_name, cell_rect, erase_cell, instance_in_cell, normalize_tags, paint_cell,
    parent_to_comp, target_parent,
};

#[cfg(any(test, feature = "test-util"))]
pub mod test_util;
