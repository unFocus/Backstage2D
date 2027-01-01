# ADR 0002: Stage engine in its own process, tools as a separate view

**Status:** Accepted.
- **Implemented:** the process split, crash recovery, and display option B
  (M0.5). The stage rendering the real project (M1). Document authority,
  the editor's copy, and command replay after a restart (M2, see
  [ADR 0004](0004-commands-and-document-authority.md)).
- **M3:** the tools panels work entirely on the editor's document copy,
  as the Consequences below predicted, so no query hooks were needed. The
  playhead and the edited composition go to the stage with
  `ToStage::Transport`.
- **Amended by [ADR 0005](0005-edit-state.md):** edit state (selection,
  playhead, edited composition) is owned by the tools process, and the
  stage keeps a mirror (`Transport`, `Selection`). Decision 1's
  "selection" below is superseded.
- **M4:** the on-stage edit hooks are built: picking, marquee, and drags
  that commit commands (see [ADR 0006](0006-on-stage-editing.md)).
- **Transport (2026-12-11):** the link moved from a Unix domain socket to
  loopback TCP with a token preamble (see "Transport" below), so it works the
  same on every platform.
- **Still to build:** query hooks, if they turn out to be needed.

## Terms
- **Stage (engine):** the `backstage_stage` process. It renders the display
  list and hosts **on-stage editing**: selection, bounding boxes, transform
  handles, bezier/path editing, onion skinning, snapping, and hit testing.
- **Tools:** the `backstage_tools` GUI process. It provides the timeline,
  library, properties, layers, and menus. It is *another view* of the state
  the stage holds.
- **Test Movie:** a new `backstage_player` process built from the document.
  It runs scripts.

## Context
We want the part most likely to fail (GPU work, rendering, and eventually
user code) isolated so it can crash or be restarted without losing the
user's work or bringing down the tools UI.

## Decision

### 1. The stage owns the live state and edit interaction
The stage process holds the working document, the derived display list,
selection, and the in-progress edit gesture. On-stage tools are part of the
engine. They draw overlays in the same pass as the content and use the real
geometry for hit testing, so the editor never keeps a second copy of the
geometry.

### 2. Every edit is a command, and the stage decides the order
Edits from on-stage gestures and from tools panels both become commands
against the **document**. The stage is the single writer. It applies each
command, gives it the next sequence number, and records it in the undo log.

Edit hooks *read* the display list for geometry and hit testing, and
*write* only to the document. For example, dragging an object in the middle
of a tween edits or creates a keyframe. It doesn't change the temporary
display object.

### 3. The tools process keeps a copy of every committed change
The stage broadcasts each committed command, with its sequence number, to
the tools process. The tools process keeps a matching copy of the document
and autosaves the command log to disk. The stage can crash without losing
data:

1. The tools process sees the crash (process exit or missed heartbeats).
2. It restarts the stage and sends the latest snapshot plus the command log.
3. Anything uncommitted is lost. That's at most the gesture in progress.

### 4. The editing stage doesn't run user scripts
In edit mode the stage can scrub and play timelines, but it never runs user
scripts. Test Movie runs scripts in a separate player process built from the
current document, as Flash did. A runaway script can only kill the player.

## Hooks (stage ↔ tools protocol)
- **Query:** document tree, display list at the playhead, bounds, selection,
  and hit tests at a point.
- **Subscribe:** committed commands, diagnostics, and heartbeats.
- **Mirror** (tools → stage, ADR 0005): the edited composition and
  playhead (`Transport`) and the selection (`Selection`), sent on change
  and on connect.
- **Report** (stage → tools, M4): on-stage picks (`Picked`), which the
  tools process makes the selection. Where the stage sits in the stage
  section (`Framing`, in logical pixels), so the tools process can map
  stage coordinates to the screen. The UI smoke test clicks with it, and
  rulers will need it.
- **Mutate:** submit a command, set the active tool and its parameters.
- **Frames:** rendered stage output, when the stage is shown inside the
  tools window (see below).

Message types live in a `backstage_protocol` crate. They are versioned from
day one and serialized with serde and a binary format (postcard/bincode) over
a local socket.

## Showing the stage
Wayland has no way to embed another process's window (XEmbed is X11-only).
Because overlays are drawn in the engine, **every drag makes a round trip
between the processes**. How the stage appears therefore affects how
responsive editing feels.

| Option | How | Drag latency | Notes |
|---|---|---|---|
| **A. Separate stage window** | The stage opens its own window and receives input directly. `xdg-foreign` keeps it tied to the tools window. | **Lowest** (same as a single process) | Clients can't position windows on Wayland, so the compositor decides where they go. Feels like a multi-window app (Flash on Mac, GIMP). |
| **B. Shared-memory frames** | The tools process forwards input. The stage reads back each frame into shared memory, and the tools process uploads it. | About 2–3 frames at 60 Hz | Simplest way to show the stage inside the tools window. Works with any toolkit. |
| **C. Zero-copy (DMA-BUF / IOSurface / DXGI)** | The stage exports its render target. The tools process imports and composites it. | About 1–2 frames | Different code for each platform. **The toolkit must be able to import external textures**, which is a toolkit selection criterion. |

**Decision:** the stage is a section *inside* the tools window, so **B comes
first**. It is implemented in the M0.5 mockup:
- The stage renders offscreen and reads back into a 3-slot ring in
  `$XDG_RUNTIME_DIR/backstage2d/`.
- Each slot is protected by a seqlock, so the tools process drops a frame
  the stage has already overwritten instead of showing it torn. Pixels are
  copied as atomic words between fences, so this holds on ARM too, and a
  frame must be a multiple of 8 bytes (2026-12-26).
- The tools process only ever keeps the newest frame and shows it as a
  `GdkMemoryTexture`.

**C** is the planned upgrade. On Linux it's concrete: export the render
target as DMA-BUF, then import it with `GdkDmabufTexture` and pass it to the
compositor with `GtkGraphicsOffload` (GTK ≥ 4.14). The frame protocol keeps
"which buffer is ready" separate from how pixels are transported, so C can
replace B. **A** remains only as a possible debug mode.

### Measured latency (option B, 2026-09-24)
`latency_probe` (see [testing.md](../testing.md)) on the RX 6800 (RADV)
measures from sending `Pointer` to a published frame showing the
crosshair: **min 7.8 ms, median 16.6 ms, p95 17 ms**.
- **Why it's about one frame:** the stage renders on a fixed 60 Hz tick, and
  the probe sends right after a frame, so it always waits almost a full
  tick. That makes the median the worst case, not the typical case.
- **Not included:** the GTK texture upload and the compositor, which add
  roughly 1–2 more display frames.
- **Improvements, when drag feel needs it:** render as soon as input
  arrives instead of waiting for the tick, then switch to zero-copy (C).

### Rendering on input (M4, 2026-10-07)
The stage now draws when something changes instead of on a fixed tick:
- **Input, edits, the transport, the selection, or a resize:** it handles
  everything queued, then draws one frame. A burst of pointer moves makes
  one frame.
- **While playing:** it also keeps the 60 Hz tick.
- **Paused with nothing changing:** it draws nothing (heartbeats only).

The probe, now run on a paused stage as the editor starts it: **min 0.9 ms,
median 0.9 ms, p95 1.0–1.6 ms** on the RX 6800 (lavapipe: median 3.5 ms).
That's the readback plus the socket round trip. Since M4 step 5 the probe
watches the ground's hover box appear and disappear (the crosshair is
gone), so picking is included: median 1.1 ms on the RX 6800, 4.2 ms on
lavapipe. The GTK upload and the
compositor are still not included, and they are now most of the delay,
which makes zero-copy (C) the next improvement.

### Faster frame copies (2026-12-27)
Copying pixels as atomic words ([verification](../verification.md), step 5)
made 4K frames slower than the old `memcpy` on a Core i7 laptop, so we looked
for a faster copy that stays sound. **Decision: keep the word copy.** Nothing
in safe Rust gets the difference back, and zero-copy frames (C) remove both
copies.

One 3840x2160 frame (33 MB) in ms: the middle of the medians measured, which
varied by up to about 0.5 ms either way on the i7.

| | Ryzen 5700X | Core i7-8550U | M5 Max |
|---|---|---|---|
| Write: old `memcpy` | 9.7 | 2.8 | 0.46 |
| Write: words (now) | 3.7 | 4.3 | 0.58 |
| Write: words, 2 threads | 3.5 | 4.1 | 0.33 |
| Write: assembly that bypasses the cache | 2.4 | 2.8 | – |
| Read: words (now) | 5.7 | 5.4 | 0.67 |
| Read: words, into a buffer kept between frames | 3.6 | 4.2 | 0.63 |

- **Memory is the limit, not the loop.** An ordinary store first reads the
  line it's about to replace, so a copy moves the frame over the memory bus
  three times instead of two. Wider registers (SSE2, AVX) and unrolling
  gain almost nothing on x86. Only stores that bypass the cache do, and
  those need inline assembly.
- **Why the two x86 chips disagreed:** glibc's `memcpy` bypasses the cache
  above a size it picks per chip (4 MB on the i7, 24 MB on the Ryzen), so it
  did for these frames on both. That is fast on the i7, and slow on the
  Ryzen, where forcing `rep movsb` instead took 2.7 ms. We didn't find out
  why glibc's version is slow there.
- **Threads** gain 10% at most on the two x86 machines, whose memory is
  already busy. They help where there's bandwidth to spare (M5 Max, servers).
- **Keeping the reader's buffer** is the one safe gain on x86. `read`
  allocates 33 MB for each 4K frame, and the page faults cost 1 to 2 ms. It
  would take a small pool, since GTK holds a frame's bytes while showing it.
- **At 1280x720** a copy takes under 0.5 ms on all three, and bypassing the
  cache makes reads slower on x86.

**Rejected:** inline assembly for x86. It would save 1 to 2 ms a copy at 4K,
for more `unsafe`, code for one architecture that Loom can't check, and a
size limit to choose for each chip.

The benchmark is `scratch/ringcopy` in commit a232aee.

### One GPU, and frames that stay on it (planned 2026-12-30)
Of this, Vulkan for GTK on Windows is built, and
option C on Linux, with Windows started (both below). The [roadmap](../roadmap.md) (0.8.0)
has the other steps.

**Why:** on the Yoga (Windows 11, 4K at 200%), the stage alone draws 60 frames
a second at 2900x1700. With Direct Composition on
([PR 114](https://github.com/unFocus/Backstage2D/pull/114)), the editor's window
showed 60 at its default size, but about 31 maximized with Cairo and 34 with OpenGL.
The stage draws on the GeForce, and GTK's OpenGL ran on the Intel, so every
frame went from one GPU to the other through ordinary memory.

**Decided (Kevin):**
- GTK and the stage use the same GPU by default, and it's the user's choice.
- Try Vulkan for GTK.
- Go on to option C.
- Measure before starting.

**Measured on Windows** (the Yoga, 2026-12-30, GTK 4.24.1, plugged in, debug
builds of the editor, playing the bouncing ball). Window repaints a second,
with the time GTK took to draw each one. Maximized is 3840x2064:

| GTK draws with | Stage draws on | Default size | Maximized |
|---|---|---|---|
| Cairo | GeForce | 46 (25 ms) | 20 (48 ms) |
| OpenGL, Intel | GeForce | | 29 (37 ms) |
| **Vulkan, Intel** | GeForce | 58 (12 ms) | **41** (24 ms) |
| Vulkan, Intel | Intel, Direct3D 12 | 53 (9 ms) | 34 (15 ms) |
| Vulkan, GeForce | GeForce | | 33 (32 ms) |
| Cairo, the same stage frame kept | GeForce | | 38 (26 ms) |
| Vulkan, Intel, the same stage frame kept | GeForce | | 60 (11 ms) |

Averages of three runs maximized and two of the others. (One Cairo run of 10,
while other programs were busy, is left out.) The processor ran slower than for
the numbers above, so compare within the table. The brick breaker, one run
each, maximized: Cairo 16, Vulkan 43, and Vulkan with the stage on the Intel 8,
where the stage needed 96 ms to draw a frame.
- **Zero-copy is worth up to 13 ms of the 24** that GTK takes with Vulkan
  maximized: enough for 60. That's what a new stage frame costs over keeping
  the old one.
- **One GPU is slower here than two,** on either one. The Intel draws the stage
  too slowly, and the GeForce has to give every window to the Intel to show.
- **Intel's Vulkan driver crashes in the stage** (31.0.101.2140, an access
  violation in `igvk64.dll`, every time). wgpu's Direct3D 12 works on that GPU,
  and so does GTK's Vulkan. A stage that follows GTK to the Intel has to use
  Direct3D 12.
- The stage's own copies aren't what limits it on the GeForce: reading back
  took 5 to 6 ms maximized, and the copy to the ring 4 to 8, within a 60th of a
  second.
- Not measured: battery use, the ring with one copy fewer, and Linux.

**Which GPU.** The stage has to follow GTK, since we choose the stage's GPU
exactly and GTK's only by what it's started with. GTK takes the first hardware
adapter that DXGI lists for Direct3D, and the first suitable device that Vulkan
lists (GTK 4.24.1's source). The stage asks wgpu for `HighPerformance`, so it
gets the fast GPU whatever GTK has.
- The tools process tells the stage which GPU to use when it starts it. It
  can't leave that to the system: Windows keeps its graphics setting per
  program, and the stage is another program.
- To find out: how the tools process learns which GPU GTK got, without
  linking wgpu, and how both processes name a GPU the same way (the LUID on
  Windows, the PCI address or the Vulkan device UUID on Linux).
- To find out: how a preference moves GTK. On Linux, `switcherooctl` sets
  variables that differ by driver. On Windows, the system's setting for the
  program is one way, but it's the user's, and we'd need to see that GTK
  follows it for Direct3D, OpenGL, and Vulkan.
- On a laptop whose screen is wired to the integrated GPU, a window drawn on
  the other one is still copied across once by the system. The integrated GPU
  may win for the editor even though it draws more slowly.

**Vulkan for GTK on Windows** (built 2026-12-30). About twice as fast as Cairo
maximized, so it's the default there.
- **Building it.** gvsbuild builds GTK with `-Dvulkan=disabled`;
  `scripts/build-gtk-windows.ps1` turns it on, and adds Vulkan's loader
  (`vulkan-1.dll`), which that GTK needs to start even where no graphics driver
  has installed one.
- **Black borders.** Neither driver offers transparent windows, so with Vulkan,
  as with OpenGL, anything see-through is black: the shadows and corners of
  windows and menus. So Windows draws the title bars (`GTK_CSD=0`), dark when
  the system is, and menus are flat. The editor's own header bar, for when the
  top menu bar is off, can't do without that border, so GTK draws with Cairo
  then.
- **Falling back.** Without Vulkan GTK picks OpenGL, or else Cairo. After a
  crash in the first 30 seconds, the editor starts again with Cairo, and after
  another, as GTK has it by default.

GTK's developers plan a Direct3D 12 renderer that would become the
default on Windows; if it's out by then, try it too.

**Option C on Windows.** GTK has had `GdkD3D12Texture` since 4.20: a Direct3D
12 texture, with a fence that says when it's ready.
- **GTK has to draw on the GPU.** Cairo reads the texture back into ordinary
  memory first. Vulkan does, now.
- **It has to be the same GPU.** GTK's Vulkan renderer doesn't check: the
  function that should is a stub that always says yes. We must check, and use
  the ring when they differ.
- **The stage's side:** wgpu 30 has no safe way to share a texture with another
  process. `wgpu-hal` can wrap one we create ourselves, with `unsafe`. The stage
  may be on Vulkan or Direct3D 12; Direct3D 12 may be simpler to share from.
- **Handles** have to be passed between the processes, which loopback TCP can't
  do by itself: `DuplicateHandle` on Windows, and a Unix socket on Linux.
- **`unsafe` stays out of `backstage_tools`,** which forbids it. It goes in
  `backstage_protocol`, beside the ring. The stage and the renderer forbid it
  too.

**Option C on macOS.** The stage draws into an IOSurface, a texture that
processes can share: Metal can use one as a texture, and it's passed to another
process as a Mach port or over XPC, not over TCP.
- **GTK has no way to take one in.** 4.24.1 has texture builders for DMA-BUF,
  Direct3D 12, OpenGL, and plain memory, and none for IOSurface. It draws with
  OpenGL there, which can use an IOSurface only as a "rectangle" texture, and
  GTK expects the ordinary kind. So the frame probably needs one copy on the
  GPU, in GTK's OpenGL context, and then `GdkGLTextureBuilder`. That still
  skips the copies in ordinary memory.
- Apple has deprecated OpenGL, so a GTK that draws with Metal or Vulkan would
  change this.
- To find out: how to pass the Mach port from Rust to a process we start, and
  how GTK's side waits for the stage's drawing. Metal's shared events work
  between processes, but OpenGL can't wait for one.

**Shared memory** (Kevin asked, 2026-12-30: where the CPU and GPU share memory,
can both processes just use the same texture?). Yes, on Apple, AMD, and Intel,
and that is what option C does: each process gets a handle to one texture, and
a fence says when it's ready.
- **What it needs is the same GPU, not shared memory.** It works on a separate
  card too. A plain address isn't enough on any of them: textures are laid out
  in each GPU's own order, which the handle describes.
- **What shared memory adds is a cheaper fallback, maybe.** The stage's GPU
  copies each frame to a buffer that the CPU can read, and the CPU copies that
  to the ring. The GPU could write to the ring's memory itself, and skip the
  CPU's copy. The GPU's copy stays, since it puts the pixels in rows. Vulkan
  has `VK_EXT_external_memory_host` for this, and Direct3D 12 and Metal have
  their own ways; wgpu 30 offers none, so it takes `unsafe`.
- It may help on a separate card too. But the ring's safety (a seqlock over
  atomic words) assumes that the CPU writes the pixels, so it would need
  another way to protect a slot, and drivers differ in what memory they
  accept. Measure before deciding.

**Others' work to start from** (looked up 2026-12-30, from their descriptions;
none of it tried). No crate found does the whole job: a frame from a wgpu
process, in a GTK window of another process, on all three systems.
- **Linux:** [`wgpu-dmabuf`](https://github.com/oneilltomhq/wgpu-dmabuf) (MIT)
  exports textures from wgpu 30.0.1, our version, with the fences that say when
  a frame is ready. It's new and hardly used, so it may be better to learn from
  than to depend on. [Whisker](https://github.com/whiskerrs/whisker/pull/869)
  (Apache-2.0) already gives wgpu frames to GTK this way, in one process, from
  a pool of three images that falls back to copying.
- **Windows:** [`gdk4-win32`](https://crates.io/crates/gdk4-win32), from the
  gtk-rs project, covers `GdkD3D12TextureBuilder`.
  [`gpui_interop`](https://github.com/bite-gpui/gpui_interop) (Apache-2.0)
  exports a shared Direct3D 12 texture and fence, for another toolkit.
- **macOS:** nothing found for sending frames out; `gpui_interop` has nothing
  there yet.
- [`wgpu-external-frame`](https://github.com/water-rs/wgpu-external-frame)
  covers all three, but only takes frames in to wgpu, and we need to send them
  out. It also needs wgpu 31.
- **wgpu itself** has no common way to do this yet
  ([wgpu#2320](https://github.com/gfx-rs/wgpu/issues/2320), open).

**What stays: the ring, as the fallback.** It's needed for software drawing,
for tests, for two different GPUs, and for any driver where sharing fails. The
editor falls back to it by itself, at the start or while running (a driver may
refuse a texture only after a resize, say), without restarting the
stage. The log says which way frames travel and why it
fell back, and a variable forces the ring, for tests and bug reports.

### Option C on Linux: measured and started (2026-12-30)
Kevin moved this forward from 0.8.0: Linux, then Windows, then macOS.

**What it can save.** Median ms a frame while playing `samples/bounce.bs2d`, on
the RX 6800 and Ryzen 5700X, GTK on Vulkan, release builds, in a hidden KWin:

| | 1400x900 window | Maximized, 2560x1440 | Maximized, 4K at 200% |
|---|---|---|---|
| Stage's view, in pixels | 714x589 | 1675x1129 | 2735x1849 |
| Stage: drawing and reading back | 0.40 | 0.74 | 1.37 |
| Stage: writing to the ring | 0.16 | 0.72 | 2.39 |
| Editor: reading the ring | 0.15 | 0.94 | 4.19 |
| Editor: GTK's painting | 1.47 | 3.38 | 8.27 |
| GTK's painting without our frame's upload | 1.05 | 1.91 | 1.98 |

The last row shows two frames that GTK already has, in turn. So copying costs 0.7,
3.1, and 12.9 ms of those totals. The editor kept 60 frames a second at every
size here: this gains response, and room for faster screens, on this computer.

**The throwaway worked** (commit 0fd0851, `scratch/dmabuf`): frames from one
process in another's GTK window, right in GTK's Vulkan, OpenGL, and Cairo
renderers, while resizing without pause, and after killing the stage. It also
works on lavapipe, in cage with the pixman renderer, which is what our UI tests run in.

**How it works:**
- **`backstage_share` makes the textures.** wgpu can't make one to export, so
  it calls Vulkan (`ash`, which wgpu already uses) and gives the image to wgpu.
  It's a crate of its own because it needs wgpu, which `backstage_protocol`
  can't link: the editor links that. This replaces the plan above to put both
  halves in `backstage_protocol`.
- **`backstage_show` gives them to GTK.** It's the editor's half, and a second
  crate for the same reason: it needs GTK, which the stage never links. Its one
  `unsafe` block sets the descriptor and builds the texture.
  It first checks that the descriptor's memory is as big as the stage says.
- **The stage waits for the GPU** before it says a frame is ready, as it did to
  read it back. So no fences go between the processes.
- **Four textures a size.** The stage doesn't draw into one until the editor
  sends its `Release`. With none free it skips drawing, and draws as soon as one is.
- **The descriptors** go over a Unix socket pair, which the stage gets as its
  standard input (`backstage_protocol::fds`, no `unsafe`): no path, and no
  other process can connect. Everything else stays on the TCP link: `ShareFrames`,
  `Shared`, and `Release`.
- **Falling back:** the stage uses the ring if it can't share, and says why
  in the log. The editor can ask for either at any time. After a failure the
  stage copies until it's asked to share again. If a texture's descriptor
  doesn't arrive, or GTK won't take the texture, the editor asks for copies
  and carries on, and so does every stage it starts after that.
- **On by default** (2026-12-30, once Kevin had tried it). `BACKSTAGE_FRAMES` is
  `copied` to force the ring, or `shared` to share even where the next point
  says not to.
- **GTK drawing without a GPU** (its Cairo renderer) copies. GTK would read each
  frame back from the GPU itself, more slowly than the stage does: 11.4 ms a
  frame against 9.8, maximized at 2560x1440 on the RX 6800.
- **The first shared frame is checked.** GTK can find out that it can't read a
  texture only when it draws it, and then it only warns in the log and shows
  nothing (GTK 4.24's `gdkdmabuftexture.c`). So the editor reads the first one
  back, once, and copies if nothing comes. It can't tell if the pixels are wrong.
- **Two GPUs:** the editor offers the texture layouts ("modifiers") that GTK
  reads. If plain rows are the only one both sides have, we take it that
  they're on different GPUs, and copy. Two GPUs that have a faster layout in
  common (one model, or some models of one vendor) would pass. That should work,
  more slowly, but we haven't tried it.

**What it gains** (2026-12-30, the finished editor on the RX 6800, `bounce`
playing at 60 fps in a hidden KWin; median ms a frame):

| Window | Copied: draw, read, paint | Shared: draw, paint |
|---|---|---|
| Default (stage 714x589) | 0.47 + 0.14 + 1.42 = 2.0 | 0.31 + 1.03 = 1.3 |
| Maximized, 2560x1440 (1675x1129) | 1.37 + 0.96 + 3.40 = 5.7 | 0.39 + 1.42 = 1.8 |
| Maximized, 4K at 200% (2735x1849) | 3.12 + 4.47 + 8.22 = 15.8 | 0.53 + 1.66 = 2.2 |

"Draw" is the stage's drawing, with reading back when it copies. "Read" is the
editor's copy out of the ring, and "paint" is GTK's frame.

**Left out on purpose:**
- **Layouts with compression data** (more than one plane). Vulkan wants an image handed over
  formally to another process (a queue family transfer to `FOREIGN`), when a
  driver may have to write that data out. wgpu can't do it. Layouts with one plane mostly have none
  to write, but newest GPUs (Intel's Arc, AMD's RX 9000) have some that do, and nothing
  but AMD's RADV and lavapipe is tested. It's a loose end in the roadmap.

### Option C on Windows: measured and started (2026-12-30)
Kevin approved the plan below. Both halves are built, and it's on by default
where GTK draws with Vulkan, since Kevin tried it on the Yoga and saw a steady 60
frames a second. `BACKSTAGE_FRAMES=copied` turns it off.

**What it can save.** Screen updates a second on the Yoga (Windows 11, 4K at
200%, plugged in, release builds), counted with Desktop Duplication, two runs
each. GTK draws with Vulkan, in a stand-in for the editor's window, and the
stage is a separate process:

| | Maximized | Default size | Brick breaker, maximized |
|---|---|---|---|
| Copied: GTK on the Intel, stage on the GeForce (Vulkan) | 29, 30 | 40, 45 | 33, 31 |
| **Shared: both on the GeForce** | **55, 58** | **60, 61** | **50, 53** |
| From GPU to GPU, through a heap both can use | 32, 31 | 39, 35 | 31, 32 |
| Shared: both on the Intel | 31, 31 | 46, 41 | |
| Copied: both on the GeForce | 31, 31 | 59, 60 | |

- **Sharing wins only with everything on the fast GPU,** and then by about twice
  maximized. "One GPU is slower here than two", above, holds only while frames
  are copied.
- **The real editor** gained as much in the one run where the computer was
  quiet: 53 screen updates a second shared, against 31 copied, maximized and
  playing `bounce`. The editor's own count, once it had warmed up, was 59 frames
  a second shared and 42 copied. Counting the screen's updates probably costs some
  itself. With a busy browser beside it, it was 32 to 37 against 26 to
  28 for most runs copied (one reached 39), the brick breaker didn't gain in its
  one run, and the stand-in itself reached only 37 and 38. Drawing the timeline
  costs some of it (a loose end in the roadmap).
- **Not measured:** battery use, which GTK on the GeForce may raise.

The throwaway is `scratch/d3d12` in commit a207520.

**How it works:**
- **The stage draws with Direct3D 12 on Windows,** and with Vulkan only where
  there's none. Games keep wgpu's own choice.
- **`backstage_share` makes the textures,** as on Linux: it asks Direct3D for
  one that can be shared, and gives it to wgpu. "Simultaneous access" lets the
  other process read it without a barrier of its own.
- **GPUs are named by their LUID.** The editor sends the one GTK draws with
  (`ShareD3d12`). The stage shares if it's on the same one, and copies
  otherwise, and says so in the log.
- **Handles need no socket.** The stage sends their numbers (`SharedD3d12`), and
  the editor takes each out of the stage's process (`DuplicateHandle`, which it
  may do to a process it started). Taking one closes it in the stage. So the
  stage never closes a handle itself, and a quick resize can't close one before
  the editor gets to it.
- **GTK moves to the fast GPU** by starting with `VK_LOADER_DRIVERS_SELECT`
  set to that GPU's driver, when Vulkan lists another first.
  The editor already starts itself again to set variables for GTK. If that
  crashes, it starts once more without, copying frames. (`VK_LOADER_VENDOR_ID_FILTER` made GTK
  crash.) The editor asks Vulkan which GPU it lists first, since that's what GTK
  takes, and gives the stage that one's LUID.
- **`backstage_show` opens the textures** and gives them to GTK, with
  `GdkD3D12TextureBuilder`.
- **The first frame is checked by drawing it.** Reading a texture back, as on
  Linux, goes through Direct3D, and GTK draws with Vulkan. So the editor also has
  GTK's renderer draw it, and copies unless both give the same picture, or if
  GTK doesn't draw with Vulkan.
- **The rest is as on Linux:** four textures a size, the stage waits for the
  GPU before it says a frame is ready, and `Release` gives a texture back.

### Option C on macOS (2026-12-30)
The stage draws into private IOSurface-backed Metal textures
(`backstage_share`), hands them off as Mach port send rights
(`backstage_protocol::mach_ports`), and the editor opens them via
`IOSurfaceLookupFromMachPort` and blits them on the GPU into an OpenGL
`GL_TEXTURE_2D` texture for `GdkGLTextureBuilder` (`backstage_show`). On by
default (`BACKSTAGE_FRAMES=copied` forces the ring).

**How it works:**
- **The stage creates four private IOSurfaces per size** (no
  `kIOSurfaceIsGlobal`) with `kIOSurfacePixelFormat = 'BGRA'` (4 bytes/pixel),
  wraps each as an `MTLPixelFormat::RGBA8Unorm` texture via
  `MTLDevice::newTextureWithDescriptor:iosurface:plane:`, and gives it to wgpu
  through `wgpu-hal`'s Metal backend.
- **Private Mach-port handoff (`backstage_protocol::mach_ports`).** At spawn
  time, the editor allocates a Mach receive port (queue limit 64, above
  `MACH_PORT_QLIMIT_DEFAULT = 5` so a burst of resizes doesn't stall the
  stage) and passes a child-specific send right to the stage via
  `posix_spawnattr_setexceptionports_np` on `EXC_MASK_RPC_ALERT` (never
  mutating the parent's task ports, so concurrent spawns in other threads
  cannot inherit it), without deprecated `bootstrap_register` or a launchd
  plist. The stage claims the send right on startup via
  `task_get_exception_ports` and clears `EXC_MASK_RPC_ALERT` so grandchildren
  don't inherit it. For each new generation, the stage creates Mach send rights
  with `IOSurfaceCreateMachPort` and sends them in one `mach_msg` out-of-line
  port descriptor (`MACH_MSG_OOL_PORTS_DESCRIPTOR`, `MACH_MSG_TYPE_COPY_SEND`),
  destroying any pseudo-received message on timeout/interrupt, then drops its
  own send rights and announces `ToTools::SharedIoSurface { generation, width,
  height, slots }`. The kernel keeps every in-flight IOSurface alive inside
  the queued Mach message even across rapid resizes. A port that can't be
  handed over never costs the stage: if spawning with one fails, the editor
  starts the stage without it, and a stage that finds none starts anyway;
  either way, frames are copied. The editor validates the
  received message (requiring `MACH_MSG_TYPE_PORT_SEND` and null reply/voucher
  ports, destroying unsupported messages via `mach_msg_destroy`), calls
  `IOSurfaceLookupFromMachPort`, and deallocates each Mach port right
  immediately (`mach_port_deallocate`).
- **The editor bridges OpenGL's rectangle-texture and BGRA quirks on the GPU.**
  On macOS 27, `CGLTexImageIOSurface2D` accepts only `GL_TEXTURE_RECTANGLE` and
  `GL_BGRA` / `GL_UNSIGNED_INT_8_8_8_8_REV`, while `GdkGLTextureBuilder` expects
  `GL_TEXTURE_2D`. A single fullscreen triangle pass on a shared `GdkGLContext`
  samples `sampler2DRect` with `.bgra` (restoring Metal's `RGBA8Unorm` channel
  order) into a `GL_RGBA8` `GL_TEXTURE_2D`, calls `glFinish()`, releases the
  stage slot right away (even after a post-draw error, so Metal never
  overwrites the IOSurface while OpenGL is still reading it), and hands the
  completed texture to `GdkGLTextureBuilder`.
- **The rest is as on Linux and Windows:** the stage waits for the GPU before
  announcing a frame, up to four `GL_TEXTURE_2D` destinations per size are
  pooled and reused so resizing doesn't reallocate a 33 MB 4K texture every
  frame, and the editor falls back to the ring automatically if sharing fails
  or GTK draws with Cairo. `BACKSTAGE_FRAMES=copied` forces the ring.

**Measured (Apple M5 Max, release, macOS 27.3.1, GTK 4.24.2, 60 frames after 10 warmup):**
- **Pixel equality (550×400, t=0):** `copied` vs `shared.download()` and
  `copied` vs `GskGLRenderer(shared)` both had `max_channel_diff=0` and
  `0/880000` mismatched bytes (exact RGBA order and orientation).
- **Editor texture + `GskGLRenderer::render_texture` time per frame**
  (stage wall time is capped at 16.67 ms / 60 fps):
  - `1280×720`: `copied` 2.52 ms (`0.01 + 2.51`) vs `shared` **1.36 ms** (`0.33 + 1.03`) — **1.85× faster**
  - `1920×1080`: `copied` 3.09 ms (`0.01 + 3.08`) vs `shared` **1.53 ms** (`0.25 + 1.28`) — **2.02× faster**
  - `3840×2160`: `copied` 4.22 ms (`0.01 + 4.21`) vs `shared` **3.25 ms** (`0.20 + 3.05`) — **1.30× faster**
    (before pooling `dst_tex`, 4K `tex/f` was 1.60 ms and total 4.11 ms, tied with copied;
    pooling cut `tex/f` by 8×).

### Transport (2026-12-11)
The link started as a Unix domain socket in the runtime directory. That
kept the editor off Windows (`std::os::unix`), and cost us socket files,
stale-socket sweeping, and keeping paths under macOS's 104-byte `sun_path`.
It is now **loopback TCP**, std-only and one code path everywhere
(`backstage_protocol::link`):
- The tools process listens on `127.0.0.1:0` (never another interface) and
  starts the stage with `--connect <addr>` and a random 128-bit token in
  `BACKSTAGE_STAGE_TOKEN` (the environment, unlike the command line, isn't
  visible to other users).
- Before any message, the stage writes the token's 16 raw bytes. The tools
  process drops connections without them and keeps waiting, so another
  local program can neither pose as the stage nor lock it out, and nothing
  is parsed from a peer that hasn't proved itself. Once the stage is in,
  the listener closes.
- Both ends set `TCP_NODELAY`. Messages, ordering, heartbeats, and "EOF
  means the other side is gone" are unchanged; frames still go through the
  shared-memory ring.
- Latency is unchanged: the probe measured a median of 1.3–1.4 ms on the
  RX 6800 both before and after the switch (that day's numbers; the earlier
  1.1 ms was measured on an older build).

**Rejected:**
- *The stage's stdin and stdout:* anything running in the stage (game code
  in future, or any crate it pulls in) that prints to stdout would corrupt
  the stream. Redirecting stdout at startup is easy on Unix but unreliable
  on Windows, where each C runtime keeps its own descriptor 1.
- *An extra inherited pipe:* `std` doesn't expose handle inheritance on
  Windows.
- *The `interprocess` crate* (Unix sockets, named pipes): a dependency, and
  macOS still needs a socket file with the path limit.

**Not for remote devices.** Testing on a Steam Deck, phone, or tablet means
running the *player* there, with its own debug link to the editor (movie
push, logs, input, inspection). That is a separate protocol; it can reuse
this framing and token handshake, but listening beyond loopback would need
real pairing and encryption. The stage link stays loopback-only: its frames
travel through shared memory.

## Consequences
- The tools process never links wgpu, the renderer, or the VM. It only
  speaks the protocol.
- The tools process doesn't need shape geometry. The timeline, library, and
  property panels work entirely on the document copy.
- The command-based document model and undo log are required from the start.
- Because on-stage editing lives in the engine, a different front end (web,
  another toolkit) could reuse it later.
