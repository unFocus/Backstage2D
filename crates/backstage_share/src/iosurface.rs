//! Metal textures backed by an IOSurface that another process can look up by
//! its ID.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_core_foundation::{
    CFBoolean, CFDictionary, CFMutableDictionary, CFNumber, CFRetained, CFString, CFType,
};
use objc2_io_surface::{
    IOSurfaceRef, kIOSurfaceBytesPerElement, kIOSurfaceHeight, kIOSurfacePixelFormat, kIOSurfaceWidth,
};
use objc2_metal::{
    MTLDevice, MTLPixelFormat, MTLResourceOptions, MTLTextureDescriptor, MTLTextureType, MTLTextureUsage,
};

/// The format of every shared texture: one byte each of red, green, blue, and
/// alpha, in that order.
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The largest side we allow for a shared texture (matches Metal's Apple GPU
/// 2D texture limit).
const LARGEST: u32 = 16384;

/// A FourCC pixel format for 32-bit BGRA (`'BGRA'`), which OpenGL's
/// `CGLTexImageIOSurface2D` accepts on macOS.
const PIXEL_FORMAT_BGRA: i32 = i32::from_be_bytes(*b"BGRA");

/// Keeps an [`IOSurfaceRef`] alive for as long as the stage may announce or
/// draw into it.
#[derive(Debug, Clone)]
pub struct OwnedIoSurface {
    /// Kept alive so the kernel doesn't reclaim the surface while announced.
    #[allow(dead_code)]
    surface: CFRetained<IOSurfaceRef>,
    /// The surface's system-wide ID, passed to the editor.
    pub id: u32,
}

// SAFETY: `IOSurfaceRef` is a kernel-backed immutable handle safe to move and
// share across threads (CoreFoundation retain/release are atomic).
unsafe impl Send for OwnedIoSurface {}
unsafe impl Sync for OwnedIoSurface {}

/// A texture to draw into, and what another process needs to show it.
#[derive(Debug)]
pub struct SharedTexture {
    /// Can only be drawn into, as a render target.
    pub texture: wgpu::Texture,
    /// The backing IOSurface, kept alive while the stage owns this slot.
    pub surface: OwnedIoSurface,
}

/// Makes an IOSurface-backed Metal texture wrapped for `device`. The error says
/// why it can't be created, for the log.
///
/// The other process must not read it before the GPU has finished drawing, and
/// nothing here makes it wait: do that before telling it.
pub fn create(device: &wgpu::Device, (width, height): (u32, u32)) -> Result<SharedTexture, String> {
    if !(1..=LARGEST).contains(&width) || !(1..=LARGEST).contains(&height) {
        return Err(format!("a shared texture can't be {width}x{height}"));
    }
    let mtl_device = raw(device)?;
    let surface = create_surface(width, height)?;
    let id = surface.id();

    // SAFETY: `MTLTextureDescriptor` is a plain value-like builder object.
    let desc = unsafe {
        let desc = MTLTextureDescriptor::texture2DDescriptorWithPixelFormat_width_height_mipmapped(
            MTLPixelFormat::RGBA8Unorm,
            width as usize,
            height as usize,
            false,
        );
        desc.setTextureType(MTLTextureType::Type2D);
        desc.setUsage(MTLTextureUsage::RenderTarget);
        desc.setResourceOptions(MTLResourceOptions::StorageModeShared);
        desc
    };

    let mtl_texture = mtl_device
        .newTextureWithDescriptor_iosurface_plane(&desc, &surface, 0)
        .ok_or_else(|| format!("Metal refused a {width}x{height} IOSurface texture"))?;

    let wgpu_desc = wgpu::TextureDescriptor {
        label: Some("shared frame"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    };
    let copy_size = wgpu::hal::CopyExtent { width, height, depth: 1 };
    // SAFETY: `mtl_texture` was just created on `mtl_device` as a 2D, 1-layer,
    // 1-mip, 1-sample `RGBA8Unorm` texture with `RenderTarget` usage backed by
    // the freshly zeroed IOSurface.
    let texture = unsafe {
        let raw_tex = wgpu::hal::metal::Device::texture_from_raw(
            mtl_texture,
            FORMAT,
            MTLTextureType::Type2D,
            1,
            1,
            copy_size,
            None,
        );
        device.create_texture_from_hal::<wgpu::hal::api::Metal>(
            raw_tex,
            &wgpu_desc,
            wgpu::TextureUses::COLOR_TARGET,
        )
    };
    Ok(SharedTexture { texture, surface: OwnedIoSurface { surface, id } })
}

fn create_surface(width: u32, height: u32) -> Result<CFRetained<IOSurfaceRef>, String> {
    let dict = CFMutableDictionary::<CFString, CFType>::with_capacity(5);
    let w = CFNumber::new_i32(width as i32);
    let h = CFNumber::new_i32(height as i32);
    let bpe = CFNumber::new_i32(4);
    let fmt = CFNumber::new_i32(PIXEL_FORMAT_BGRA);
    let global = CFBoolean::new(true);

    // SAFETY: each key is a static `CFString` constant from IOSurface and each
    // value is the CoreFoundation type IOSurface expects for that key.
    // `kIOSurfaceIsGlobal` is deprecated in favor of Mach ports, but our stage
    // link is loopback TCP with no Mach bootstrap service.
    unsafe {
        dict.set(kIOSurfaceWidth, w.as_ref());
        dict.set(kIOSurfaceHeight, h.as_ref());
        dict.set(kIOSurfaceBytesPerElement, bpe.as_ref());
        dict.set(kIOSurfacePixelFormat, fmt.as_ref());
        #[allow(deprecated)]
        dict.set(objc2_io_surface::kIOSurfaceIsGlobal, global.as_ref());
    }
    let dict_ref: &CFDictionary<CFString, CFType> = dict.as_ref();
    // SAFETY: `dict_ref` contains valid IOSurface creation keys and values.
    unsafe { IOSurfaceRef::new(dict_ref.as_opaque()) }
        .ok_or_else(|| format!("IOSurfaceCreate failed for {width}x{height}"))
}

fn raw(device: &wgpu::Device) -> Result<Retained<ProtocolObject<dyn MTLDevice>>, String> {
    // SAFETY: nothing in this crate destroys the device or anything of wgpu's
    // through it.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }.ok_or("the stage isn't on Metal")?;
    Ok(hal.raw_device().clone())
}

/// Looks up `id`, locks it read-only, validates its layout, and copies its
/// pixels out for tests.
#[cfg(any(test, feature = "testing"))]
pub fn lookup_and_read(id: u32) -> Option<(u32, u32, Vec<u8>)> {
    use objc2_io_surface::IOSurfaceLockOptions;

    let surface = IOSurfaceRef::lookup(id)?;
    let (w, h) = (surface.width(), surface.height());
    if w == 0 || h == 0 || surface.bytes_per_element() != 4 {
        return None;
    }
    let width = u32::try_from(w).ok()?;
    let height = u32::try_from(h).ok()?;
    let row_bytes = w.checked_mul(4)?;
    let bpr = surface.bytes_per_row();
    if bpr < row_bytes {
        return None;
    }
    let total = row_bytes.checked_mul(h)?;

    // SAFETY: `surface` is a valid live `IOSurfaceRef`, and `seed` may be null.
    if unsafe { surface.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()) } != 0 {
        return None;
    }
    struct Unlock<'a>(&'a IOSurfaceRef);
    impl Drop for Unlock<'_> {
        fn drop(&mut self) {
            // SAFETY: paired with the successful `lock` above.
            let _ = unsafe { self.0.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()) };
        }
    }
    let _unlock = Unlock(&surface);

    let mut pixels = vec![0u8; total];
    // SAFETY: `surface` is locked read-only, has 4 bytes per pixel, and each
    // of its `h` rows has at least `row_bytes` readable bytes spaced `bpr`
    // bytes apart (`bpr >= row_bytes`).
    unsafe {
        let base = surface.base_address().as_ptr().cast::<u8>();
        for y in 0..h {
            let src = base.add(y * bpr);
            let dst = pixels.as_mut_ptr().add(y * row_bytes);
            std::ptr::copy_nonoverlapping(src, dst, row_bytes);
        }
    }
    Some((width, height, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpu() -> (wgpu::Device, wgpu::Queue) {
        let desc = wgpu::InstanceDescriptor {
            backends: wgpu::Backends::METAL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        };
        let adapter = pollster::block_on(
            wgpu::Instance::new(desc).request_adapter(&wgpu::RequestAdapterOptions::default()),
        )
        .unwrap();
        pollster::block_on(adapter.request_device(&Default::default())).unwrap()
    }

    fn fill(device: &wgpu::Device, queue: &wgpu::Queue, tex: &wgpu::Texture, [r, g, b]: [f64; 3]) {
        let view = tex.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color { r, g, b, a: 1.0 }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        queue.submit([encoder.finish()]);
        device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    }

    #[test]
    fn lookup_reads_what_metal_drew() {
        let (device, queue) = gpu();
        let size = (64, 48);
        let shared = create(&device, size).unwrap();
        let looked_up = IOSurfaceRef::lookup(shared.surface.id).expect("lookup by id");
        assert_eq!((looked_up.width(), looked_up.height()), (64, 48));

        for (color, expected) in
            [([1.0, 0.0, 0.0], [255u8, 0, 0, 255]), ([0.2, 0.4, 0.8], [51, 102, 204, 255])]
        {
            fill(&device, &queue, &shared.texture, color);
            let (w, h, pixels) = lookup_and_read(shared.surface.id).expect("locked read by id");
            assert_eq!((w, h), size);
            assert!(pixels.as_chunks::<4>().0.iter().all(|px| *px == expected), "{:?}", &pixels[..4]);
        }
    }

    #[test]
    fn refuses_zero_and_oversized_textures() {
        let (device, _) = gpu();
        assert!(create(&device, (0, 16)).is_err());
        assert!(create(&device, (16, 0)).is_err());
        assert!(create(&device, (LARGEST + 1, 16)).is_err());
    }
}
