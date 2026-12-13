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
| EP-2 | The timeline's **key area can be hidden** (Keys in its bar), which leaves just the outliner, for scenes you don't animate. The choice is saved with the project (`EditorPrefs::hide_keys`). | Built | `timeline.rs` tests; headless session |
| EP-3 | The **Library lists production items** in sections: compositions (scenes marked), bitmaps, fonts, and sounds, with materials to come. Each row says where its item came from ("from paddle.svg") or what it is ("Synth", "2 animations"). Double-clicking a composition edits it. | Built (materials: planned, with the look editor) | `library.rs` tests |
| EP-4 | **Imports lists files**, one row per asset file: its path, its kind and size, whether published games carry it ("ships") or only the editor keeps it ("source"), and what uses it ("Brick (composition)", "Zap (sound)", "unused"). | Built | `imports.rs` tests |
| EP-5 | **Importing makes both:** a file in Imports, and an item in the Library made from it. File → Import… (Ctrl+R) does this for SVGs today. | Partial: SVG only | `import.rs` tests |
| EP-6 | **Properties inspects the selection:** a node's fields, or the document's settings when nothing is selected. A node's material shows in Properties once one is chosen for it, with the material's own fields. Editing them changes the shared material, and Properties says so. | Partial: nodes and the document; materials planned | `properties.rs` tests |

## Authoring
Not applicable: this spec is the authoring surface.

## Review
- **Hiding the keys is an undoable edit, and it marks the project
  changed.** It's stored in `EditorPrefs` like the time grid's snap, which
  also goes through `SetEditorPrefs`. Should view-only choices like these
  move out of the document's history (saved, but not undoable)?
- **With the keys hidden, the outliner fills the panel's width,** so its
  flag buttons sit far from the names. Keep the column's width instead?

## Open questions
- Re-importing and replacing a file from Imports: what a changed SVG does
  to a composition that has since been edited.
- Whether materials get a swatch view (assign by dragging) in the Library,
  or only the list and Properties.

## Links
- [ADR 0001](../adr/0001-gui-framework.md) (GTK 4 and Relm4), and
  [ADR 0005](../adr/0005-edit-state.md) (selection lives in the editor).
- Roadmap: "SVG import and the look editor".
