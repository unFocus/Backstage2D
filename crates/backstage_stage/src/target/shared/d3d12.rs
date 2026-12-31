//! Shared textures on Windows: Direct3D 12 handles, which the editor takes out
//! of this process.

use super::*;
use std::os::windows::io::IntoRawHandle;

pub use backstage_share::hand_over;

/// The GPU whose textures the editor can read, by its LUID.
#[derive(Default)]
pub struct Sharing {
    /// `None` to use the ring.
    adapter: Option<u64>,
}

impl Sharing {
    /// `_on`: Linux's socket.
    pub fn new(_on: bool) -> Result<Self> {
        Ok(Self::default())
    }

    /// Linux's way, but with nothing to offer it ends sharing here too.
    pub fn offer(&mut self, _modifiers: Vec<u64>) {
        self.adapter = None;
    }

    pub fn offer_d3d12(&mut self, adapter: u64) {
        self.adapter = Some(adapter);
    }

    /// macOS's way.
    pub fn offer_iosurface(&mut self) {
        self.adapter = None;
    }

    /// macOS's way.
    pub fn ack_iosurface(&mut self, _generation: u64) {}

    /// `None` if the editor didn't ask for sharing. After a failure,
    /// that's until it asks again.
    pub fn target(
        &mut self,
        device: &wgpu::Device,
        size: (u32, u32),
        generation: u64,
    ) -> Result<Option<Target>, String> {
        let Some(adapter) = self.adapter.take() else { return Ok(None) };
        let create = |_| backstage_share::create(device, size, adapter);
        let shared = (0..SLOTS).map(create).collect::<Result<Vec<SharedTexture>, String>>()?;
        self.adapter = Some(adapter);
        // From here on the handles are the editor's to close: if we did, it
        // could come too late for a texture that a resize has replaced.
        let (textures, handles) = shared
            .into_iter()
            .map(|s| (s.texture, s.handle.into_raw_handle() as u64))
            .unzip::<_, _, Vec<_>, _>();
        let announcement = ToTools::SharedD3d12 { generation, width: size.0, height: size.1, handles };
        Ok(Some(Target::Shared(Pool::new(size, generation, textures, announcement))))
    }
}
