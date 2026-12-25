# Spec: editor panels

**Status:** Proposed (2026-12-13). Settled before the look editor added
anything to the panels. It covers what each panel is for, so a new feature
finds its place instead of growing a new panel.

## Intent
Flash's arrangement, made a little stricter. Each panel answers one
question, and no two panels show the same thing:

- **Timeline:** what's in the edited composition, and when it changes.
- **Library:** what the project is made of, the things you place or
  assign by name.
- **Imports:** which files the project was given.
- **Properties:** what the selected thing is, and how to change it.
- **Stage:** what it looks like. You edit here directly, with the tool
  chosen in the strip at its left edge (Flash's Tools panel, part of the
  stage rather than a panel) and that tool's options in a bar beside it. How it's shown (zoom, preview light) is in the
  view bar at its bottom right.

The line that matters most runs between **imported** and
**production-ready**. Imports holds files: an SVG, a PNG, a WAV, a font
file. The Library holds what you made from them: a composition, a bitmap,
a sound, a font, a material. You place and assign Library items, never
files.

**Structure and time are separate.** The node tree is fixed, and
animations only key properties ([compositions and animation](compositions-and-animation.md)),
so the tree's structure (order, grouping, names, hide, lock, outline) is an
outliner that works the same whatever animation is shown, with one
animation's keys beside it. In Flash a layer's content changed per
keyframe, so layers and time had to share one interface; here they share
one panel only to save showing the tree twice.

## Requirements

| ID | Requirement | Status | Verifies |
|---|---|---|---|
| EP-1 | The **timeline holds the outliner.** Its left column is the edited composition's node tree: select, expand and collapse, rename (F2 or a double-click), hide, lock, outline, and double-click an instance to edit its composition. Each row's keys sit beside it, scrolling with it. There is no separate Layers panel. | Built | `timeline.rs` and `layers.rs` unit tests; headless session |
| EP-2 | The timeline's **key area can be hidden** (Keys in its bar), which leaves just the outliner at its column's width, for scenes you don't animate. The choice is saved with the project (`EditorPrefs::hide_keys`, written only when set), but it's a view choice, not an edit: it can't be undone and doesn't mark the project changed (ADR 0005's addendum). | Built | `timeline.rs` and `io.rs` tests; `prefs_are_saved_with_the_project_but_are_never_edits`; headless session |
| EP-3 | The **Library lists production items** in sections: compositions (scenes marked), materials, bitmaps, fonts, and sounds. Each row says where its item came from ("from paddle.svg") or what it is ("Synth", "2 animations", "Glass · 2 uses"). Double-clicking a composition edits it. Clicking a material shows it in Properties; + adds a material, and Delete removes one that nothing uses (otherwise the status line says what uses it). | Built | `library.rs` tests; headless session |
| EP-4 | **Imports lists files**, one row per asset file: its path, its kind and size, whether published games carry it ("ships") or only the editor keeps it ("source"), and what uses it ("Brick (composition)", "Zap (sound)", "unused"). | Built | `imports.rs` tests |
| EP-5 | **Importing makes both:** a file in Imports, and an item in the Library made from it. File → Import… (Ctrl+R) does this for SVGs today. | Partial: SVG only | `import.rs` tests |
| EP-6 | **Properties inspects the selection:** a node's fields, or the document's settings (and lighting, DE-42) when nothing is selected, or a material clicked in the Library until any pick (on the stage, even of empty space, in the outliner, Escape, or another Library row), or until another composition or document is opened. A shape's or text's material is picked from a dropdown (None, the palette, New material…; "mixed" shows blank) and shows with its own fields. Editing them changes the shared material, and Properties says how many paths and texts share it. | Built | `properties.rs` tests; headless session |
| EP-7 | **Outliner rows:** groups expand and collapse (session state, not saved; everything starts expanded), and a collapsed row shows its whole subtree's keys, dimmer. An instance has no expander: its content is another composition. | Built | `collapsed_rows_summarize_their_subtree_and_the_timeline_mirrors_the_tree`, `groups_expand_and_collapse` |
| EP-8 | **Hide, lock, and outline** are toggles on each row, editor-only (saved, undoable, never seen by playback), applying to the node's subtree; an inherited toggle shows faded. Hidden nodes aren't drawn on the editor's stage; outlined ones are thin outlines in the node's colour (its row's swatch); locked ones can't be edited in Properties or picked. Hidden and locked rows' names are dimmed. | Built | `flag_edits_toggle_one_flag_and_undo_exactly`, `rows_carry_own_and_inherited_flags`; `backstage_stage::view` tests |
| EP-9 | **Entering a composition** (Flash's "edit symbol"): double-clicking an instance on the stage (with the Select tool, inside groups too) or in the outliner, or a composition in the Library, edits it in isolation, its origin at the stage centre with a small dark cross. A breadcrumb over the stage ("Stage › Ball") goes back, hidden at the root. Entering or leaving clears the selection, expands every group, and shows the default animation paused at 0. A restarted stage comes back in it (the edited composition travels with `Transport`). Editing in place, with the parent around it, comes later. | Built | `entering_goes_deeper_and_crumbs_go_back`, `pruning_keeps_the_root_and_drops_missing_compositions`; `double_clicking_an_instance_asks_to_enter_it`, `a_double_click_enters_what_the_second_press_was_on`, `double_clicking_a_handle_enters_only_what_is_selected` (stage protocol); UI smoke; headless session |
| EP-10 | **Selection** is an ordered list of the edited composition's nodes, the last primary; Properties shows the primary. Panels set one node (clicking the primary's row in the outliner drops the others); on the stage, Shift+click and the marquee select several. Escape, a click on empty stage, or a click below the timeline's rows clears it. The editor owns it and the stage mirrors it ([ADR 0005](../adr/0005-edit-state.md)). | Built | `sends_changes_once_and_again_after_a_reset`, `picks_apply_only_to_the_edited_composition`, `picking_the_primary_row_drops_the_rest_of_the_selection`; stage integration tests |
| EP-11 | **Properties edits rest values.** A property the shown animation keys is marked ◆: editing it changes the rest value, not the keys. Every change is a command, so it's undoable. Keying at the playhead from Properties comes later. | Partial: rest values only | `properties.rs` tests |
| EP-12 | **The playhead:** the editor owns the transport (the edited composition, its animation, its clock, playing or not) and resends it whenever a stage connects. The stage starts paused at 0, as in Flash; Enter plays and pauses, and scrubbing pauses. Seeking just evaluates another moment, so free-running nested instances move with it. | Built | `the_playhead_pauses_plays_and_loops_like_the_stage`, `scrubbing_snaps_to_the_grid_and_stays_in_the_animation`; stage integration tests |
| EP-13 | **Grids are editing aids, not playback:** the time grid snaps the playhead (and later keys) to N ticks a second (60 by default); with spatial snapping on (Ctrl+'), moves put the primary node's pivot on the grid and scale handles the dragged corner, and the grid shows. Both are `EditorPrefs`: editor view state the stage mirrors (`ToStage::Prefs`), saved with the project but never undone and never marking it changed. | Built | `scrubbing_snaps_to_the_grid_and_stays_in_the_animation`; golden `sample_t0_grid_550x400_1x.png`; stage integration tests (`prefs_are_not_edits`); `grid_edits_change_only_their_field` |
| EP-14 | **Keys step aside:** window shortcuts (Enter, Escape, arrows, Ctrl+Z) yield to a focused text field or spin button, or an open popover. | Built | `keys_belong_to_focus` in `app.rs`; headless session |
| EP-15 | **Relief in Properties:** a shape's relief layers (DE-23), in the order they apply. A dropdown picks the layer the fields edit, and its kind (Solid, Over, Soft; a Line stays a line) and measures (level, lift, dome, width, amount) are edited there. Buttons move a layer earlier or later, remove it, or add a soft swell from one of the shape's paths, sized to it, or a groove along one with a stroke (DE-21); the fields follow the layer an edit makes or moves. Each change is one `SetNodeKind`, so it undoes exactly. An unlit project shows a note, since relief draws only when lit. Flipbooks wait for per-drawing relief (DE-25). | Built (2026-12-14) | `relief.rs` tests (`a_stroked_path_is_carved_as_a_groove`, `setting_a_measure_changes_only_it`, `layers_move_and_go_within_the_stack`); headless session |
| EP-16 | **The tool strip** at the stage's left edge chooses what a press on the stage does: Select (V), Points (A, DE-4), Rectangle (R), Ellipse (O), Line (N), and Pen (P) (DE-2), or Light (L, DE-40). The tool stays until another is chosen, the status line says what the new one does, and the stage mirrors it (`ToStage::Tool`, [ADR 0005's addendum](../adr/0005-edit-state.md)). It's session state: never saved, starting with Select. | Built (2026-12-17) | `the_stage_hears_of_a_tool_only_when_it_changes`, `the_strip_lists_each_tool_once_with_its_own_key` (`tools.rs`); headless session |
| EP-17 | **A light in Properties:** colour, intensity, radius, and height, each one `SetNodeKind`. A field sends only its own value, compared as it shows it, so focusing one edits nothing. Unlit, a note says lights need lighting. | Built (2026-12-17) | `a_light_shows_its_fields_and_only_lights_do`, `light_edits_set_the_nodes_light_and_undo_exactly` (`properties.rs`) |
| EP-18 | **Stage zoom and pan,** 5% to 3200%. The wheel or two fingers on a touchpad pan (Shift: sideways), as do the middle button and Space+drag; Ctrl+wheel and a pinch zoom at the pointer. On a touchscreen two fingers pan and zoom at once, keeping what's under them there, and one finger is the pointer: its press reaches the stage once it moves 8 px or lifts, so a second finger landing first makes a pinch without picking anything; Ctrl+= and Ctrl+- step, Ctrl+1 is 100%, and Ctrl+0 fits. Fit is the whole stage at home (at most 100%, following the section's size) and the art's bounds in any other composition, measured once and held while it plays or is edited. Entering or leaving a composition, or opening a project, fits. Handles, hit areas, outlines, and grid lines stay the same size on screen, and curves stay smooth. Session state: never saved or undone ([ADR 0005's addendum](../adr/0005-edit-state.md)). | Built (2026-12-19) | `zoom.rs` tests (`zooming_keeps_whats_under_the_pointer`, `a_new_fit_waits_for_the_stage`, `a_pan_belongs_to_the_button_that_started_it`, `a_pinch_keeps_whats_under_the_fingers`, `a_finger_presses_once_it_moves_or_lifts`); `entering_a_composition_frames_its_art_and_holds_it`, `picks_drags_and_handles_work_zoomed_in` (stage protocol); golden `zoomed_in`; headless session |
| EP-19 | **Fills and strokes in Properties:** a shape's paths (a dropdown picks one when there are several), each with a fill and a stroke: none, solid, linear, or radial. A stroke also has a width, cap, join, and miter limit. A gradient's stops are picked, coloured, moved between their neighbours, added (up to the 8 the renderer draws), and removed (down to 2), and its ends are numbers. Solid to gradient fades the colour out across the path; linear and radial keep each other's stops; gradient to solid takes the first stop's colour. Each change is one `SetNodeKind`. Not yet: dragging gradients on the stage, and flipbooks. | Built (2026-12-22) | `paint.rs` tests (`a_solid_becomes_a_gradient_across_its_path_and_back`, `a_stop_moves_only_between_its_neighbours`); headless session |
| EP-20 | **A press on the stage takes the focus,** so a field being edited commits, and plain keys are shortcuts again (V after editing a number is the Select tool, not a letter in the name). | Built (2026-12-18) | The UI smoke test (`picked` in `smoke.rs`) |
| EP-21 | **The view bar** at the stage's bottom right: the preview light as a toggle (DE-50; insensitive when the composition isn't lit), then zoom out, the zoom (a press goes to 100%), zoom in, and fit. Like the tool strip, it's part of the stage, not a panel; the View menu has the same commands. | Built (2026-12-19) | Headless session |
| EP-22 | **The tool options bar** at the stage's top left, under the breadcrumb, has what the current tool can do beside pressing on the stage, so nothing needs a modifier key (a pen has none, DE-9). Points has add, delete, corner, and smooth, each on only when it would do something, and says how many points are selected. A tool without options shows no bar, nor does an editor with no project open. The drawing tools (DE-2) have the fill and stroke new shapes get, each on or off with a solid colour, and the stroke's width, and all but Line have the drawing mode (DE-7), on a second row for Pen; Line has only the stroke, which can't be turned off there. Pen also has finish, close, and take back a point, and says how many the path has; turning its stroke off counts for closed paths only. Bucket (DE-6) has only the fill, which can't be turned off there. They last for the session, and one turned off keeps its colour. | Built (2026-12-22) | `the_points_bar_says_whats_next`, `drawing_tools_show_the_paint_they_use`, `tools_that_draw_areas_have_the_modes`, `the_stage_hears_of_the_paint_only_when_it_changes` (`tool_options.rs`); headless session |
| EP-23 | **Leaving a field:** Enter or Escape in a Properties field commits it, once, and gives the stage the focus, so plain keys are shortcuts again. The wheel over a number scrolls the panel; it changes the number only while the field has the focus. | Built (2026-12-22) | The UI smoke test's `fields` mode |
| EP-24 | **Delete** (or Backspace) on the stage or in the outliner deletes the selected nodes, with what's in them and their keys, as one undoable entry. Locked nodes stay (a lock inside a deleted group doesn't keep it), and the status line says so when nothing else was selected. It works with every tool, so a shape just drawn can go at once, except that with the Points tool it deletes the selected points and never the shape (DE-4), and while a path is being drawn, on the stage or in the outliner, it takes back its last point. Holding the key down never deletes nodes. | Built (2026-12-24) | `removing_nodes_takes_their_subtrees_once_and_undoes_exactly` (`edit.rs`), `delete_takes_points_with_the_points_tool_and_nodes_with_any_other` (`selection.rs`), `presses_repeat_until_the_key_goes_up` (`delete_key.rs`); headless session |
| EP-25 | **A right-click menu** on the stage and on outliner rows, for what's under the pointer: a right-click selects it first, unless it's already selected. The first set: enter an instance's composition, cut, copy, paste, duplicate, delete, bring forward and send back, group, and hide or lock; on empty stage, paste, select all, and fit. Each is also in the Edit or View menu or has a key, so the menu is only a shortcut, and each is off when it would do nothing. Library rows get one too. | Planned | |

## Authoring
Not applicable: this spec is the authoring surface.

## Review
- ~~Hiding the keys is an undoable edit, and it marks the project
  changed.~~ Settled (2026-12-15): editor prefs are view state the editor
  owns and the stage mirrors, saved with the project but outside the undo
  history ([ADR 0005's addendum](../adr/0005-edit-state.md)).

## Open questions
- Re-importing and replacing a file from Imports: what a changed SVG does
  to a composition that has since been edited.
- ~~Whether materials get a swatch view (assign by dragging) in the
  Library, or only the list and Properties.~~ The list and Properties for
  now (2026-12-13). Swatches and drag-to-assign wait for the material brush
  (DE-31), which paints regions rather than whole nodes.

## Links
- [ADR 0001](../adr/0001-gui-framework.md) (GTK 4 and Relm4), and
  [ADR 0005](../adr/0005-edit-state.md) (selection lives in the editor).
- Roadmap: "SVG import and the look editor".
