//! Shared textures on macOS: private IOSurface-backed Metal textures whose
//! Mach send rights are transferred over the inherited Mach channel.

use super::*;
use backstage_protocol::mach_ports;

const _: () = assert!(SLOTS as usize <= mach_ports::MAX_PORTS);

/// How IOSurface Mach ports get to the editor, and whether it asked for them.
#[derive(Default)]
pub struct Sharing {
    channel: Option<mach_ports::Sender>,
    asked: bool,
}

impl Sharing {
    /// `on` if the editor handed us a Mach send right at spawn time. If it
    /// didn't arrive, frames are copied, and `target` tells the editor why.
    pub fn new(on: bool) -> Result<Self> {
        let channel = on.then(mach_ports::take_inherited).and_then(|port| {
            port.inspect_err(|e| eprintln!("backstage_stage: no Mach port for shared frames: {e}")).ok()
        });
        Ok(Self { channel, asked: false })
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
        let channel = self.channel.as_ref().ok_or("no Mach port from the editor to share them over")?;
        let create = |_| backstage_share::create(device, size);
        let shared = (0..SLOTS).map(create).collect::<Result<Vec<SharedTexture>, String>>()?;
        let (textures, ports): (Vec<_>, Vec<_>) = shared.into_iter().map(|s| (s.texture, s.port)).unzip();
        channel.send(generation, &ports).map_err(|e| format!("sending shared textures: {e}"))?;
        // `ports` drops here, releasing our send rights; the kernel keeps the
        // in-flight IOSurfaces alive in the queued Mach message until the
        // editor looks them up.
        self.asked = true;
        let announcement =
            ToTools::SharedIoSurface { generation, width: size.0, height: size.1, slots: SLOTS };
        Ok(Some(Target::Shared(Pool::new(size, generation, textures, announcement))))
    }
}

/// Nothing to do before the editor reads a texture: `Pool::draw` waits for
/// Metal to finish committing and completing the command buffer.
pub fn hand_over(_encoder: &mut wgpu::CommandEncoder, _texture: &wgpu::Texture) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// A lost Mach port costs the shared textures, not the stage.
    #[test]
    fn starts_without_the_mach_port_it_was_promised() {
        let sharing = Sharing::new(true).expect("the stage starts anyway");
        assert!(sharing.channel.is_none());
    }
}
