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
- **Stage:** what it looks like. You edit here directly.

The line that matters most runs between **imported** and
**production-ready**. Imports holds files: an SVG, a PNG, a WAV, a font
file. The Library holds what you made from them: a composition, a bitmap,
a sound, a font, a material. You place and assign Library items, never
files.

## Requirements

| ID | Requirement | Status | Verifies |
|---|---|---|---|
| EP-1 | The **timeline holds the outliner.** Its left column is the edited composition's node tree: select, expand and collapse, rename (F2 or a double-click), hide, lock, outline, and double-click an instance to edit its composition. Each row's keys sit beside it, scrolling with it. There is no separate Layers panel. | Built | `timeline.rs` and `layers.rs` unit tests; headless session |
| EP-2 | The timeline's **key area can be hidden** (Keys in its bar), which leaves just the outliner at its column's width, for scenes you don't animate. The choice is saved with the project (`EditorPrefs::hide_keys`, written only when set). | Built | `timeline.rs` and `io.rs` tests; headless session |
| EP-3 | The **Library lists production items** in sections: compositions (scenes marked), materials, bitmaps, fonts, and sounds. Each row says where its item came from ("from paddle.svg") or what it is ("Synth", "2 animations", "Glass · 2 uses"). Double-clicking a composition edits it. Clicking a material shows it in Properties; + adds a material, and Delete removes one that nothing uses (otherwise the status line says what uses it). | Built | `library.rs` tests; headless session |
| EP-4 | **Imports lists files**, one row per asset file: its path, its kind and size, whether published games carry it ("ships") or only the editor keeps it ("source"), and what uses it ("Brick (composition)", "Zap (sound)", "unused"). | Built | `imports.rs` tests |
| EP-5 | **Importing makes both:** a file in Imports, and an item in the Library made from it. File → Import… (Ctrl+R) does this for SVGs today. | Partial: SVG only | `import.rs` tests |
| EP-6 | **Properties inspects the selection:** a node's fields, or the document's settings (and lighting, DE-42) when nothing is selected, or a material clicked in the Library until any pick (on the stage, even of empty space, in the outliner, Escape, or another Library row), or until another composition or document is opened. A shape's or text's material is picked from a dropdown (None, the palette, New material…; "mixed" shows blank) and shows with its own fields. Editing them changes the shared material, and Properties says how many paths and texts share it. | Built | `properties.rs` tests; headless session |

## Authoring
Not applicable: this spec is the authoring surface.

## Review
- **Hiding the keys is an undoable edit, and it marks the project
  changed.** It's stored in `EditorPrefs` like the time grid's snap, which
  also goes through `SetEditorPrefs`. Kept for now (one way to change the
  document); before the look editor's view toggles (DE-50, DE-51) arrive,
  view-only choices should leave the undo history (a roadmap loose end).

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
