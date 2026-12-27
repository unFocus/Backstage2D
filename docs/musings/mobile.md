# Mobile and tablet platforms

**Status:** musing (2026-12-18). Nothing here is decided or scheduled. Web
findings are as of this date and go stale; recheck before acting on them.

The question: how feasible is it to port the game runtime (player and
games) and the editor to Android, iOS, and iPadOS?

## Summary

- **Runtime: feasible**, an estimated few weeks for a native player on
  both. The whole stack already targets Android and iOS; the work is the
  app lifecycle, asset loading, touch, and packaging.
- **Editor on iOS/iPadOS: not as built.** No GTK backend, no child
  processes, and a GPL/App Store conflict. An iPad pen app (drawing and
  relief) sharing the stage would be a new product needing its own ADR.
- **Editor on Android / Googlebook OS:** on **Googlebook OS** (laptops, not
  phones, though built on Android), **Apps Lab** runs a Debian 13 userspace
  on the host kernel with native Wayland and hardware GPU acceleration, so
  the Linux editor should run unported (`x86_64` or `aarch64`), if it's
  packaged for Debian 13's older glibc (see the roadmap's Flatpak step).
  Nobody has tried it yet. Googlebooks are a target; phones aren't. On phones,
  Android's built-in Linux Terminal (Debian on AVF) is gaining graphical
  Wayland support, and GTK's native Android backend (in tree since 4.17/4.18)
  remains a separate option later, with `gtk4-rs` and Relm4 on Android still
  untested.
- **GPUs:** high-end Android GPUs are comfortably strong enough for the
  full lit path. The risks are thermals, resolution, drivers, and the long
  tail of slower devices.
- **Cheapest first step:** the existing WebGPU web bundle
  (`scripts/build-web.sh`) on a phone. Chrome on Android has WebGPU, and
  Safari has it from iOS 26.

## Runtime (player and games)

The runtime's dependencies already support both platforms:

| Piece | Android | iOS / iPadOS |
|---|---|---|
| winit 0.30 | Yes (`android-activity`) | Yes (UIKit) |
| wgpu 30 | Vulkan | Metal |
| cpal 0.18 | AAudio | Core Audio |
| symphonia, skrifa, harfrust, flate2, lyon | Pure Rust | Pure Rust |

Runtime crates are `MIT OR Apache-2.0`, so licensing is no obstacle.
ADR 0009's release path (game code compiled by rustc) fits iOS: no
interpreter or JIT ships.

What a port needs:
1. **Entry points and packaging.** Android: a `cdylib` with `android_main`,
   and winit's `android-native-activity` or `game-activity` feature (the
   workspace builds winit with `default-features = false`, so add it for
   Android only). iOS: a static library in an Xcode wrapper. `cargo-apk`,
   `xbuild`, or `cargo-mobile2` can generate both.
2. **Lifecycle** (`crates/backstage_player/src/lib.rs`). Android destroys
   the surface when the app goes to the background: drop and rebuild the
   wgpu surface on `Suspended`/`Resumed`, and pause audio and the `Ticker`
   so it doesn't build up catch-up ticks.
3. **Assets.** Native builds read files with `std::fs::read`. Inside an
   APK they come through `AssetManager`; the iOS bundle works with
   `std::fs`. Embedding the movie or project in the binary avoids both.
4. **Input.** GR-31 maps one finger to the pointer. Mobile games need
   multi-touch and on-screen controls mapped to named actions. Also safe
   areas and orientation.
5. **CI.** Android NDK builds are cheap on the Linux runner; iOS needs macOS
   runners (more of the free allowance).

### iPadOS specifics
- The same universal app as iOS: no extra porting.
- Windows resize at any time (Split View, Slide Over, Stage Manager; iPadOS
  26 has resizable windows). The player already handles resizing.
- Keyboards, trackpads, and gamepads are common; winit reports them as
  keys and pointer, so physical-key actions carry over.
- M-series and recent A-series GPUs clear our baseline easily.

## Editor

### iOS and iPadOS
- **GTK 4 has no iOS/iPadOS backend.** The ~12,500 lines of tools UI
  would need replacing (revisits ADR 0001).
- **No child processes.** The stage split (ADR 0002) and the Test Movie
  player would have to run in-process. The protocol helps (loopback TCP
  becomes a channel, shared-memory frames a texture), but it gives up the
  split's crash isolation.
- The development-time game-code interpreter (ADR 0009) is a grey area
  under App Store rules (Swift Playgrounds is a precedent).
- **GPL-3.0 and the App Store conflict.** The CLA (ADR 0014) is what makes
  a commercially licensed store build possible.
- A phone doesn't suit the editor's UI. **An iPad with Pencil and keyboard
  does:** pressure, tilt, roll, and hover (M2 and later) fit ADR 0011's
  drawing and relief work well. The realistic shape is a pen-first drawing
  and relief app built on `backstage_core` and the stage (wgpu and winit,
  not GTK), syncing projects with the desktop editor. A new product, after
  the desktop drawing tools settle.

### Android and GTK's Android backend
Mouse-based Android is a real target now: Google's **Googlebook** laptops
(Android with ChromeOS desktop foundations, pre-orders from 2026-09-21)
run Android apps in free-form windows with mouse and keyboard, and phones
can drive a monitor (Android's desktop mode, Samsung DeX).

GTK's Android backend (GDK `gdk/android`, by "sp1rit"):
- Introduced in the 4.17 development cycle (released in 4.18), announced on
  the GTK blog in February 2025 as experimental. At that time: no GL
  renderer, broken text fields, gtk4-demo "mostly worked".
- Still developed: GNOME 51's developer notes (autumn 2026) list a port to
  Android SDK 36 and frame timing aligned to vsync with Choreographer. We
  build against GTK 4.24, so landed work is in versions we use.
- A third-party issue (2026-11-22) says GTK 4.22+ has GL rendering, input
  method work, and SDK 36 support, and libadwaita builds; it cites GTK MR
  !7555, optional Vulkan WSI in MR !10050, and libadwaita MR !1709.
  **Unverified** against GTK's own notes.
- APKs are built with **pixiewood** (github.com/sp1ritCS/gtk-android-builder),
  which carries patches to GLib and meson; GTK's CI builds gtk4-demo with it.
- **Rust is the weak spot.** The GTK blog (2025-10-23): "our new Android
  backend has an even more difficult time with rust than our other
  backends" (they keep a non-Rust librsvg branch for it). gtk4-rs issue
  #1997 reportedly has an Android build workaround. Nothing public found on
  gtk4-rs or Relm4 apps on Android, or on free-form window or mouse use.

The process split matters less here than on iOS: Android apps can run
helper executables shipped in their native library folder, and loopback
TCP works. Whether Googlebook OS allows the same is unknown.

Another route (updated 2026-12-27):
- **Googlebook OS's Apps Lab** (under Googlebook Labs): runs a Debian 13
  userspace directly on the host kernel (no VM/hypervisor), with native
  Wayland, hardware GPU acceleration, shared clipboard, and `.deb` / `apt`
  support matching the host CPU (`x86_64` on Intel models, `aarch64` on
  Snapdragon models). Googlebooks are laptops rather than mobile devices,
  but because they run Android underneath, Apps Lab means the Linux editor
  can target them unported—including ARM64 models—without needing GTK's
  experimental Android backend. Debian 13 has glibc 2.41, so a build from
  our Fedora 45 container won't start there: the plan is the Flatpak
  ([roadmap](../roadmap.md)).
- **Phones (Linux Terminal / AVF):** Android's built-in Linux Terminal
  (Debian in an AVF virtual machine) has gained graphical Wayland and
  virtio-GPU support on devices that allow unprotected VMs (including
  Exynos phones such as the Galaxy Z Flip 7, docked in DeX / desktop mode),
  giving a way to test `aarch64` Linux builds on a phone. Not a target, but
  it would be fun to see the editor run on a Z Flip 7 in desktop mode. It's
  Debian too, so the same glibc limit applies.

**Experiment that would settle the Rust question** (a day or two): a
one-window gtk4-rs + Relm4 app built with pixiewood, run in Android
Studio's desktop emulator.

## Mobile GPUs and our lit path

What `backstage_render` asks of the GPU today:
- **Default device limits and no extra features** (the player's
  `request_device` uses `Default::default()`): WebGPU's core set, designed
  to fit mobile GPUs. The web build already runs the lit samples within it.
- **No compute shaders.** The lit pipeline is render passes only: art,
  lighting, up to 8 bloom levels, final (`lit.rs`). `platforms.md`'s
  "compute shaders" is what we may assume, not what we use.
- **The art pass is the heavy one:** four targets (Rgba8, Rgba16Float ×2,
  Rgba8) at 4× MSAA, 24 bytes per sample (under WebGPU's 32-byte limit).
- **Tile-friendly already:** the multisampled targets are discarded after
  resolve (`StoreOp::Discard`), so on tile-based GPUs they never reach main
  memory. Except with a backdrop split, which stores all four multisampled
  targets and loads them again: the case to profile first on mobile.

Rough comparison (approximate, from memory, not measured):

| GPU | FP32 compute | Bandwidth |
|---|---|---|
| Intel UHD 620 (Yoga integrated) | ~0.4 TFLOPS | shared DDR4 |
| Vega 8 (our performance floor) | ~1.1 TFLOPS | ~38 GB/s shared |
| Steam Deck | ~1.6 TFLOPS | ~88 GB/s |
| Snapdragon 8 Elite / Gen 5 (Adreno 830/840) | ~3+ TFLOPS | ~80+ GB/s LPDDR5X |
| Dimensity 9400/9500 (Arm Immortalis) | similar class | similar |

Flagships at peak sit well above our floor and around or above the Steam
Deck. The risks:
1. **Thermals:** sustained performance can drop to about half of peak.
   Measure after 10 minutes, not the first frame.
2. **Resolution:** a 1440p phone has 4–5 MP, more than 1080p desktop, and
   lighting and bloom cost per pixel. Expect to render below native and
   scale up.
3. **Drivers:** Adreno is fairly reliable; Mali varies by maker; Tensor G5
   (Pixel 10) moved to Imagination PowerVR, with a weaker wgpu record. Test
   real devices from each vendor.
4. **Mid-range and budget devices** are several times slower, with older
   drivers: they'd need a cheaper mode (no MSAA, fewer bloom levels, lower
   internal resolution), in line with ADR 0010's render policies.

A Googlebook (laptop-class chip, better cooling, ~1080p screen) is easier
than a phone.

**Experiment that would replace the estimates:** `lit_vectors --bench`
with its stats overlay on one Snapdragon and one Mali phone.

## Sources
- GTK Development Blog: <https://blogs.gnome.org/gtk/>
- OSNews, GTK announces X11 deprecation, new Android backend (2025-02-03):
  <https://www.osnews.com/story/141670/gtk-announces-x11-deprecation-new-android-backend-and-much-more/>
- GNOME Discourse, How do we use the experimental android backend? (2025-05):
  <https://discourse.gnome.org/t/how-do-we-use-the-experimental-android-backend/28689>
- What's New for Developers in GNOME 51:
  <https://release.gnome.org/51/developers/index.html>
- Phoronix, GTK 4.22 Released: <https://www.phoronix.com/news/GTK-4.22-Released>
- ranote issue #1, GTK Android adoption spike (2026-11-22):
  <https://github.com/mndckr/ranote/issues/1>
- Android Developers, Land your apps on Googlebook:
  <https://developer.android.com/blog/posts/land-your-apps-on-googlebook-with-adaptive-development>
- Google, Googlebook pre-order:
  <https://blog.google/products-and-platforms/devices/googlebook/pre-order-googlebook/>
