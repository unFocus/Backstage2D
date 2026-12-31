//! What the editor's process does with a shared texture, for tests that have
//! no GTK: takes its handle out of the stage's process, and reads it.

use crate::d3d12::{import, raw};
use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use windows::Win32::Foundation::{DUPLICATE_CLOSE_SOURCE, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::Win32::System::Threading::GetCurrentProcess;

/// Takes the handle that is `number` in `process` over from it.
pub fn take(process: BorrowedHandle, number: u64) -> Result<OwnedHandle, String> {
    let mut ours = HANDLE::default();
    // SAFETY: `process` is open, a wrong `number` fails, and the new handle is
    // nobody else's.
    unsafe {
        DuplicateHandle(
            HANDLE(process.as_raw_handle()),
            HANDLE(number as usize as *mut _),
            GetCurrentProcess(),
            &mut ours,
            0,
            false,
            DUPLICATE_SAME_ACCESS | DUPLICATE_CLOSE_SOURCE,
        )
        .map_err(|e| format!("taking a shared texture's handle: {e}"))?;
        Ok(OwnedHandle::from_raw_handle(ours.0))
    }
}

/// All pixels of the texture, opened on `device` from its handle alone.
/// Nothing may be drawing into it.
pub fn read(device: &wgpu::Device, queue: &wgpu::Queue, handle: &OwnedHandle) -> (u32, u32, Vec<[u8; 4]>) {
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: the handle is open.
    unsafe { raw(device).unwrap().OpenSharedHandle(HANDLE(handle.as_raw_handle()), &mut resource) }.unwrap();
    let resource = resource.unwrap();
    // SAFETY: a plain query.
    let desc = unsafe { resource.GetDesc() };
    let (width, height) = (desc.Width as u32, desc.Height);
    // SAFETY: `create` made it, as `import` wants, and it's shared as COMMON.
    let texture = unsafe { import(device, resource, (width, height), wgpu::TextureUsages::COPY_SRC) };
    let stride = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: stride as u64 * height as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None };
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buffer, layout },
        texture.size(),
    );
    crate::hand_over(&mut encoder, &texture);
    queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let bytes = buffer.get_mapped_range(..).unwrap();
    let rows = bytes.chunks(stride as usize);
    let pixels =
        rows.flat_map(|r| r[..width as usize * 4].chunks(4).map(|p| p.try_into().unwrap())).collect();
    (width, height, pixels)
}
