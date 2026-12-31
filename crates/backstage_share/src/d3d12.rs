//! Direct3D 12 textures with a handle that another process can open, on the
//! same GPU.

use std::os::windows::io::{FromRawHandle, OwnedHandle};
use windows::Win32::Foundation::GENERIC_ALL;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_SHARED, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS, D3D12_RESOURCE_STATE_COMMON, D3D12_TEXTURE_LAYOUT_UNKNOWN,
    ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

/// The format of every shared texture: one byte each of red, green, blue, and
/// alpha, in that order (`DXGI_FORMAT_R8G8B8A8_UNORM`).
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// The largest side Direct3D 12 allows (`D3D12_REQ_TEXTURE2D_U_OR_V_DIMENSION`).
const LARGEST: u32 = 16384;

/// A texture to draw into, and what another process needs to show it.
#[derive(Debug)]
pub struct SharedTexture {
    /// Can only be drawn into, as a render target. [`hand_over`] ends that.
    pub texture: wgpu::Texture,
    /// The texture, which lives until `texture` and every copy of this handle,
    /// in any process, are gone.
    pub handle: OwnedHandle,
}

/// Makes a texture that a process which reads those of the GPU `reader` (its
/// [`adapter`] number) can show. The error says why it can't be, for the log.
///
/// The other process must not read it before the GPU has finished drawing, and
/// nothing here makes it wait: do that before telling it.
pub fn create(
    device: &wgpu::Device,
    (width, height): (u32, u32),
    reader: u64,
) -> Result<SharedTexture, String> {
    if !(1..=LARGEST).contains(&width) || !(1..=LARGEST).contains(&height) {
        return Err(format!("a shared texture can't be {width}x{height}"));
    }
    let d3d12 = raw(device)?;
    if luid(&d3d12) != reader {
        return Err("the editor and the stage are on different GPUs".into());
    }
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: width.into(),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        // Simultaneous access: another device may read it with no barrier of
        // its own.
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS,
        ..Default::default()
    };
    let failed = |e| format!("Direct3D can't share a texture: {e}");
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: the pointers are to locals that outlive the call.
    unsafe {
        d3d12.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_SHARED,
            &desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut resource,
        )
    }
    .map_err(failed)?;
    let resource = resource.ok_or("Direct3D made no texture")?;
    // SAFETY: the resource was made shareable, on this device, and the handle
    // is new, open, and nobody else's.
    let handle = unsafe {
        let handle = d3d12.CreateSharedHandle(&resource, None, GENERIC_ALL.0, None).map_err(failed)?;
        OwnedHandle::from_raw_handle(handle.0)
    };
    // SAFETY: the resource was just made on this device, as described, in the
    // state that `PRESENT` means, and is zeroed.
    let texture =
        unsafe { import(device, resource, (width, height), wgpu::TextureUsages::RENDER_ATTACHMENT) };
    Ok(SharedTexture { texture, handle })
}

/// Readies the texture for the other process, once what's drawn into it before
/// this in `encoder` is.
pub fn hand_over(encoder: &mut wgpu::CommandEncoder, texture: &wgpu::Texture) {
    // Direct3D's COMMON state, which it's shared in, is what wgpu has a
    // texture in to present it.
    let state = wgpu::TextureUses::PRESENT;
    let transition = wgpu::wgt::TextureTransition { texture, selector: None, state };
    encoder.transition_resources(std::iter::empty(), std::iter::once(transition));
}

/// The number (LUID) of the GPU that `device` is on, the same in every process
/// until the computer restarts.
pub fn adapter(device: &wgpu::Device) -> Result<u64, String> {
    Ok(luid(&raw(device)?))
}

fn luid(device: &ID3D12Device) -> u64 {
    // SAFETY: a plain query.
    let luid = unsafe { device.GetAdapterLuid() };
    (luid.HighPart as u32 as u64) << 32 | luid.LowPart as u64
}

/// The Direct3D device under a wgpu device.
pub(crate) fn raw(device: &wgpu::Device) -> Result<ID3D12Device, String> {
    // SAFETY: nothing in this crate destroys the device or anything of wgpu's
    // through it.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Dx12>() }.ok_or("the stage isn't on Direct3D 12")?;
    Ok(hal.raw_device().clone())
}

/// Gives a texture to wgpu.
///
/// # Safety
/// `resource` must be a texture of `size` and [`FORMAT`] on `device`, with one
/// layer, mip level, and sample, its pixels written or zeroed, that allows
/// `usage` and is in the COMMON state.
pub(crate) unsafe fn import(
    device: &wgpu::Device,
    resource: ID3D12Resource,
    (width, height): (u32, u32),
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    let desc = wgpu::TextureDescriptor {
        label: Some("shared frame"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage,
        view_formats: &[],
    };
    // SAFETY: the caller's promise, and `desc` says the same. wgpu lets go of
    // its reference once the GPU is done with the texture.
    unsafe {
        let raw =
            wgpu::hal::dx12::Device::texture_from_raw(resource, FORMAT, desc.dimension, desc.size, 1, 1);
        device.create_texture_from_hal::<wgpu::hal::api::Dx12>(raw, &desc, wgpu::TextureUses::PRESENT)
    }
}
