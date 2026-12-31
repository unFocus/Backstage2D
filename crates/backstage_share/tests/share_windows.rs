//! Shared textures on a real Direct3D 12 device: what one wgpu device draws,
//! another reads from the handle alone, as another process would.
#![cfg(windows)]

use backstage_share::{SharedTexture, adapter, create, hand_over, testing};
use std::os::windows::io::{BorrowedHandle, IntoRawHandle};

const SIZE: (u32, u32) = (300, 170);

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

fn gpu(software: bool) -> Gpu {
    let desc = wgpu::InstanceDescriptor {
        backends: wgpu::Backends::DX12,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    };
    let options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: software,
        ..Default::default()
    };
    let adapter = pollster::block_on(wgpu::Instance::new(desc).request_adapter(&options)).unwrap();
    println!("{}", adapter.get_info().name);
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default())).unwrap();
    Gpu { device, queue }
}

/// Clears the texture to `color`, and waits for the GPU.
fn fill(gpu: &Gpu, shared: &SharedTexture, [r, g, b]: [f64; 3]) {
    let view = shared.texture.create_view(&Default::default());
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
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
    hand_over(&mut encoder, &shared.texture);
    gpu.queue.submit([encoder.finish()]);
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}

fn assert_all(gpu: &Gpu, shared: &SharedTexture, color: [u8; 4]) {
    let (width, height, pixels) = testing::read(&gpu.device, &gpu.queue, &shared.handle);
    assert_eq!((width, height), SIZE);
    assert!(pixels.iter().all(|p| *p == color), "{:?}", pixels[0]);
}

fn shares_what_it_draws(software: bool) {
    let (ours, theirs) = (gpu(software), gpu(software));
    let shared = create(&ours.device, SIZE, adapter(&theirs.device).unwrap()).unwrap();
    for (color, bytes) in [([1.0, 0.0, 0.0], [255, 0, 0, 255]), ([0.2, 0.4, 0.8], [51, 102, 204, 255])] {
        fill(&ours, &shared, color);
        assert_all(&theirs, &shared, bytes);
    }
}

#[test]
fn another_device_reads_what_was_drawn() {
    shares_what_it_draws(true);
}

#[test]
#[ignore = "needs a real GPU"]
fn another_device_reads_what_was_drawn_on_the_gpu() {
    shares_what_it_draws(false);
}

/// The editor may still be showing a frame when the stage resizes, or dies.
#[test]
fn the_pixels_outlive_the_texture() {
    let (ours, theirs) = (gpu(true), gpu(true));
    let shared = create(&ours.device, SIZE, adapter(&ours.device).unwrap()).unwrap();
    fill(&ours, &shared, [0.0, 1.0, 0.0]);
    shared.texture.destroy();
    drop(ours);
    assert_all(&theirs, &shared, [0, 255, 0, 255]);
}

#[test]
fn says_why_a_texture_cannot_be_shared() {
    let gpu = gpu(true);
    let here = adapter(&gpu.device).unwrap();
    assert!(create(&gpu.device, SIZE, here ^ 1).unwrap_err().contains("different GPUs"));
    assert!(create(&gpu.device, (1 << 20, 16), here).unwrap_err().contains("1048576x16"));
    assert!(create(&gpu.device, (0, 16), here).unwrap_err().contains("0x16"));
}

/// A handle can be taken over by its number. (Here from this process itself.)
#[test]
fn a_handle_changes_hands() {
    let gpu = gpu(true);
    let shared = create(&gpu.device, SIZE, adapter(&gpu.device).unwrap()).unwrap();
    // SAFETY: the pseudo-handle of this process is always open.
    let process = unsafe { BorrowedHandle::borrow_raw(-1isize as *mut _) };
    let number = shared.handle.into_raw_handle() as u64;
    let taken = testing::take(process, number).unwrap();
    assert!(testing::take(process, 0).is_err());
    let (width, height, _) = testing::read(&gpu.device, &gpu.queue, &taken);
    assert_eq!((width, height), SIZE);
}
