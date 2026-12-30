# Editor panels (M3; roles in `docs/specs/editor-panels.md`)
- The timeline holds the outliner (`layers.rs`, a child component of
  `timeline.rs`); there's no Layers panel. The song editor (`song_editor.rs`)
  takes its place while a song is open. The Library lists production
  items (compositions, materials, bitmaps, fonts, sounds), and Imports
  (`imports.rs`) the files behind them. Put new UI in one of these roles
  before adding a panel.
- Each panel is a relm4 component in `backstage_tools` with a **pure model
  built from the project** (unit-tested without GTK) and a thin GTK part.
  The app rebuilds every model in `refresh_panels()` after each commit,
  selection change, or document swap.
- Panel edits go through pure helpers that return `Option<Entry>`, with
  `None` when nothing would change, so refreshing widgets never submits an
  edit (`properties::settings_edit`, `layers::flags_edit`, …). A field sends
  only its own value (`SettingsField`, `LightField`, …), never the whole thing
  as the panel shows it: the stage may still be committing an earlier edit.
- Panels work on the **edited composition** (the end of the breadcrumb,
  `App::edited()`), never on `project.home()` directly.
