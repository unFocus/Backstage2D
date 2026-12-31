//! Textures that both processes open, drawn into in turn. How they reach the
//! editor differs by system: `os`.

use super::*;
use anyhow::Context;
use backstage_share::SharedTexture;

#[cfg(windows)]
mod d3d12;
#[cfg(target_os = "linux")]
mod dmabuf;
#[cfg(target_os = "macos")]
mod iosurface;

#[cfg(windows)]
use d3d12 as os;
#[cfg(target_os = "linux")]
use dmabuf as os;
#[cfg(target_os = "macos")]
use iosurface as os;

pub use os::Sharing;

/// One on screen, one on its way there, one being drawn, and one spare,
/// since GTK can hold on to a frame for a moment after the next one shows.
const SLOTS: u32 = 4;
const _: () = assert!(matches!(backstage_render::OFFSCREEN_FORMAT, wgpu::TextureFormat::Rgba8Unorm));

/// Textures drawn into in turn.
pub struct Pool {
    pub generation: u64,
    pub size: (u32, u32),
    slots: Vec<Slot>,
    announcement: ToTools,
    #[cfg(target_os = "macos")]
    _surfaces: Vec<backstage_share::OwnedIoSurface>,
}

struct Slot {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// The editor may be reading it.
    used: bool,
}

impl Pool {
    /// `textures` are announced to the editor by `announcement`.
    #[cfg(not(target_os = "macos"))]
    fn new(
        size: (u32, u32),
        generation: u64,
        textures: impl IntoIterator<Item = wgpu::Texture>,
        announcement: ToTools,
    ) -> Self {
        let slot = |texture: wgpu::Texture| {
            let view = texture.create_view(&Default::default());
            Slot { texture, view, used: false }
        };
        Self { generation, size, slots: textures.into_iter().map(slot).collect(), announcement }
    }

    /// `textures` are announced to the editor by `announcement`, keeping their
    /// backing IOSurfaces alive for the life of this pool.
    #[cfg(target_os = "macos")]
    fn new(
        size: (u32, u32),
        generation: u64,
        textures: impl IntoIterator<Item = wgpu::Texture>,
        surfaces: Vec<backstage_share::OwnedIoSurface>,
        announcement: ToTools,
    ) -> Self {
        let slot = |texture: wgpu::Texture| {
            let view = texture.create_view(&Default::default());
            Slot { texture, view, used: false }
        };
        Self {
            generation,
            size,
            slots: textures.into_iter().map(slot).collect(),
            announcement,
            _surfaces: surfaces,
        }
    }

    pub fn announcement(&self) -> ToTools {
        self.announcement.clone()
    }

    pub fn free_slot(&self) -> Option<u32> {
        self.slots.iter().position(|slot| !slot.used).map(|i| i as u32)
    }

    pub fn release(&mut self, slot: u32) {
        if let Some(slot) = self.slots.get_mut(slot as usize) {
            slot.used = false;
        }
    }

    pub fn draw(
        &mut self,
        gpu: &HeadlessGpu,
        renderer: &mut Renderer,
        frame: &Frame,
        slot: u32,
    ) -> Result<()> {
        let slot = &mut self.slots[slot as usize];
        let mut encoder = gpu.device.create_command_encoder(&Default::default());
        renderer.render(&gpu.device, &gpu.queue, &mut encoder, &slot.view, self.size, frame);
        os::hand_over(&mut encoder, &slot.texture);
        gpu.queue.submit([encoder.finish()]);
        // The editor reads it as soon as it hears of it.
        gpu.device.poll(wgpu::PollType::wait_indefinitely()).context("waiting for the GPU")?;
        slot.used = true;
        Ok(())
    }
}
