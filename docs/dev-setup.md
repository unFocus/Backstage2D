# Dev setup

The primary dev host is Bazzite (immutable Fedora) with KDE on Wayland. We
install system libraries with **Homebrew** or a **ujust** recipe, not with
containers or `rpm-ostree` layering.

## Requirements
- Rust stable through rustup. `rust-toolchain.toml` pins the channel and
  components.
- GTK 4 dev files (headers and `.pc`), needed to build `backstage_tools`.
  On Bazzite the system image ships the GTK runtime but not the dev files;
  on macOS Homebrew provides both headers and runtime; on Windows `gvsbuild`
  builds GTK 4 with MSVC into `C:\gtk-build\gtk\x64\release`.
- A C compiler / linker (`cc` on Linux, Xcode Command Line Tools on macOS,
  Visual Studio 2022 Build Tools on Windows).
- **Linux only:** ALSA dev files (`alsa.pc` and headers) for cpal, the
  audio device layer of the player and the stage. The system image ships
  `libasound.so.2` but not the dev files; brew's `alsa-lib` provides them. As with GTK, the binary
  is built against brew's headers and loads the system's library (no rpath
  into brew); on Bazzite, ALSA reaches PipeWire through its ALSA plugin.
  `ldd target/debug/backstage_player | grep asound` shows `/usr/lib64`.
  On macOS cpal uses Core Audio, so no ALSA package is needed.
- **Linux only, for tests:** `/dev/udmabuf`, which lavapipe needs to share
  textures between processes. Bazzite lets the logged-in user open it. Without
  it, the tests of shared textures are skipped (they aren't in CI).
- **Web target (optional locally, required in CI):**
  `rustup target add wasm32-unknown-unknown` lets `scripts/check.sh` verify
  the WebGPU/WASM runtime crates (`backstage_core`, `backstage_render`,
  `backstage_audio`, `backstage_player`, `backstage_web`, `brick_breaker`).
  With Node also on the `PATH`, it runs the brick breaker's replays on
  `wasm32` too (`scripts/wasm-test-runner.mjs`; no `wasm-bindgen` CLI needed).
  To build static web bundles with `scripts/build-web.sh`, also install
  `wasm-bindgen-cli` matching the `wasm-bindgen` version in `Cargo.lock`
  (e.g. `cargo install --locked wasm-bindgen-cli@0.2.128`).
  `scripts/web-smoke.mjs` opens one in headless Chrome; it needs Node 22 and
  Chrome or Chromium (`CHROME` names the program, for example a script that
  runs Flatpak's).
- A Vulkan 1.3 driver (Linux; Mesa RADV works) or Metal (macOS); wgpu picks
  the GPU itself. On Windows we ask for Direct3D 12, and for Vulkan only where
  Direct3D has no GPU ([platforms](platforms.md#what-this-lets-us-assume)).

### Keeping system packages and CI in sync
When adding or bumping a crate that
needs system libraries or external tools, or moving to a new Fedora release,
update all matching places in the same PR (`dependency_boundaries.rs` checks
the Fedora release, `gvsbuild` version, `wasm-bindgen` CLI version, and the
`wasm32` crate list automatically):
- **Linux CI packages & Fedora release:** `.github/ci-container/install.sh`
  and `.github/ci-container/Dockerfile` (`ci.yml` hash-tags and rebuilds the
  GHCR image automatically when either file or `rust-toolchain.toml` changes,
  and derives its `rust-cache` key from `FROM fedora:<N>`).
- **Local dev setup:** `docs/dev-setup.md` (Homebrew formulas on Linux/macOS,
  `gvsbuild` version on Windows, `wasm-bindgen-cli` version) and `AGENTS.md`.
- **Web CI:** `.github/workflows/web.yml` takes `wasm-bindgen`'s version from
  `Cargo.lock`, and has the checksum of that version's prebuilt CLI
  (`WASM_BINDGEN_SHA256`).
- **macOS & Windows CI / bundling:** `.github/workflows/macos.yml`,
  `.github/workflows/macos-app.yml`, `.github/workflows/windows.yml`
  (`gvsbuild==...` and `GTK_CACHE_KEY`), `scripts/bundle-macos.sh`, and
  `scripts/bundle-windows.ps1`.

## Install

### Linux (Bazzite / Homebrew)
```sh
brew install gtk4 pkgconf alsa-lib
```

### macOS (Apple Silicon or Intel)
```sh
brew install gtk4 pkgconf
```
With Homebrew on `PATH` (`/opt/homebrew/bin` on Apple Silicon), `cargo build --workspace` finds `pkgconf` and GTK 4 without extra environment variables. On macOS, the editor uses the native macOS menu bar (File, Edit, View, Window, and Help, with Quit in the Application menu) and hides the header bar's hamburger button, editor shortcuts use `⌘` (and `⌘+click` picks the deepest node, `⌘Q` or `Ctrl+Q` quits the player, and `Ctrl+⌘+F` or `F11` toggles fullscreen), runtime files fall back to `$TMPDIR/bs2d/`, and crash recovery lives under `~/Library/Application Support/Backstage2D/recovery/` (unless `XDG_RUNTIME_DIR` / `XDG_STATE_HOME` are set).

The system `/usr/bin/pkg-config` comes first on `PATH` and can't see brew's
`.pc` files, so point the build at brew's pkgconf:

```sh
export PKG_CONFIG=/home/linuxbrew/.linuxbrew/bin/pkgconf
cargo build --workspace
```

If pkgconf complains that `xproto.pc` (or another X11 proto file) is
missing, the xorgproto keg lost its links: `brew unlink xorgproto && brew
link xorgproto`.

If linking fails with `unable to find library -lgtk-4` after a `brew
upgrade`, the new gtk4 keg isn't linked (`pkgconf --modversion gtk4` fails),
and Cargo's cached `-sys` build scripts still point at the old version's
directory. Link it, then make Cargo probe again:
```sh
brew link gtk4
cargo clean -p gtk4-sys -p gdk4-sys -p gsk4-sys -p glib-sys -p gobject-sys \
  -p gio-sys -p pango-sys -p cairo-sys-rs -p gdk-pixbuf-sys -p graphene-sys
```

### Windows 11
The player, the runtime crates, `backstage_stage`, and `brick_breaker` build
natively with the MSVC toolchain and need no external system libraries: cpal
uses WASAPI, and Ogg/Opus/Vorbis decoding is pure Rust. Install Git, rustup,
and the Visual Studio 2022 Build Tools with the C++ workload (MSVC plus the
Windows 11 SDK):
```powershell
winget install --id Git.Git -e
winget install --id Rustlang.Rustup -e
winget install --id Microsoft.VisualStudio.2022.BuildTools -e --override "--quiet --wait --norestart --add Microsoft.VisualStudio.Workload.VCTools --includeRecommended"
```
From a new terminal, the player and games run directly:
```powershell
cargo run -p backstage_player -- samples/bounce.bs2m
cargo run --release -p brick_breaker
```

To also build the editor (`backstage_tools`), compile GTK 4 from source once
with [`gvsbuild`](https://github.com/wingtk/gvsbuild) (using Python 3.12 and
MSYS2's build utilities while compiling natively with MSVC). The script adds
Vulkan to it, which `gvsbuild` leaves out:
```powershell
winget install --id Python.Python.3.12 -e
winget install --id MSYS2.MSYS2 -e
python -m venv C:\gtk-build\.venv
C:\gtk-build\.venv\Scripts\python.exe -m pip install --upgrade pip gvsbuild==2026.10.0
powershell -ExecutionPolicy Bypass -File scripts/build-gtk-windows.ps1 -Gvsbuild C:\gtk-build\.venv\Scripts\gvsbuild.exe
```
`gvsbuild` looks for Visual Studio 2022 (version 17) by default; with
Visual Studio 2026, add `-VsVer vs2026` (CI does). To add Vulkan to a GTK
built without it, add `-Only gtk4` (a few minutes). The editor also runs with
a GTK without Vulkan, more slowly. On Windows it needs GTK 4.20 or later, for
Direct3D 12 textures; elsewhere 4.14 will do.
Once `gvsbuild` finishes, only `C:\gtk-build\gtk\x64\release` (~140 MB) is
needed (`build`, `src`, `tools`, and `vulkan` in `C:\gtk-build` can be deleted
to reclaim ~6 GB). Point your user environment variables at it,
then open a new terminal:
- Append `C:\gtk-build\gtk\x64\release\bin` to `Path` (for `pkg-config.exe`
  and runtime `.dll`s)
- Set `PKG_CONFIG_PATH` to `C:\gtk-build\gtk\x64\release\lib\pkgconfig`
- Set `LIB` to `C:\gtk-build\gtk\x64\release\lib`

Verify with `pkg-config --modversion gtk4`, then build or run the workspace:
```powershell
cargo build --workspace
cargo run -p backstage_tools
```
To assemble a self-contained folder (`backstage_tools.exe`,
`backstage_stage.exe`, `backstage_player.exe`, GTK runtime DLLs, pixbuf
loaders, compiled GSettings schemas, and Adwaita icons; default
`target/windows/editor`):
```powershell
powershell -ExecutionPolicy Bypass -File scripts/bundle-windows.ps1
```
On Windows, the editor follows the system dark-mode setting (`AppsUseLightTheme`),
uses `%TEMP%\backstage2d\` for runtime files and
`%LOCALAPPDATA%\Backstage2D\recovery\` for crash recovery (unless
`XDG_RUNTIME_DIR` / `XDG_STATE_HOME` are set), and runs `stage_protocol` and
`supervisor` tests on DX12's WARP software adapter when
`BACKSTAGE_WGPU_FALLBACK=1`. `scripts/check.sh` is a Bash script; see
`.github/workflows/windows.yml` for the PowerShell test commands.

GTK 4.24 leaves Direct Composition off on Windows because it crashes on some
hardware. Showing the window without it is slow (16 to 23 fps on a 4K laptop,
against 60), so the editor starts itself again with `GDK_DEBUG=dcomp`,
`GSK_RENDERER=vulkan`, and `GTK_CSD=0` (Windows draws the title bars: with
Vulkan and OpenGL, GTK's own have a black border there). Without the top menu
bar the editor has its own header bar, and draws with Cairo. A `GSK_RENDERER`
or `GTK_CSD` of your own is kept. If the editor crashes within 30 seconds of
starting, it starts again with Cairo, and if that crashes too, once more
without any of this. If it crashes later or
draws wrongly, set `GSK_RENDERER=cairo`, or `BACKSTAGE_DIRECT_COMPOSITION=off`.

## Build time vs run time
- **Build time:** brew's GTK (4.24 when this was written) provides the
  headers and `.pc` files.
- **Run time:** the binary loads the **system** GTK stack (4.24 on
  Bazzite 45). There's no rpath into brew, so brew and system libraries
  are never mixed.
- This works because we compile with gtk4-rs's `v4_14` feature, which
  limits us to APIs that exist in GTK 4.14. Check with:
  ```sh
  ldd target/debug/backstage_tools | grep -E 'gtk|glib|cairo|pango'   # all /usr/lib64
  ```
- If we ever need a GTK API newer than the system's, raise the feature and
  revisit this (add an rpath to brew's lib dir in your own environment, not
  the repo).

## Running
```sh
cargo run -p backstage_tools                          # editor
cargo run -p backstage_player -- samples/bounce.bs2m  # player (no editor); a project folder works too
```
The editor starts `backstage_stage` (and `Play` starts `backstage_player`).
Under `cargo run` it builds both first, with its own profile, since cargo
builds only the package it runs; launched any other way (a bundle,
`target/debug/backstage_tools` directly), it uses the ones beside its own
executable. A stage that exits before connecting, such as one built before
a protocol change, shows its error in the banner at once. The stage logs the GPU it picked, for example
`backstage_stage: using AMD Radeon RX 6800 (RADV NAVI21) (Vulkan)`.

On Linux, Windows, and macOS, the stage draws into textures that the editor shows directly, instead
of copying each frame (ADR 0002). The log says `frames are shared` or `frames
are copied`, and why if sharing didn't work; the editor then copies by itself.
It also copies when GTK draws without the GPU. If the stage looks wrong, try
`BACKSTAGE_FRAMES=copied`.

On Windows, GTK draws on the same GPU as the stage for this, the fast one, and
has to draw with Vulkan: with a GTK built without it, frames are copied
(`scripts/build-gtk-windows.ps1`, above, adds it).

By default the editor opens no project and shows the welcome screen (EP-36),
whose Open Sample opens the built-in bounce sample, untitled. To open a project
folder at startup instead, name it on the command line (or set
`BACKSTAGE_PROJECT`; the command line wins):
```sh
cargo run -p backstage_tools -- samples/bounce.bs2d
BACKSTAGE_PROJECT=samples/bounce.bs2d cargo run -p backstage_tools
```
The File menu has New (Ctrl+N, a blank untitled project), Open… (Ctrl+O),
Save (Ctrl+S), Save As… (Ctrl+Shift+S), Import… (Ctrl+R), Play (Ctrl+Enter), Publish
(Shift+F12), Publish for Web…, Preferences… (Ctrl+,), Close (Ctrl+W), and Quit (Ctrl+Q). New, Open,
Close, and Quit ask to save unsaved changes first. Those, Save, Play, and
Publish count what's still being typed in a field. Close leaves the window open
with no project: the stage process stops, the panels empty, and the welcome
screen is back until New or Open.

Editor preferences (`preferences.ron`) live in `$XDG_CONFIG_HOME/backstage2d/`
(defaulting to `~/.config/backstage2d/` on Linux,
`~/Library/Application Support/Backstage2D/` on macOS, or
`%APPDATA%\Backstage2D\` on Windows). **Show top menu bar** switches between
a Windows/KDE-style top menu bar (default on Windows and KDE) and the header
bar layout (default on GNOME and macOS). On Linux and Windows the header bar's
hamburger button is always shown when the top menu bar is off; on macOS, where
the native OS menu bar already holds every menu, **Show hamburger menu
button** lets you optionally show it in header bar mode (off by default).
**Code editor** is what game code opens in, from the Library's `src` section:
one of those found, the system's default app, or a command of your own, such as
`my-editor {folder} {file}:{line}`. It's asked for when it's first needed.

`File → Publish for Web…` writes a self-contained static folder (`index.html`,
`backstage_player.js`, `backstage_player_bg.wasm`, and `movie.bs2m`) using a
prebuilt web player runtime from `<exe-dir>/web-player/`, `target/web/player/`
(built by `scripts/build-web.sh player`), or `BACKSTAGE_WEB_PLAYER`. Rust games
such as `brick_breaker` can also be built into static web bundles with
`scripts/build-web.sh game brick_breaker`.

**Game code:** a project whose folder has a `Cargo.toml` is built with `cargo`
(from `PATH` or `~/.cargo/bin`; the project's `rust-toolchain.toml` counts) when you press Play, and run in its
own game. The first build compiles the engine, so it takes a while: a strip over
the stage shows how far it is, with Stop. If it fails, a window has everything
cargo said, which Copy All copies for a coding agent, and a click on a place in
your code opens it in your code editor. Play asks
once per project folder; the answers are in `trusted_projects.ron` beside
`preferences.ron`. Builds go to `games/` in `$XDG_CACHE_HOME/backstage2d/`
(defaulting to `~/.cache/backstage2d/` on Linux,
`~/Library/Caches/Backstage2D/` on macOS, or
`%LOCALAPPDATA%\Backstage2D\cache\` on Windows), about 2 GB a project; it's
safe to delete. Try it with `samples/brick_breaker.bs2d`, or run `cargo run` in
that folder, which plays it as last saved. On Bazzite, `PKG_CONFIG` must be set
for the editor too, since the player's audio needs `alsa-lib`'s headers.

File → Add Game Code gives a project a starter game (`games/starter`'s code).
Its `Cargo.toml` names the engine by the path of the checkout the editor was
built from. `BACKSTAGE_ENGINE_REV=<commit>`, set when building the editor, makes
that a commit on GitHub instead, for an editor that goes to other machines;
`scripts/bundle-windows.ps1` and `scripts/bundle-macos.sh` set it to the checkout's commit, which must be pushed.
It also leaves a guide for coding agents (`AGENTS.md`, from
`games/starter/guide.md`), and each save writes the names code can use to `NAMES.md`.

**Update notice:** an editor built with `BACKSTAGE_ENGINE_REV` can look once a
day for a newer build (EP-37). `BACKSTAGE_UPDATE_URL=<address>` makes any editor
look, there, at every start. After publishing a build, change `public/releases/latest.json` in
the site's repository, which editors compare with their own version, the
workspace's in `Cargo.toml`:
```json
{"version": "0.1.1", "page": "https://github.com/unFocus/Backstage2D/releases/tag/v0.1.1"}
```

The editor sends the project to the stage every time the stage (re)starts.
If a project fails to load at startup, the welcome screen says why, and no
stage is started until one opens, the same as after Close.

The editor and stage talk over loopback TCP (ADR 0002's "Transport"), so
no socket file is involved. Runtime files (frame rings and Play's movie) live in
`$XDG_RUNTIME_DIR/backstage2d/` on Linux (or `$TMPDIR/bs2d/` on macOS and
`%TEMP%\backstage2d\` on Windows when `XDG_RUNTIME_DIR` is unset). Each process using the folder holds a
lock on its `owner-<pid>.lock` while it runs; the editor deletes, when it
starts, the files of any owner whose lock is free (a process that died).

## Editor keys
- **Ctrl+O / Ctrl+S / Ctrl+Shift+S** (⌘ on macOS): open, save, save as (in the
  header menu on Linux, or the native File menu on macOS). Opening or closing with unsaved changes asks first.
- **Ctrl+N / Ctrl+W / Ctrl+Q** (⌘ on macOS): new, close, quit.
- **Ctrl+,** (`⌘,` on macOS): File → Preferences… (menu bar and header bar
  layout options, and the code editor). When the top menu bar is shown, **F10** focuses it and
  **Alt+F / E / V / H** open its menus.
- **Ctrl+R** (`⌘R` on macOS): File → Import…: an SVG becomes a composition
  in the Library plus an instance of it on the edited composition, in one
  undoable step. A font (`.ttf` or `.otf`) goes in the Library.
- **F11:** View → Full Screen (macOS uses its own View menu).
- **Ctrl+Enter** (`⌘Return` on macOS): Play: publish the edited project (unsaved edits included)
  to a temporary movie and run `backstage_player` on it, or the project's own game if it has code,
  replacing a running one.
- **Shift+F12:** Publish the movie, with no dialog, to `<name>.bs2m` beside
  the project (or the file set in the Properties panel's document view). An
  untitled project asks where. A project with game code becomes a folder
  instead, `<name>-linux` (or `-macos`, `-windows`): its program, in a release
  build, and `game.bs2m`.
- **Ctrl+Z / Ctrl+Shift+Z** (`⌘Z` / `⇧⌘Z` on macOS): undo and redo (or the header buttons).
- **Enter:** play or pause the timeline, or play or stop the open song.
  Dragging on the timeline scrubs,
  or moves a key if that's what was pressed; Shift+click picks several keys.
- **◆ beside a property** in Properties adds its key at the playhead, or
  removes the one there. Right-click it to make the value there the rest
  value. Editing a property that has keys sets one at the playhead.
- **Escape:** cancel a drag on the stage or of keys, or else clear the selection.
- **⋮** beside the timeline's animation picker names, times, adds, and
  deletes animations, and chooses the default.
- **F2** or a double-click renames a row in the timeline's outliner. F2 also
  renames a composition in the Library.
- **+** in the Library adds a composition or a material, and **Delete** there
  removes one that nothing uses. **Drag** a composition from there onto the
  stage to place it.
- **Double-click** a composition in the Library, or an instance on the stage (with the
  Select tool) or in the timeline's outliner, to edit that composition; the breadcrumb over the stage goes back.
- **Arrow keys:** nudge the selection by 1 px, or 10 with Shift (animated
  properties get a key at the playhead, as stage drags do). With points
  selected (the Points tool), they nudge those.
- **Ctrl+'** (`⌘'` on macOS): grid snapping on or off (the grid shows while it's on; set
  the spacing in the Properties panel's document view).
- **Ctrl+L** (`⌘L` on macOS): View → Next View: a lit project's stage
  shows it lit, unlit, as heights, as normals, or by material, in turn.
- **Ctrl+Shift+L** (`⇧⌘L` on macOS): View → Preview Light: a light follows
  the pointer over a lit stage, to judge relief against.
- **Ctrl+= / Ctrl+-** (`⌘=` / `⌘-` on macOS): zoom the stage in or out. **Ctrl+1:**
  100%. **Ctrl+0:** fit the stage or, in a composition you entered, its art.
  The numeric keypad's +, -, 0, and 1 work too.
  The view bar at the stage's bottom right has these too, and the preview
  light.
- **V / A / R / O / N / P / K / T / L:** the tool strip at the stage's left edge:
  Select, Points, Rectangle, Ellipse, Line, Pen, Bucket, Text, or Light.
- **Delete** (or Backspace), with the stage or the timeline's outliner
  focused: deletes the selection, except locked nodes. On the stage with the
  Points tool, it deletes the selected points instead, and never the shape. After pressing
  a key on the timeline, it deletes the picked keys.
- **Ctrl+X / Ctrl+C / Ctrl+V** (⌘ on macOS): cut, copy, and paste the
  selection; pastes go above what's selected. **Ctrl+D** duplicates it, and
  **Ctrl+A** selects everything visible and unlocked. In a text field, the
  first three and Ctrl+A act on the text.
- **Ctrl+] / Ctrl+[** (⌘ on macOS): bring the selection forward or send it
  back one place; with **Shift**, all the way to the front or back.
- **Ctrl+G** (⌘ on macOS): groups the selection. **Ctrl+Shift+G** takes the
  selected groups apart. The status line says if that cost any keys.
- **F8** makes a composition of the selection, with an instance in its place.
- **Right-click** a node on the stage or in the timeline's outliner, empty
  stage, a key, or the Library: a menu of what can be done there. It selects what's
  under the pointer first, unless that's selected already.
- **Shift+Delete** (Edit → Cut Out): deletes the selected shapes and leaves
  a hole in the shapes under them, in the same group. Union, Subtract, and
  Intersect are in the Edit menu too.
- **While a path is being drawn** with the Pen tool, **Enter** or **Escape**
  finishes it, **Backspace**, Delete, or undo takes back its last point, and
  redo does nothing. New, Open, Close, and Quit finish it before asking about
  unsaved changes.

On the stage:
- **Wheel** (or two fingers on a touchpad) pans, with Shift sideways;
  **Ctrl+wheel** (`⌘+wheel` on macOS) or a pinch zooms at the pointer. The
  **middle button**, or **Space** held, drags the view. On a
  **touchscreen**, two fingers pan and zoom together, and one finger acts
  as the mouse once it has moved a little.
- **Click** selects the outermost group under the pointer, **Ctrl+click**
  (`⌘+click` on macOS) the deepest node, and **Shift+click** toggles a node in or out of the
  selection. Locked nodes can't be picked.
- **Drag from empty space** for a marquee that selects what it touches
  (Shift adds); a click there clears the selection.
- **Drag a selected node** to move the whole selection.
- **Handles:** one selected node gets scale handles (Shift keeps the
  ratio, Alt scales about the pivot) and rotate zones just outside the
  corners (Shift snaps to 15°). Several share one box with corner handles.
  A light on its own gets none: drag it to move it, and set its reach in
  Properties.
- **Lights** show as small suns, which pick like art drawn over everything;
  one selected or hovered shows its radius as a ring and its height as a
  dashed ring inside. With the **Light tool** (L), a click places a light
  on top of the edited composition, and a drag sets its radius; the tool
  stays until V.
- With the **Text tool** (T), a click adds a text, with its words selected in
  Properties to type over; a click on a text selects its words instead, as a
  double-click does with Select. Enter goes back to the stage. In a project
  with no font, the first text brings Atkinson Hyperlegible Next along.
- With the **Rectangle** (R), **Ellipse** (O), and **Line** (N) tools, a drag
  draws one on top of the edited composition: Shift for a square, a circle,
  or 45° steps, Alt from the middle, Escape to cancel. The bar at the
  stage's top left sets the fill and stroke new shapes get.
- With the **Pen** (P), a click adds a corner to a path and a drag a smooth
  point: Shift for 45° steps, Alt to pull only the next edge's handle, Escape
  during a press to take it back. Press the first point to close the path, or
  click the last to drop its next handle. The bar has finish, close, and take
  back a point.
- The bar's **Merge, Add, Cut, and Separate** say what a rectangle, ellipse,
  or closed path does to the shapes it's drawn over (DE-7). A shape inside a
  group is only touched while it's the one selected.
- With the **Points tool** (A), click a shape (inside a group too), then drag
  its points, its edges (which bend), or a selected point's handles.
  Shift+click selects several points; a click on an edge selects its ends.
  **Alt+click** adds a point on an edge or switches a point between corner
  and smooth, and **Alt+drag** moves one handle alone. The bar at the
  stage's top left has the same without Alt.

These step aside while a text field or spin button has focus, or a popover
is open (`keys_belong_to_focus` in `app.rs`). In Properties, Enter or Escape
commits the field and gives the keys back to the stage, and the wheel changes a
number only while its field has the focus.

## Player keys
The player keeps F11 (full screen) and Ctrl+Q (quit) for itself. Run with
`--dev-keys`, as Play in the editor does, it also keeps Space (pause), F
(full screen), and Escape (quit); otherwise those reach the game. On macOS, `⌘Q`
and `Ctrl+⌘F` work too. `BACKSTAGE_AUDIO=off` keeps it silent. The title shows the project's name, with • while it has unsaved
changes.

## Autosave and crash recovery
Every committed edit is autosaved to
`$XDG_STATE_HOME/backstage2d/recovery/<pid>-<unix time>/` (defaulting to
`~/.local/state/backstage2d/recovery/` on Linux,
`~/Library/Application Support/Backstage2D/recovery/` on macOS, or
`%LOCALAPPDATA%\Backstage2D\recovery\` on Windows): `base.bs2d/` is the project as opened, `log.ron` holds
one edit per line, and `meta.ron` records where the project is saved and
how much of the log that covers. The editor prints the directory at
startup and holds a lock on its `lock` file while it runs. A clean exit removes the
directory unless there are unsaved changes. At startup the editor offers to
restore the newest directory a crashed editor left with unsaved changes
(Restore, Discard, or Not Now), and deletes leftovers with nothing unsaved.
See [ADR 0004](adr/0004-commands-and-document-authority.md) §5.

## Checks
`scripts/check.sh` runs formatting, clippy (native, plus `wasm32-unknown-unknown`
for the runtime crates when that rustup target is installed; always on in CI),
all tests, the replays on `wasm32` (with that target and Node; always on in
CI), and the headless smoke tests for the editor and the player. Name
parts to run only those: `scripts/check.sh lint` (formatting and clippy),
`test`, or `smoke`. See [testing.md](testing.md).

`scripts/kani.sh` proves the time and rate maths ([testing.md](testing.md#proofs)),
and is optional. `scripts/kani.sh --install` installs the version it needs, with
a Rust toolchain of its own (about 460 MB).

`scripts/fuzz.sh` fuzzes the loaders ([testing.md](testing.md#fuzzing)), and is
optional. It needs `cargo install --locked cargo-fuzz@0.13.2` and a C++ compiler;
on Bazzite that's `brew install llvm`, which the script finds.

## Manual crash-recovery checks
- **Kill Stage** button, or `pkill -9 -x backstage_stage`: the restart
  banner appears, then the stage comes back with a new pid.
- `kill -STOP $(pgrep -x backstage_stage)`: after about 3 s the watchdog
  kills the frozen stage and restarts it.
- Closing the editor: the stage exits and `$XDG_RUNTIME_DIR/backstage2d/` is
  left empty.
- **Editor crash:** make an edit, then `kill -9` the editor's pid (it's in
  the recovery directory's name). The next launch offers to restore it,
  with the undo history and the • in the title.
