//! Where frames are drawn, and how they reach the editor (ADR 0002): copied
//! through the shared-memory ring, or in textures that both processes open.

use anyhow::Result;
use backstage_protocol::{FRAME_SLOTS, FrameRing, ToTools};
use backstage_render::{Frame, HeadlessGpu, OffscreenTarget, Renderer};
use std::path::PathBuf;

/// What frames of one size are drawn into. Recreated on every resize.
pub enum Target {
    Ring(Box<Ring>),
    #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
    Shared(shared::Pool),
}

impl Target {
    /// Shared textures if `sharing` has them, or else a ring, with the reason
    /// if they were asked for.
    pub fn new(
        device: &wgpu::Device,
        size: (u32, u32),
        generation: u64,
        sharing: &mut Sharing,
    ) -> Result<(Self, Option<String>)> {
        let problem = match sharing.target(device, size, generation) {
            Ok(Some(target)) => return Ok((target, None)),
            Ok(None) => None,
            Err(why) => Some(why),
        };
        Ok((Self::Ring(Box::new(Ring::new(device, size, generation)?)), problem))
    }

    pub fn generation(&self) -> u64 {
        match self {
            Self::Ring(ring) => ring.generation,
            #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
            Self::Shared(pool) => pool.generation,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Ring(ring) => ring.offscreen.size(),
            #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
            Self::Shared(pool) => pool.size,
        }
    }

    /// Tells the editor where these frames will be.
    pub fn announcement(&self) -> ToTools {
        match self {
            Self::Ring(ring) => ring.announcement(),
            #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
            Self::Shared(pool) => pool.announcement(),
        }
    }

    /// Where frame `seq` can go. `None` while the editor uses every texture.
    pub fn free_slot(&self, seq: u64) -> Option<u32> {
        match self {
            // The ring drops a frame that is overwritten while it's read.
            Self::Ring(_) => Some((seq % FRAME_SLOTS as u64) as u32),
            #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
            Self::Shared(pool) => pool.free_slot(),
        }
    }

    /// The editor is done with the frame in `slot`.
    #[cfg_attr(not(any(target_os = "linux", windows, target_os = "macos")), allow(unused_variables))]
    pub fn release(&mut self, slot: u32) {
        match self {
            Self::Ring(_) => {}
            #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
            Self::Shared(pool) => pool.release(slot),
        }
    }

    /// Draws `frame` into `slot`, and returns once the editor may read it.
    pub fn draw(
        &mut self,
        gpu: &HeadlessGpu,
        renderer: &mut Renderer,
        frame: &Frame,
        slot: u32,
        seq: u64,
    ) -> Result<()> {
        match self {
            Self::Ring(ring) => ring.draw(gpu, renderer, frame, slot, seq),
            #[cfg(any(target_os = "linux", windows, target_os = "macos"))]
            Self::Shared(pool) => pool.draw(gpu, renderer, frame, slot),
        }
    }
}

/// The offscreen target plus the shared-memory ring its frames are
/// published through.
pub struct Ring {
    generation: u64,
    offscreen: OffscreenTarget,
    ring: FrameRing,
    path: PathBuf,
}

impl Ring {
    fn new(device: &wgpu::Device, size: (u32, u32), generation: u64) -> Result<Self> {
        let offscreen = OffscreenTarget::new(device, size);
        let dir = backstage_protocol::runtime_dir()?;
        let path = dir.join(format!("stage-{}-{generation}.frames", std::process::id()));
        let ring = FrameRing::create(&path, offscreen.stride(), size.1)?;
        Ok(Self { generation, offscreen, ring, path })
    }

    fn announcement(&self) -> ToTools {
        let (width, height) = self.offscreen.size();
        let path = self.path.display().to_string();
        ToTools::Surface { generation: self.generation, path, width, height, stride: self.offscreen.stride() }
    }

    fn draw(
        &mut self,
        gpu: &HeadlessGpu,
        renderer: &mut Renderer,
        frame: &Frame,
        slot: u32,
        seq: u64,
    ) -> Result<()> {
        let ring = &mut self.ring;
        self.offscreen
            .render_and_read(gpu, renderer, frame, |pixels| ring.write(slot, seq, pixels))
            .map_err(|e| anyhow::anyhow!("rendering frame: {e}"))
    }
}

impl Drop for Ring {
    /// Unlinks the ring file. Tools keeps any mapping it already has, so an
    /// in-flight frame from the previous generation still reads correctly.
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
pub use shared::Sharing;

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod shared;

/// No shared textures here yet.
#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
#[derive(Default)]
pub struct Sharing {
    asked: bool,
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
impl Sharing {
    pub fn new(_on: bool) -> Result<Self> {
        Ok(Self::default())
    }

    pub fn offer(&mut self, modifiers: Vec<u64>) {
        self.asked = !modifiers.is_empty();
    }

    pub fn offer_d3d12(&mut self, _adapter: u64) {
        self.asked = true;
    }

    pub fn offer_iosurface(&mut self) {
        self.asked = true;
    }

    pub fn ack_iosurface(&mut self, _generation: u64) {}

    fn target(
        &mut self,
        _device: &wgpu::Device,
        _size: (u32, u32),
        _generation: u64,
    ) -> Result<Option<Target>, String> {
        if std::mem::take(&mut self.asked) {
            return Err("sharing them isn't built for this system yet".into());
        }
        Ok(None)
    }
}
