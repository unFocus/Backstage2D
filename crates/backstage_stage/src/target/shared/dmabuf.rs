//! Shared textures on Linux: DMA-BUF descriptors, sent over a socket.

use super::*;
use backstage_protocol::fds;
use std::os::fd::{AsFd, OwnedFd};

const _: () = assert!(SLOTS as usize <= fds::MAX_FDS);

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

    /// Windows' way.
    pub fn offer_d3d12(&mut self, _adapter: u64) {
        self.modifiers.clear();
    }

    /// macOS's way.
    pub fn offer_iosurface(&mut self) {
        self.modifiers.clear();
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
        let modifiers = std::mem::take(&mut self.modifiers);
        if modifiers.is_empty() {
            return Ok(None);
        }
        let socket = self.socket.as_ref().ok_or("the editor gave no socket to share them over")?;
        let create = |_| backstage_share::create(device, size, &modifiers);
        let shared = (0..SLOTS).map(create).collect::<Result<Vec<SharedTexture>, String>>()?;
        // Announced once for them all.
        let SharedTexture { modifier, plane, .. } = shared[0];
        if shared.iter().any(|other| (other.modifier, other.plane) != (modifier, plane)) {
            return Err("the GPU laid out equal textures differently".into());
        }
        let fds: Vec<_> = shared.iter().map(|texture| &texture.fd).collect();
        fds::send(socket, generation, &fds).map_err(|e| format!("sending shared textures: {e}"))?;
        self.modifiers = modifiers;
        let announcement = ToTools::Shared {
            generation,
            width: size.0,
            height: size.1,
            slots: SLOTS,
            modifier,
            offset: plane.offset,
            stride: plane.stride,
        };
        let textures = shared.into_iter().map(|shared| shared.texture);
        Ok(Some(Target::Shared(Pool::new(size, generation, textures, announcement))))
    }
}

/// Nothing to do before the editor reads a texture.
pub fn hand_over(_encoder: &mut wgpu::CommandEncoder, _texture: &wgpu::Texture) {}
