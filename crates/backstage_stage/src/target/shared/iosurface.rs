//! Shared textures on macOS: IOSurface-backed Metal textures, looked up in
//! the editor by their global IOSurface IDs.

use super::*;

/// Whether the editor asked for shared IOSurface textures.
#[derive(Default)]
pub struct Sharing {
    asked: bool,
}

impl Sharing {
    /// `_on`: Linux's socket.
    pub fn new(_on: bool) -> Result<Self> {
        Ok(Self::default())
    }

    /// Linux's way, but with nothing to offer it ends sharing here too.
    pub fn offer(&mut self, _modifiers: Vec<u64>) {
        self.asked = false;
    }

    /// Windows' way.
    pub fn offer_d3d12(&mut self, _adapter: u64) {
        self.asked = false;
    }

    pub fn offer_iosurface(&mut self) {
        self.asked = true;
    }

    /// `None` if the editor didn't ask for sharing. After a failure,
    /// that's until it asks again.
    pub fn target(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        generation: u64,
    ) -> Result<Option<Target>, String> {
        if !std::mem::take(&mut self.asked) {
            return Ok(None);
        }
        let create = |_| backstage_share::create(device, size);
        let shared = (0..SLOTS).map(create).collect::<Result<Vec<SharedTexture>, String>>()?;
        self.asked = true;
        let ids: Vec<u32> = shared.iter().map(|s| s.surface.id).collect();
        let (textures, surfaces): (Vec<_>, Vec<_>) =
            shared.into_iter().map(|s| (s.texture, s.surface)).unzip();
        let announcement = ToTools::SharedIoSurface { generation, width: size.0, height: size.1, ids };
        Ok(Some(Target::Shared(Pool::new(size, generation, textures, surfaces, announcement))))
    }
}

/// Nothing to do before the editor reads a texture: `Pool::draw` waits for
/// Metal to finish committing and completing the command buffer.
pub fn hand_over(_encoder: &mut wgpu::CommandEncoder, _texture: &wgpu::Texture) {}
