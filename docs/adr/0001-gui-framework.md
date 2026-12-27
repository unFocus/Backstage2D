# ADR 0001: Editor GUI framework

**Status:** Accepted: GTK 4 + Relm4

## Context
The editor needs dockable panels, a dense custom timeline widget, tree and
list views, and property inspectors. It also needs a **stage viewport**.

[ADR 0002](0002-stage-process-isolation.md) moves the stage, including
on-stage editing overlays, into a separate engine process. The tools GUI
never draws stage geometry. At most it shows a stage image and forwards
input. **Sharing a wgpu device no longer counts as a benefit.** Target
platforms are listed in [platforms.md](../platforms.md): Wayland (KDE and
GNOME) first, then macOS and Windows 11. The criteria are now:

1. **Stability:** API churn, maturity, maintainer commitment.
2. **Flexibility:** custom widgets (the timeline is the hardest one), docking,
   theming.
3. **Streamed image performance:** can we update a texture every frame
   cheaply, and later import a GPU-shared texture (ADR 0002 option C)?
4. **Platforms:** native Wayland support that works well on both KWin and
   Mutter (fractional scaling, client-side decorations on GNOME), then macOS
   and Windows 11. X11 doesn't matter. Linking C/C++ is acceptable but costs
   something.

## Candidates

### egui (+ egui_dock)
- Stability: widely used, but releases often, with breaking but mostly
  mechanical changes. Pre-1.0.
- Flexibility: **excellent for custom widgets**. The timeline is just painter
  calls. `egui_dock` provides docking.
- Streamed image: `TextureHandle::set` each frame is easy. Zero-copy is
  possible through its wgpu backend.
- Downsides: tool-like look unless themed. Immediate mode redraws on
  interaction (cheap in practice).

### Slint
- Stability: **the best of the pure-Rust options**. 1.x since 2023, with a
  semver API promise and a funded company behind it.
- Flexibility: good standard widgets. Very custom widgets (the timeline) are
  harder: you build them from `Path`/`Rectangle` elements or draw them in Rust
  into an image. No docking out of the box.
- Streamed image: `Image::from_rgba8` per frame works. GPU texture import
  exists but is marked unstable.
- Other: `.slint` markup plus live preview. License is GPLv3,
  royalty-free (desktop), or commercial. Check that it fits.

### GPUI (Zed)
- ADR 0002 removed its main drawback (its own renderer).
- Stability: **the weakest**. Its API changes to suit Zed, the docs are thin,
  and there's no stability promise.
- Flexibility: very capable (Zed's own UIs are proof). No ready-made docking
  or timeline widgets, but the building blocks are good. Polished text.
- Streamed image: supports images, but it's unclear how fast per-frame
  updates are. Needs a spike.

### iced
- Stability: pre-1.0, with significant changes between releases.
- Flexibility: the `canvas` widget works for the timeline. `pane_grid` is
  only partial docking.
- Middle of the pack on every criterion.

### Qt 6 (cxx-qt) / GTK 4 (gtk-rs), native toolkits
- Stability: **the best overall**. Decades of maturity.
- Qt: excellent docking (`QDockWidget`) and custom painting, but brings in a
  large C++ build and LGPL obligations. GTK 4: great on Linux, weaker on
  macOS and Windows.
- Rust bindings add friction in both cases.

## Decision
**GTK 4 through gtk4-rs, with Relm4** to cut down GObject boilerplate.

- **Why GTK 4:**
  - Its API is the most stable of the candidates.
  - It's native on Wayland (GNOME and KDE).
  - It has built-in DMA-BUF import (`GdkDmabufTexture`, `GtkGraphicsOffload`),
    which is exactly what the stage section needs for zero-copy frames later.
- **Licensing:** GTK is LGPL-2.1+, which is fine with the normal dynamic
  linking. gtk4-rs and Relm4 are MIT (Relm4 is MIT/Apache-2.0). The user
  ruled out GPL-only options.
- **Why Relm4:** checked on 2026-09-24.
  - Relm4 0.11.0 (April 2026) targets gtk4-rs 0.11 and is actively
    maintained.
  - Its `view!` macro and components replace most hand-written widget code.
    Optional `libadwaita` and `libpanel` features give us a route to docking
    later.
  - vgtk (abandoned) and relm (GTK 3 only) were excluded.
- **Custom widgets:** the stage view and, later, the timeline are gtk4-rs
  subclasses (`#[glib::object_subclass]`). The `glib::Properties` and
  `CompositeTemplate` macros can reduce that code where it grows.
- **API level:** we build with gtk4-rs's `v4_14` feature. That limits us to
  GTK 4.14 APIs, so the binary runs on the system GTK (4.24 on the dev host)
  even when it's built against newer headers.
- **Light and dark:** without libadwaita, GTK goes dark only through
  `gtk-interface-color-scheme` (GTK 4.20+), `gtk-application-prefer-dark-theme`,
  or a dark theme name. KDE sets those for GTK apps, but GNOME only publishes
  `color-scheme` through the settings portal. So the editor reads the portal
  itself at startup, follows its `SettingChanged` signal, and sets the GTK
  setting (`appearance.rs`; added 2026-10-21). On macOS, `appearance.rs` reads
  `AppleInterfaceStyle` at startup; on Windows, `AppsUseLightTheme` (`0` =
  dark) under `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`.
  To avoid GTK 4.20+'s deprecation warning
  without raising the `v4_14` Cargo feature, `appearance.rs` looks up
  `gtk-interface-color-scheme` at runtime via GObject property introspection
  and falls back to `gtk-application-prefer-dark-theme` on older GTK builds.
  Panels drawn with cairo pick a light or dark palette from the widget's text
  colour (`timeline::palette_for`).
- **macOS editor enabled early (2026-12-07 addendum):** Originally deferred
  to "Later" in [platforms.md](../platforms.md) and [roadmap.md](../roadmap.md),
  the GTK 4 native macOS backend + Metal through wgpu + Core Audio through
  cpal required no architectural or wire-protocol changes (only POSIX process
  and runtime-dir helpers, `<Meta>`/`⌘` shortcuts on macOS, and `cfg(linux)`
  gating on `backstage_uidriver`). Keeping macOS enabled now avoids drift
  later. A hosted macOS build and the non-GPU tests run on pull requests
  that touch platform-sensitive code (`.github/workflows/macos.yml`; limited
  because hosted macOS minutes count 10× against the free allowance), and
  the full suite, GPU included, runs with `scripts/check.sh` on Mac hardware.
- **macOS native menu bar (2026-12-11 addendum):** On macOS, the editor
  populates the native system menu bar through `GtkApplication::set_menubar`
  with the standard Apple HIG submenus — **File**, **Edit** (Undo and
  Redo, then GTK's default `clipboard.*` and `selection.*` entries),
  **View** (`Snap to Grid`, plus macOS's automatic full-screen item),
  **Window** (`gtk-macos-special = "window-submenu"`), and **Help** (a
  stubbed `Backstage2D Help` entry plus macOS's native Help search bar),
  since setting a menubar replaces GTK's built-in `default-menu` — and
  hides the header bar's hamburger `MenuButton` (keeping Undo, Redo, the
  title, and stage controls in the header bar).
  Window-scoped actions (`win.*`) are registered directly on the
  `GtkApplicationWindow`'s `gio::ActionMap` rather than only via
  `insert_action_group`, so GTK's Quartz menubar muxer resolves them; Quit
  lives on `app.quit` so GTK's built-in Application menu **Quit** item
  routes through the unsaved-changes check and is not duplicated under
  **File**. `main.rs` sets `glib::set_application_name("Backstage2D")` for
  GTK's Application menu labels; the bold top-level menu bar title next to
  the Apple icon is left to `CFBundleName` in a packaged `.app` bundle
  (unbundled `cargo run` launches show the binary name).
- **Cross-platform menu parity & future KDE/Windows menu bar (2026-12-11
  note):** Keep menu items and actions in parity across platforms as far as
  each platform's conventions allow, including exposing shared **View**,
  **Edit**, and **Help** items in the Linux hamburger menu (and wiring
  standard `app.about`, `app.preferences`, and `app.help` actions plus
  focus-aware stage/text Edit actions across all builds). The Windows 11 port
  keeps the header bar's hamburger menu for now; when an in-window top menu bar
  is added later, explore making it an optional setting across all platforms
  with a toggle in Preferences (defaulting to menu bar on when Windows or KDE
  is detected, and off on macOS — which uses the OS menu bar — or GNOME),
  weighing `GtkApplication::set_menubar` + `set_show_menubar(true)` against
  how native the bar looks and feels on Windows and KDE.
  First step (2026-12-11): the hamburger now holds the same top-level
  menus as the macOS bar, built by the same `menubar(macos)` function —
  **File** (with Quit), **Edit**, **View**, and **Help**, without Window
  (a macOS convention). Edit's Undo and Redo are `win.undo` and `win.redo`
  on every platform: a focused text field's own undo when one has focus,
  else the document's — what the keyboard shortcuts already did, which
  stay with the window's key handler and show as menu labels only. (On
  macOS they had been GTK's `text.undo`/`text.redo`, which never reached
  the document.) A popover takes the focus, so the hamburger's always
  reaches the document, and it leaves out the focus-bound `clipboard.*`
  and `selection.*` items for the same reason. Its View adds **Full
  Screen** (`win.fullscreen`, F11), which macOS supplies itself.
- **Optional top menu bar & editor Preferences (2026-12-26 addendum):** Added
  editor-wide user preferences (`preferences.ron` under
  `backstage_protocol::dirs::config_dir()`) and a Preferences dialog
  (`File → Preferences…`, `app.preferences`, `Ctrl+,` / `⌘,`) with two
  independent layout toggles:
  1. **Show top menu bar** (default: on on Windows and KDE Plasma, detected
     via `XDG_CURRENT_DESKTOP` / `DESKTOP_SESSION`; off on macOS and GNOME /
     other Linux desktops). Uses a `gtk::PopoverMenuBar` (`_File`, `_Edit`,
     `_View`, `_Help` with Alt mnemonics and `F10` focus) directly below a
     plain title bar (omitting `set_titlebar` at startup on Windows/macOS so
     the OS draws its native title bar, and emptying the CSD `HeaderBar` of
     buttons on Linux Wayland so toggling is live). Using
     `gtk::PopoverMenuBar` directly rather than `GtkApplication::set_menubar`
     on non-macOS avoids GTK registering menu `"accel"` attributes as global
     accelerators that would steal shortcuts from focused text fields, while
     macOS keeps `GtkApplication::set_menubar` untouched.
  2. **Show hamburger menu button** (macOS only; applies when the top menu bar
     is off; default: off since the native OS menu bar already carries every
     menu). Lets macOS users show the header bar's hamburger menu alongside the
     native macOS menu bar. On Linux and Windows the option is hidden and the
     hamburger button is always shown whenever the top menu bar is off, so
     menus and Preferences stay reachable.
- **Windows 11 editor enabled (2026-12-12 addendum):** Built with MSVC against
  GTK 4.24 compiled from source via `gvsbuild` (`gtk4`, `librsvg`,
  `adwaita-icon-theme`, `pkgconf`), talking to `backstage_stage` over loopback
  TCP and unlinking mapped frame rings on resize via POSIX delete semantics.
  On Windows, GTK 4's Win32 backend runs system-DPI-aware with an integer
  `surface_scale` (`dpi / 96`: `1` at 100%/125%/150%, `2` at 200%/250%) and
  scales UI text smoothly via `gtk-xft-dpi = 1024 * dpi / surface_scale`, so
  `StageView` renders 1:1 physical pixels without compositor upscale blur
  while pointer coordinates match `surface_scale` directly.

### Alternatives not chosen
- **GPUI:** Apache-2.0, polished, and strong on macOS/Windows. But its API
  changes to suit Zed, its docs are thin, and much of Zed's higher-level UI
  (docking, workspace) is GPL.
- **egui / iced:** good for custom widgets, but pre-1.0 churn, and sharing
  wgpu no longer matters (ADR 0002).
- **Slint:** the most stable Rust-native API. Excluded when the choice was
  narrowed to GPUI vs GTK. Its licenses are GPLv3, a royalty-free license
  with attribution terms, or commercial.
- **Qt:** mature, but a heavy C++ build and extra binding friction.
