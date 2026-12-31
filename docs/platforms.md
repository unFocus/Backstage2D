# Platform support

Backstage2D targets modern systems only. There are no legacy fallbacks in
the editor.

| Platform | Editor | Player | Notes |
|---|---|---|---|
| Linux, **Wayland** (KDE Plasma 6, GNOME 46+) | **Primary, first** | Yes | No X11 support. XWayland isn't a goal. `x86_64` today; `aarch64` planned with packaging (ARM laptops). Googlebooks are a planned target on both, through Apps Lab (Debian 13), once the [Flatpak](roadmap.md) or a build for its older glibc runs there. |
| macOS (current and previous major version) | Yes | Yes | Metal through wgpu; GTK 4 native macOS backend. Headless `cage` smoke tests and lavapipe golden pixel diffs remain Linux-only. |
| Windows 11 | Yes | Yes | Editor, stage, player, runtime crates, and games build natively with MSVC ([dev setup](dev-setup.md#windows-11)); GTK 4 is built with `gvsbuild` and bundled by `scripts/bundle-windows.ps1`; wgpu picks Vulkan or DX12 (with DX12 WARP for software-adapter tests). Headless `cage` smoke tests and lavapipe golden pixel diffs remain Linux-only. |
| Web (WebGPU) | No | Yes | Player and compiled Rust games (`wasm32-unknown-unknown`, WebGPU only — no WebGL2 fallback). WAV, Ogg Opus (safe, pure-Rust `symphonia-opus`), Ogg Vorbis (Symphonia), synths, and songs all play over Web Audio (ADR 0012). |
| X11, Windows 10, older macOS | No | Not planned | |
| Android, iOS, iPadOS | No | Not planned | Explored in [musings/mobile.md](musings/mobile.md). |

## What this lets us assume
- Vulkan 1.3 / Metal 3 / DX12-class GPUs. We can require compute shaders.
- **On Windows, games and the stage draw with Direct3D 12,** and with Vulkan
  only where Direct3D has no GPU (`backstage_render::backends`; Kevin,
  2026-12-30), so that a game looks the same published as in the editor. On the
  Yoga, Intel's Vulkan driver (31.0.101.2140) also crashes our games, and
  Direct3D 12 works on that GPU in the stage. The cost: on its GTX 1050 the brick
  breaker ran at about 200 frames a second with no limit, against 268 with
  Vulkan. Both hold 60.
- Wayland protocols: `xdg-shell`, `linux-dmabuf`, fractional scaling,
  `xdg-foreign` (both KWin and Mutter support it).
- DMA-BUF texture sharing on Linux, IOSurface on macOS, and DXGI shared
  handles on Windows are all available. This makes zero-copy stage
  frames possible (ADR 0002 option C).
- Consistent HiDPI and fractional scaling in every layer.

## Test hardware
The machines we can test on, run by hand. Performance targets and pen tests
name a machine from this list.

| Machine | GPU | CPU, memory | OS | Role |
|---|---|---|---|---|
| Main PC | Radeon RX 6800 (16 GB) | Ryzen 7 5700X, 32 GB | Bazzite, KDE (newest HDR) | Development; the fast end |
| 2018 15" Lenovo Yoga, 4K screen | GeForce GTX 1050 (2 GB), and Intel UHD 620 integrated | Core i5-8250U, 16 GB | Bazzite's NVIDIA image (desktop, no Gaming Mode), GNOME | **Pen and touch**; a weak integrated GPU (`--low-power`); memory at 4K. ADR 0010's experiment numbers come from it |
| Ryzen laptop | Radeon Vega 8 integrated (shared memory) | Ryzen 5 2500U, 8 GB | Bazzite, GNOME | **Pen and touch**; probably the slowest GPU: the performance floor |
| Older PC | Radeon RX 580 (8 GB) | Ryzen 5 2600 | Bazzite | A mid-range discrete GPU from 2017 |
| Steam Deck | Van Gogh (RDNA 2) integrated | 16 GB shared | SteamOS | The player at 1280×800 with a gamepad; a likely performance target |
| MacBook Pro (M5) | Apple M5 | | macOS | The macOS player and editor (Metal) |
| Borrowed laptop | GeForce RTX 2080 Super (mobile) | | | Occasional: a second NVIDIA generation |
| Borrowed laptop | GeForce RTX 3080 (mobile) | | | Occasional: a recent NVIDIA laptop |

Not a target: a Radeon HD 4850 (512 MB). It predates Vulkan, so it's below
the Vulkan 1.3 floor above.

### Checking a pen
Off-screen tablets (Wacom, etc.) and on-screen pen digitizers use the same OS
tablet APIs GTK 4 reads (`zwp_tablet_v2` on Wayland, Cocoa on macOS, and
Windows Ink on Windows 11 — Windows testers need Windows Ink enabled in their
tablet driver).

To see whether a pen reports pressure and tilt on Linux, run
`scripts/pen-check.sh` on the machine. It reads the kernel's list of input
devices and needs no root.

The pen is usually the line naming a pen, a stylus, Wacom, or ELAN. The
digitizer can claim tilt that a given pen doesn't send, so check it live as
well, by tilting the pen while watching the values:
- **Krita** (Flathub): Settings → Configure Krita → Tablet settings → Tablet
  Tester shows pressure and tilt as the pen moves.
- `sudo libinput debug-events` (if installed): tablet tool events print
  `tilt: x/y` when the pen sends it.

| Machine | Pen | Pressure | Tilt |
|---|---|---|---|
| Yoga | | not yet checked | not yet checked |
| Ryzen laptop | | not yet checked | not yet checked |
