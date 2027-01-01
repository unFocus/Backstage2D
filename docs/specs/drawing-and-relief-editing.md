# Spec: drawing and relief editing

**Status:** Proposed (2026-12-04; the drawing model decided 2026-12-18).
Built so far: SVG import (DE-1), the material palette (DE-30), scene
lighting in Properties (DE-42), relief layers edited in Properties
(DE-23, as numbers), the light tool (DE-40), and the preview light and views (DE-50, DE-51). The editor can import, select, move, scale, and
rotate art, draw rectangles, ellipses, lines, and paths (DE-2), carve lines into a shape as grooves (DE-21), cut shapes out of others and combine them (DE-3), fill paths with a colour (DE-6), give whole nodes a
material, and add and tune a shape's relief
layers from its paths, but can't draw freehand, sculpt relief on the stage,
or paint materials onto regions. This is the core of the idea, and the
drawing model (below) decides most of the rest.

What the art can do when lit is [Materials and lighting](materials-and-lighting.md).

## Intent
**Draw flat, then sculpt depth, then paint how light responds.** That
should feel direct: draw a shape, bend an edge by dragging it (with Bézier
handles there for precision), and join or cut shapes when you mean to. It
should work well with a **pen**, with touch to
move the canvas.

**Everything that shapes light is drawn as vectors too:** relief, material
regions, glowing areas, glass, and (to decide) shapes that filter or shape a
light. They aren't painted pixels. They're simple drawn layers over the art,
as ADR 0010's "channel layers" put it, and they move and deform with the
art they belong to.

**You always see the result lit** while you work: a light follows the pen as
it hovers, so you can sculpt against a raking light. One key switches to
the height, normals, or materials view.

## The drawing model
**Decided (2026-12-18): shapes stay separate, and are combined on request,**
as in Figma or Illustrator, with Flash's edge bending. Overlapping shapes
never change each other. Union, subtract, intersect, and a shape builder
combine them when the author asks (revised 2026-12-25: a drawing mode is one
way to ask, DE-7). Storage is paths in groups, as it already was. This replaces the planar editing chosen on 2026-12-10
([ADR 0011](../adr/0011-art-with-relief.md#separate-shapes-combined-on-request-2026-12-18)
says why).

The comparison below is from before that decision, kept for the reasoning.
It weighs two ways to build **merging on overlap**, so its "paths with
booleans" combines shapes whenever a stroke ends. What was chosen keeps that
model's storage, but combines only on request.

ADR 0011 had left it open: a **planar map** or **paths with boolean
operations**. Both can give Flash's feel. They differ in storage, in how
relief and materials attach, and in how drawings animate.

### The two models
**Planar map** (Flash's model, from SmartSketch). A drawing on a layer is a
graph: **edges** (curves) that meet at points, dividing the plane into
**faces**. Each edge knows the fill on its left and right. Drawing adds edges
and splits faces. Painting a face changes one fill. Bending an edge changes
both of the faces it bounds, so they can't come apart.

**Paths with booleans** (Illustrator, Figma's shape builder, roughly
today's `Shape`). Each region is its own closed path. Drawing over others
runs union or difference when the stroke ends, and the result is again a
list of paths. Neighbouring regions each store their own copy of the edge
they share.

### How each affects what we want
| Concern | Planar map | Paths with booleans |
|---|---|---|
| **Merge, cut, bend an edge** | Native: what the model is for | Simulated: booleans when a stroke ends; bending a shared edge has to change two paths in step |
| **Selecting and painting a region** | Click a face | Click a path; regions inside one path need a boolean first |
| **Relief per region** | A face is a natural place for a profile (dome, swell, bevel) measured from its own edges | A profile per path, as `ReliefLayer`s are today |
| **Folds and creases** | An **edge** can carry a crease: a fold where two faces meet, or a line drawn inside one | Separate line layers (`ReliefLayer::Line`) |
| **Materials per region** | Per face, which is ML-21 directly | Per path (built); per region means splitting paths |
| **Seams between neighbours** | None: one edge, both sides | Antialiased hairline gaps where two paths share an edge (Flash had these with "conflation" and solved them by sharing edges) |
| **Animating one drawing (blend shapes, moving points)** | Hard if the topology changes: faces split and merge as you draw. Fine when it doesn't (moving points, bones) | Points of a fixed path move cleanly (Rive's model) |
| **Tweening between two drawings** | Flash's shape tween guessed which edge became which; hints were the fix | The same problem, path by path |
| **SVG import** | Overlapping SVG paths have to be flattened into a map (and stacking order lost or kept as separate maps) | Direct |
| **Storage** | A graph in RON: edges, points, faces. Less readable as a diff | Today's paths; RON diffs stay readable |
| **Hard parts to build** | Robust curve intersection and graph updates (numerical robustness is the classic trap) | Robust booleans on curves; the same trap, a little better trodden |

### A third option: both, by layer (not taken)
Flash had both models in one drawing: **merge drawing** on a layer, and
**drawing objects**, self-contained shapes that don't merge with their
neighbours. Here that could be: a drawing is a stack of planar maps, each of
which merges internally, and the stack composites in order. Imported SVG
becomes one map per path (or merged on request), and an arm drawn as its own
map can animate without its torso's topology changing.

## Acceptance: the brick breaker, made in the editor
The guide for the editor work (2026-12-10): everything the brick breaker
has, written in Rust today (`games/brick_breaker/src/project.rs` and its
`backdrop` and `bricks` modules), can be made in the editor, so
`samples/brick_breaker.bs2d` could be authored rather than generated.

| In the game today | What the editor needs | Requirements |
|---|---|---|
| Brick bodies, paddle, walls: paths with relief | Select a path; edit its relief layers and material | DE-1, DE-20, DE-30, DE-31 |
| The material palette: frosted and reeded glass, stone, bronze, tech inlay | The Library's Materials section and Properties | DE-30 |
| A carved S-scroll, the ogham inscription ("SOLAS"), a triskele | Draw or import lines; turn a line into a groove; text or import for the ogham | DE-1, DE-2, DE-21 |
| Hammered bronze (dents placed by a seed), reeded glass | Surface layers | DE-28 |
| The knotwork backdrop: one tile instanced in a grid, turned 45° | A repeat feature (ADR 0013); editing the tile updates every copy | DE-70 |
| Fibres on strands picked by a seed, two tint groups, a surge that flares them | Seeded features, tints, an emission clip on the timeline | DE-60, DE-70 |
| Break clips: shards cut by a seed, a flash, a fall | Shatter and scatter features, the timeline, expand | DE-70, DE-71 |
| A light per ball and per tech brick; each level's lighting | The light tool; scene lighting in Properties | DE-40, DE-42 |
| Level layouts (character grids) | A level or tile painter (M9's, brought forward) | EP-44 |
| Colours chosen per part | Fills and strokes in Properties | EP-19 |
| Clips (breaks, the ball's squash), scenes and transitions, actions, clocks, synths and songs, text | Keys on the timeline, and an editor for each kind of data (the roadmap's steps) | — |

**Checked 2026-12-25** (the table's first row, and the third's scroll): the
paddle and the stone brick are remade from SVGs with the editor's tools
(`samples/remade.bs2d`, the `remade_sample` golden), and match the game's
under the same lighting. The brick's scroll is a stroked line carved into the
body (DE-21).

## Requirements
**Proposed** until reviewed, except where the status says otherwise.
"Verified by" says what covers each, or what kind of test would.

### Drawing
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| DE-1 | SVG import: paths, fills, strokes, gradients, and groups become a drawing (the roadmap's first step, so real art can be tested before drawing tools exist). See "SVG import" below. | Built (2026-12-11) | Unit tests on fixtures (`crates/backstage_svg/tests/import.rs`); each fixture compared with resvg's rendering, and a golden of an artist-style file (`render.rs`, `tests/golden/brick.png`); the import smoke mode |
| DE-2 | **Drawing tools:** rectangle, ellipse, line, and pen. Each makes its own shape, with the current fill and stroke. Rectangle (R), Ellipse (O), and Line (N) draw across a drag, shown live: Shift makes a square, a circle, or a line at a multiple of 45°, and Alt draws from the middle. Both ends land on the grid when it's on. Releasing adds one shape on top of the edited composition, its origin at its middle, named "Rectangle", "Rectangle 2", …, in one undoable entry, and selects it; the tool stays. A click draws nothing, and Escape cancels. The current fill and stroke are solid colours or none, in the tool's options bar (EP-22). A line has only a stroke, and always the current one; a rectangle or ellipse that would have no paint gets a thin black stroke. The release decides: Shift or Alt pressed since the last move counts. **The Pen** (P) draws a path point by point: a click places a corner, and a press and drag a smooth point, pulling both its handles (Alt: only the next edge's). Shift keeps the point, or the handle, at a multiple of 45°, and points land on the grid when it's on. A line shows the next edge. Pressing the first point, or where the grid would put a point on it, closes the path (a drag bends the closing edge), and clicking the last takes its next handle away. Enter finishes it open. So does Escape, since undo couldn't bring back a path thrown away; during a press, Escape takes back only that press. Backspace and undo take back the last point, and redo waits. Another tool or composition finishes the path; edits in panels, zooming, and playing leave it. It's one "Path" in one undoable entry, about the middle of its curves, and until then it isn't in the document: a save leaves it out, and a stage crash loses it. New, Open, Close, and Quit finish it before asking about unsaved changes. An open path has only the current stroke, as a line does; a closed one has the current fill and stroke. | Built (2026-12-23) | `a_figure_spans_the_drag_whichever_way_it_goes`, `a_drawn_shape_is_one_node_around_its_own_middle`, `a_square_is_square_under_any_root`, `nothing_drawn_is_invisible` (`edit.rs`); `each_drawing_tool_draws_one_shape_and_selects_it`, `drawing_previews_live_and_escape_puts_it_back`, `a_drawing_ends_as_the_release_has_it`, `an_edit_committed_while_drawing_cancels_it`, `drawing_snaps_and_works_zoomed_in_inside_a_composition` (stage protocol); `a_pen_path_is_one_node_around_its_curves`, `no_pen_path_is_invisible` (`edit.rs`); `pen.rs` tests in the stage and the editor; `the_pen_draws_one_path_closed_or_open`, `a_pen_press_can_be_cancelled_and_points_taken_back`, `a_path_outlasts_edits_and_zooms_and_is_finished_by_leaving`, `a_path_stays_where_it_was_clicked_when_the_root_moves` (stage protocol); headless session |
| DE-3 | **Combine shapes on request,** each one undoable entry in the Edit menu. **Cut Out** (Shift+Delete) deletes the selected shapes and leaves a hole their shape in every filled shape under them in the same group; locked and hidden shapes, and those in other groups, aren't cut. **Union**, **Subtract**, and **Intersect** work on the selected shapes, whatever groups they're in: the lowest stays, and the others go. A shape that stays keeps its fill, stroke, material, place, and animation, and is cut or joined as everything looks at the playhead; relief made from its outline, grooves along it included, follows the new one (a new hole is grooved when every contour was), and other relief stays. A shape covers what its fills do, or with no fill, what its closed outlines enclose; strokes' widths don't count. Union grows the lowest fill, and the shape's other paths stay over it. Lines aren't cut: one in a filled path, or the stroke of a filled outline left open, moves to a path of its own over the fill. Shapes whose edges touch join without a seam. Moving a shape over another never changes either. Refused, with the reason in the status line, when a selected shape is locked, hidden, or has nodes inside, no fill would be left, one of several cutters isn't over anything it can cut, a joined shape would lose its animation, or the curves can't be worked out. | Built (2026-12-25) | `a_cut_out_leaves_its_hole_in_all_thats_under_it_in_its_group`, `the_lowest_shape_stays_whatever_order_they_were_selected_in`, `what_would_be_lost_is_refused`, `a_shape_that_cuts_nothing_isnt_thrown_away`, `a_groove_along_the_outline_follows_it` (`combine.rs`), `areas_add_up`, `size_doesnt_matter`, `shapes_that_touch_join_at_any_angle` (`region.rs`); golden `lit_holes`; headless session |
| DE-4 | **Edit points and bend edges:** drag an edge to bend it or a point to move it, with curve handles for precision; add and delete points, and switch one between corner and smooth. Relief layers made from the outline follow it. Works the same on imported art. The tool strip's **Points** tool (A) picks a shape even inside a group, and shows its outline, its points (a square is a corner, a disc is smooth), and the selected points' handles. Shift-click selects several points, which move together and land on the grid when it's on; the arrow keys nudge them. A click on an edge selects its two ends. Alt-click adds a point on an edge, or switches a point between corner and smooth; Alt while dragging a handle moves it without the other. The tool's options bar does the same without a modifier. Delete removes the selected points: a contour left with too few goes, but never the shape's last, and never the node. Each is one undoable entry, and Escape cancels a drag. A point is smooth when its handles line up (nothing is stored). Points aren't animated: an edit changes the drawing at every time. | Built (2026-12-22) | `outline.rs` tests and proptest (`a_split_keeps_the_curve_and_deleting_the_point_undoes_it`, `random_edits_keep_a_path_sound`); `points.rs` tests; `dragging_a_point_moves_it_as_one_undoable_edit`, `dragging_an_edge_bends_it_live_and_escape_puts_it_back`, `alt_adds_and_switches_points_and_the_buttons_act_on_them`, `the_points_tool_reaches_into_groups_and_leaves_locked_shapes` (stage protocol); golden `point_marks`; headless session |
| DE-5 | A **shape builder:** drag across the regions that overlapping shapes make, to join them or remove them. | Planned (0.3.0) | Core tests; headless UI session |
| DE-6 | Paint a path's fill (solid or gradient) with a bucket. The **Bucket** tool (K) gives the path clicked the current fill, in one undoable entry, and leaves its stroke, material, and relief, and the selection, as they are. It paints one path of a shape, the topmost there, inside groups too. The inside of a closed path counts even if it has only a stroke; an open one without a fill, or a closed one that encloses nothing, is a line, and lets the click through to what's beneath, as paths with no paint and locked nodes do. In a path of several contours, each counts by itself. Text, instances, and flipbooks stop it, since they hold no path of this composition to fill. The path's shape is marked under the pointer, with a crosshair. The options bar has only the fill, which can't be turned off there. | Partial: solid colours only (2026-12-24) | `a_bucket_fills_one_path_and_undoes_exactly` (`edit.rs`); `a_bucket_finds_the_topmost_path_it_can_fill`, `a_bucket_ignores_paths_with_no_paint`, `a_bucket_lets_open_contours_beside_closed_ones_through`, `a_bucket_lets_closed_paths_that_enclose_nothing_through` (renderer), `a_bucket_reaches_into_groups_and_stops_at_instances` (stage); `the_bucket_fills_the_path_clicked` (stage protocol); headless session |
| DE-7 | **Drawing modes** in the options bar of Rectangle, Ellipse, and Pen, for what a shape does to those it's drawn over. **Merge** (the default) joins the topmost shape with the same fill and material, shown as it is (no opacity, tint, or blend, on it or a group it's in), and cuts what it covers out of the others, unless the fill is see-through. Others that match are joined too, unless either has relief or animation, or that would lose children, another stroke, or a name that isn't the drawing tools' own, or could cover something between them. Neither Merge nor Add joins a shape where something over it could hide what was drawn (text and bitmaps over it always count). One hidden whole stays as it is. **Add** joins the topmost shape it's over, whatever that looks like. **Cut** only leaves a hole, and shows just its edge while drawn; it's refused where nothing would be left of a shape, or nothing is there to cut. **Separate** touches nothing. A shape joined keeps its look, and is selected; Cut leaves the selection alone. Only when a shape is drawn, never when one is moved, and only to unlocked, visible shapes with a fill directly in the edited composition, or, with one shape inside a group selected, only to that. Edges that touch don't count as overlapping. Lines and open paths never join or cut, and shapes without a fill only cut. With nothing to join, or if the curves can't be worked out, Merge and Add draw a shape of its own. Each is one undoable entry, and the status line says what it did. Dropped on 2026-12-18, when shapes were never to merge by themselves; back since 2026-12-25 ([ADR 0011](../adr/0011-art-with-relief.md#cutting-out-and-drawing-modes-2026-12-25)). | Built (2026-12-25) | `a_merge_joins_the_same_look_and_cuts_the_rest`, `a_merge_bridges_shapes_that_have_nothing_to_lose`, `material_and_opacity_are_part_of_the_look`, `a_shape_isnt_joined_where_it_would_be_hidden`, `a_see_through_shape_cuts_nothing_in_a_merge`, `only_shapes_near_it_are_worked_out`, `adding_joins_the_topmost_and_takes_its_look`, `a_cut_leaves_only_its_hole`, `separate_shapes_lines_and_outlines_touch_nothing`, `locks_and_groups_keep_shapes_out_of_reach`, `curves_that_dont_work_out_are_drawn_separately` (`draw_into.rs`); `long_work_keeps_the_heart_beating` (stage); `a_drawing_mode_says_what_a_shape_does_to_those_its_over` (stage protocol); headless session |
| DE-8 | Every drawing action is one command with an exact inverse, committed by the stage as a gesture (ADRs 0004 and 0006), and it replays the same. | Proposed | Round-trip proptests, as every command has |
| DE-9 | Pen and touch (both on-screen pens and off-screen tablets): the pen draws; two fingers pan, zoom, and rotate the canvas, and canvas rotation has a non-touch keyboard or pointer/pen-button binding alongside pan and zoom (EP-18) so off-screen tablets and mice can use it too. Every modifier has an on-screen or pen-button equivalent. | Partial: two fingers pan and zoom on a touchscreen, and one finger is the pointer (EP-18); no rotation, pen buttons, or on-screen modifiers yet | `zoom.rs` tests; on real hardware (on-screen and off-screen) |
| DE-10 | A **brush** draws strokes whose width follows the pen's pressure, with a live hover cursor/size preview (essential on off-screen tablets where the nib isn't on the screen). Needs stylus input (pressure, hover, barrel buttons, eraser end) in the stage protocol. | Planned (0.3.0) | Core tests; on real hardware (on-screen and off-screen) |
| DE-11 | **Live combining:** the shapes in a union, subtraction, or intersection stay editable, so a hole can be moved after it's cut. Changes the file format. | Proposed | Core tests; golden |

### Sculpting relief
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| DE-20 | Pick a region and pull it up or push it down. The drag (or pressure) sets the height, and a **profile** sets its shape: dome, soft swell, bevel. | Planned (0.3.0) | Core tests; golden |
| DE-21 | Draw a line as a **fold** or a **crease** (raised or grooved), and turn an existing edge into one. Edit → **Carve Lines into Shape** takes the selected lines (shapes with strokes and no fills) and the one filled shape selected with them: the lines' paths go on top of the body's, where they were on the stage, their nodes go, and each contour becomes a relief line, in one undoable entry. Properties' "Groove from path N" (EP-15) does the same for a stroked path already in the shape. A groove starts as wide as its stroke and 1.5 times as deep; a positive amount makes a ridge. It follows its path's points (DE-4). Lines that are locked, hidden, or animated, have nodes inside, or have an opacity, colour, or blend of their own are refused, and the status line says why. | Partial: lines become grooves and ridges. No tool draws one directly, and a filled shape's edge can't become a crease by itself | `a_line_is_carved_where_it_was_through_its_groups`, `what_carving_would_lose_is_refused` (`carve.rs`), `grooves_follow_their_contours` (`outline.rs`); golden `remade_sample`; headless session |
| DE-22 | Brushes that raise, lower, smooth, and pinch, for detail the profiles can't give. On vector art they stay vector (DE-22a); on bitmap art they paint the raster (DE-80). | Planned (0.3.0) | Golden |
| DE-23 | Relief layers stack: a strap over a torso keeps the torso's form under it. | Partial: layers stack in the renderer (`ReliefLayer::Over`) and are edited numerically in Properties (EP-15); no sculpting yet | Core tests |
| DE-24 | A region with no authored relief is flat; a **derived base** (from distance to the edge) can be turned on per drawing, and authored relief overrides it without being lost when the art changes. | Proposed | Core tests |
| DE-25 | Relief belongs to the drawing: each keyframe drawing has its own, and it moves and deforms with the art. | Proposed | Core tests |
| DE-26 | Editing relief re-bakes only what changed, fast enough to follow the pen (target to set: under a frame for a region's change). | Planned (0.3.0) | Benchmark |
| DE-27 | Import a normal map (with a per-file flip for maps whose green means down), and paint normals directly for fine detail. | Planned (0.4.0) | Golden |
| DE-28 | **Surface layers:** a procedural pattern over a region (ripple, pits, hammered, reeded, wavy, noise) with scale, strength, direction, and seed, adding to the relief. Textured glass bends what's behind it, and gloss puts highlights on it. | Planned (0.3.0) | Core tests; golden |
| DE-29 | **Shading to normals:** draw a region's shading as lit from two or four directions, as vector regions and gradients; the bake computes its normals (Sprite Lamp's idea, without bitmaps). | Planned (0.3.0) | Core tests; golden |
| DE-22a | Brush strokes are stored as an operation stack (path, pressure, operation) replayed at bake, so each stays editable and the result is resolution-independent. | Planned (0.3.0) | Core tests |
| DE-80 | Bitmap drawings have raster channel layers at their own resolution: height painted pixel by pixel (pixel mode), and normal, height, gloss, and occlusion maps imported from tools such as Sprite Lamp and SpriteIlluminator. | Planned (0.4.0) | Core tests; golden |
| DE-81 | Relief exports as PNG maps (height, normals), for other tools and engines. | Planned (0.4.0) | Core tests |

### Painting materials
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| DE-30 | The **palette** (the Library's Materials section, edited in Properties, per the editor-panels spec) lists the project's materials, edits them (gloss, emission, glass, and later kinds), and adds new ones. | Built (2026-12-13) | Pure model tests (`library.rs`, `properties.rs`) |
| DE-31 | A **material brush or bucket** assigns a material to a region. | Proposed | Core tests |
| DE-32 | Emissive and glass areas can be drawn as their own shapes over the art, not only by painting regions of it: a glowing strand across a cloth, a lit window in a wall. | Proposed | Core tests; golden |

### Lights and light shaping
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| DE-40 | Place a light with a tool. The stage shows lights while editing (a marker, its radius, its height) and they can be picked, though they draw nothing in a published game. The tool strip's Light tool (L) places one on top of the edited composition where it's pressed, dragging to set its radius (else a quarter of the stage's shorter side; an eighth of it up, white, intensity 1), named "Light", "Light 2", …, in one undoable entry, then selects it; the tool stays until V. Each light shows as a small sun in its colour; one selected, hovered, or being placed shows its radius as a ring and its height as a dashed ring inside. Markers pick over the art, and a marquee takes a light by its centre. A light alone gets a box but no handles: it's dragged to move, and Properties edits its colour, intensity, radius, and height. | Built (2026-12-17) | `the_light_tool_places_a_light_and_selects_it` (stage protocol); `a_light_is_picked_by_its_marker_over_the_art` and the other light tests in `crates/backstage_stage/src/pick.rs`; `a_placed_light_goes_on_top_of_the_root_where_it_was_put`; golden `light_markers`; `a_light_field_changes_only_itself_and_only_when_it_shows_a_change`; headless session |
| DE-41 | **Shapes that filter or shape a light,** drawn as vectors: to define (see open questions). | Proposed | — |
| DE-42 | Edit the project's lighting (ambient, exposure, bloom) in the Properties panel's document view, or the edited scene's own. | Built (2026-12-13) | Pure model tests (`properties.rs`) |

### Views while editing
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| DE-50 | A **preview light** follows the pen while it hovers, in addition to the scene's lights, so relief can be sculpted against a raking light. View → Preview Light (Ctrl+Shift+L), or the light button in the stage's view bar, turns it on or off: white, an eighth of the stage's shorter side up (low enough to rake), dimming to half at half the stage's diagonal. When the pointer leaves the stage it goes, or, in a composition with no lights of its own (one opened without its scene), rests toward the view's upper left. It never reaches the player. | Built (2026-12-15) | Golden (`preview_light` in `crates/backstage_render/tests/golden.rs`); `the_preview_light_follows_the_pointer_and_the_view_switches` (stage protocol); headless session |
| DE-51 | Views: lit (default for a lit project), unlit art, height, normals, materials. One key switches between them: View → Next View (Ctrl+L) steps Lit, Unlit, Height, Normals, Materials, and round again, and the status line names the view. Height is grey (white at 32 stage units up); normals are a normal map's colours (flat is lavender, y down); materials show emission red, gloss green, and glass blue over the art in grey. Channel views skip glow and the tone map. An unlit composition shows its art in every view. Like the grid, the view and the preview light are editor prefs (ADR 0005's addendum), saved beside the project. | Built (2026-12-15) | Goldens (`height_view`, `normals_view`, `materials_view`, `the_unlit_view_draws_as_without_lighting`); `view_keys_say_what_they_changed_and_when_nothing_shows`; headless session |
| DE-52 | Side by side: the lit result next to the view being edited. | Proposed | Look at it |

### Animation
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| DE-60 | A drawing can be keyed as a new drawing at a key, with its relief and materials, and played stepped or held (on twos). | Planned (0.5.0) | Core tests |
| DE-61 | **Deformers** change a drawing without changing its structure: moving points, blend shapes, bones. They blend in state machines (ADR 0011's table). | Planned (0.5.0) | Core tests |
| DE-62 | A tool that builds blend shapes between two drawings, with Flash-style hints where it guesses wrong. | Proposed | Core tests |

### Generated art (features)
| ID | Requirement | Status | Verified by |
|---|---|---|---|
| DE-70 | **Features** ([ADR 0013](../adr/0013-authoring-and-runtime-graphs.md)): generators stored as data (repeat in a grid, scatter, shatter, surface patterns), pure functions of their parameters and seed, shown live in the editor and expanded by the runtime. Game code calls the same generators. | Planned (0.3.0) | Core tests (the same output every time; a golden per feature) |
| DE-71 | **Expand** bakes a feature into ordinary nodes for hand-editing, as one command with an exact inverse. | Planned (0.3.0) | Core tests |

## SVG import
File → Import… (Ctrl+R) reads an SVG or SVGZ file. As Flash's Import to
Stage did, it adds a composition named after the file to the Library and
places one instance of it on top of the edited composition, at the file's
own coordinates, selected. It's one entry, so one undo removes it all. The
file is kept in the project as a source asset (`sources/<name>.svg`, listed in
the Imports panel as a source; the composition is the Library's), so it can be imported again later;
publishing leaves it out.
- **Kept:** groups (as group nodes, with their transforms, opacity, and the
  blend modes the engine has); paths, each its own shape node named after
  its SVG `id`; solid, linear, and radial paints with fill and stroke
  opacity; nonzero and even-odd fills; stroke width, caps, joins, and miter
  limits; CSS, `use`, units, and the viewBox (resolved by usvg).
- **Approximated, with a warning:** radial gradients stretched into
  ellipses are drawn as circles of the same area; focal points are ignored.
- **Dropped, with a warning:** text (it needs fonts), images, filters, clip
  paths, masks, patterns, dashes (drawn solid), reflected or repeated
  gradients (drawn padded), other blend modes, and strokes painted under
  their fills (drawn over).
- **Group opacity** is applied to each item in the group, not to the group
  as one layer, so overlapping items inside a faded group show through
  each other where a browser wouldn't.
- **Refused:** a file where an arc, circle, or rounded corner has a radius over
  10^12, in whatever units, or once enlarged to reach its end
  (`radii_too_large_to_draw_are_refused`); a path with over 100 commands in a
  row that draw nothing, closes or arcs too short to turn
  (`a_path_closed_over_and_over_is_refused`); and an SVGZ file that unpacks to
  over 64 MiB (`a_zipped_file_cant_fill_the_memory`). A radius in `em`, `ex`,
  or `%` counts at the largest font size or viewport the file could make.

## Authoring today
Rectangles, ellipses, and lines are drawn on the stage (DE-2), and the Points
tool reshapes what's there (DE-4), and the pen draws new ones (DE-2). Other art comes from:
- Rust: `sample.rs`, the brick breaker's `project.rs`, and the
  experiment's hand-written coordinates (which gave stiff art: the reason
  SVG import is first).
- RON, by hand.
- SVG files from other tools, through File → Import… (above).

## Review
- ~~Is SVG import still first?~~ Done first (2026-12-11). Its result fits
  the drawing model as decided: paths in groups, one shape node per path.
- ~~Relief as vector layers vs. raster height.~~ Decided 2026-12-10: vector
  for vector art, brushes included (DE-22a); raster for bitmap art (DE-80).

## Open questions
- ~~Planar, paths, or both by layer?~~ Decided 2026-12-18: separate paths,
  combined on request (the drawing model above).
- **Touching shapes:** two that share an edge each keep a copy, so they can
  show a hairline seam, and moving the border means moving both. Overlapping
  them avoids it. Is a tool that moves matching edges together worth adding?
- **What does "light filters as vectors" mean?** Any of these, possibly
  more than one:
  1. **Channel layers drawn as shapes:** vector shapes that set emission,
     material, or relief over the art without being part of its colour
     (DE-32). Close to ADR 0010's "a simple drawn layer".
  2. **Gels and cookies:** shapes attached to a light that colour it or cut
     its shape, like a theatre gel or a gobo, so light through a window
     falls in the window's shape.
  3. **Filters on what's behind:** glass's colour filtering, but drawn as a
     free shape rather than a material on art.
- **Do channel layers share the art's regions,** or are they separate
  drawings over it? Shared: a material always lines up with its region.
  Separate: a glowing strand can cross the cloth's regions freely.
  Separate layers that can snap to the art's edges would give both.
- **Pen input:** GTK 4 reports stylus pressure, tilt, hover proximity,
  barrel buttons, and tool type (pen vs. eraser) over the OS tablet APIs
  (Wayland `zwp_tablet_v2`, macOS Cocoa, Windows Ink), covering both
  on-screen pens and off-screen tablets (Wacom, etc.). The stage gets
  pointer position and modifiers only, so stylus data needs a protocol
  change, plus a diagnostic input-log mode (like the player's `--input-log`)
  so remote testers with off-screen tablets across Linux, macOS, and Windows
  (where Windows Ink must be enabled in the tablet driver) can report driver
  quirks. On-tablet ExpressKeys/rings (`GtkPadController`) stay out of scope
  for now: OS/driver key mappings already reach the editor's shortcuts.

## Links
- [ADR 0011](../adr/0011-art-with-relief.md): drawings, relief, materials,
  and animation (its "Editing direction", its editing decisions of
  2026-12-10 and 2026-12-18, and open questions)
- [ADR 0013](../adr/0013-authoring-and-runtime-graphs.md): the authoring
  graph and the runtime graph, features, drawing tools and storage
- [ADR 0010](../adr/0010-render-policies.md): channel layers
- [ADR 0006](../adr/0006-on-stage-editing.md): stage gestures commit commands
- Roadmap: "The brick breaker, made in the editor" (done), 0.3.0, 0.4.0
