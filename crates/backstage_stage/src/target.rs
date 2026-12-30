//! Where frames are drawn, and how they reach the editor (ADR 0002): copied
//! through the shared-memory ring, or in textures that both processes open.

use anyhow::Result;
use backstage_protocol::{FRAME_SLOTS, FrameRing, ToTools};
use backstage_render::{Frame, HeadlessGpu, OffscreenTarget, Renderer};
use std::path::PathBuf;

/// What frames of one size are drawn into. Recreated on every resize.
pub enum Target {
    Ring(Box<Ring>),
    #[cfg(target_os = "linux")]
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
            #[cfg(target_os = "linux")]
            Self::Shared(pool) => pool.generation,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Self::Ring(ring) => ring.offscreen.size(),
            #[cfg(target_os = "linux")]
            Self::Shared(pool) => pool.size,
        }
    }

    /// Tells the editor where these frames will be.
    pub fn announcement(&self) -> ToTools {
        match self {
            Self::Ring(ring) => ring.announcement(),
            #[cfg(target_os = "linux")]
            Self::Shared(pool) => pool.announcement(),
        }
    }

    /// Where frame `seq` can go. `None` while the editor uses every texture.
    pub fn free_slot(&self, seq: u64) -> Option<u32> {
        match self {
            // The ring drops a frame that is overwritten while it's read.
            Self::Ring(_) => Some((seq % FRAME_SLOTS as u64) as u32),
            #[cfg(target_os = "linux")]
            Self::Shared(pool) => pool.free_slot(),
        }
    }

    /// The editor is done with the frame in `slot`.
    #[cfg_attr(not(target_os = "linux"), allow(unused_variables))]
    pub fn release(&mut self, slot: u32) {
        match self {
            Self::Ring(_) => {}
            #[cfg(target_os = "linux")]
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
            #[cfg(target_os = "linux")]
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

#[cfg(target_os = "linux")]
pub use shared::Sharing;

#[cfg(target_os = "linux")]
mod shared {
    use super::*;
    use anyhow::Context;
    use backstage_protocol::fds;
    use backstage_share::SharedTexture;
    use std::os::fd::{AsFd, OwnedFd};

    /// One on screen, one on its way there, one being drawn, and one spare,
    /// since GTK can hold on to a frame for a moment after the next one shows.
    const SLOTS: u32 = 4;
    const _: () = assert!(SLOTS as usize <= fds::MAX_FDS);
    const _: () = assert!(matches!(backstage_render::OFFSCREEN_FORMAT, wgpu::TextureFormat::Rgba8Unorm));

    /// How textures get to the editor, and the layouts it can read.
    #[derive(Default)]
    pub struct Sharing {
        socket: Option<OwnedFd>,
        /// Empty to use the ring.
        modifiers: Vec<u64>,
    }

    impl Sharing {
        /// `on` if the editor gave us the socket for them as standard input.
        pub fn new(on: bool) -> Result<Self> {
            let stdin = std::io::stdin();
            let socket = on.then(|| stdin.as_fd().try_clone_to_owned()).transpose();
            Ok(Self { socket: socket.context("the socket for shared frames")?, modifiers: Vec::new() })
        }

        pub fn offer(&mut self, modifiers: Vec<u64>) {
            self.modifiers = modifiers;
        }

        /// `None` if the editor didn't ask for sharing. After a failure,
        /// that's until it asks again.
        pub fn target(
            &mut self,
            device: &wgpu::Device,
            size: (u32, u32),
            generation: u64,
        ) -> Result<Option<Target>, String> {
            let modifiers = std::mem::take(&mut self.modifiers);
            if modifiers.is_empty() {
                return Ok(None);
            }
            let socket = self.socket.as_ref().ok_or("the editor gave no socket to share them over")?;
            let pool = Pool::new(device, size, generation, &modifiers)?;
            let fds: Vec<_> = pool.slots.iter().map(|slot| &slot.shared.fd).collect();
            fds::send(socket, generation, &fds).map_err(|e| format!("sending shared textures: {e}"))?;
            self.modifiers = modifiers;
            Ok(Some(Target::Shared(pool)))
        }
    }

    /// Textures drawn into in turn.
    pub struct Pool {
        pub generation: u64,
        pub size: (u32, u32),
        slots: Vec<Slot>,
    }

    struct Slot {
        shared: SharedTexture,
        view: wgpu::TextureView,
        /// The editor may be reading it.
        used: bool,
    }

    impl Pool {
        fn new(
            device: &wgpu::Device,
            size: (u32, u32),
            generation: u64,
            modifiers: &[u64],
        ) -> Result<Self, String> {
            let slot = |_| {
                let shared = backstage_share::create(device, size, modifiers)?;
                let view = shared.texture.create_view(&Default::default());
                Ok(Slot { shared, view, used: false })
            };
            let slots = (0..SLOTS).map(slot).collect::<Result<Vec<_>, String>>()?;
            // Announced once for them all.
            let layout = |slot: &Slot| (slot.shared.modifier, slot.shared.plane);
            if slots.iter().any(|slot| layout(slot) != layout(&slots[0])) {
                return Err("the GPU laid out equal textures differently".into());
            }
            Ok(Self { generation, size, slots })
        }

        pub fn announcement(&self) -> ToTools {
            let SharedTexture { modifier, plane, .. } = &self.slots[0].shared;
            ToTools::Shared {
                generation: self.generation,
                width: self.size.0,
                height: self.size.1,
                slots: SLOTS,
                modifier: *modifier,
                offset: plane.offset,
                stride: plane.stride,
            }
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
            gpu.queue.submit([encoder.finish()]);
            // The editor reads it as soon as it hears of it.
            gpu.device.poll(wgpu::PollType::wait_indefinitely()).context("waiting for the GPU")?;
            slot.used = true;
            Ok(())
        }
    }
}

/// No shared textures here yet.
#[cfg(not(target_os = "linux"))]
#[derive(Default)]
pub struct Sharing {
    asked: bool,
}

#[cfg(not(target_os = "linux"))]
impl Sharing {
    pub fn new(_on: bool) -> Result<Self> {
        Ok(Self::default())
    }

    pub fn offer(&mut self, modifiers: Vec<u64>) {
        self.asked = !modifiers.is_empty();
    }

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
