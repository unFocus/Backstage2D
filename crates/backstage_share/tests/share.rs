//! Shared textures on a real Vulkan device: what one wgpu device draws, another
//! reads from the descriptor alone, as another process would.
#![cfg(target_os = "linux")]

use backstage_share::{FORMAT, SharedTexture, create, modifiers};

const SIZE: (u32, u32) = (300, 170);

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
}

fn gpu(software: bool) -> Gpu {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let options = wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: software,
        ..Default::default()
    };
    let adapter = pollster::block_on(instance.request_adapter(&options)).unwrap();
    println!("{}", adapter.get_info().name);
    let desc = wgpu::DeviceDescriptor {
        required_features: wgpu::Features::VULKAN_EXTERNAL_MEMORY_DMA_BUF,
        ..Default::default()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(&desc)).unwrap();
    Gpu { device, queue }
}

/// Whether software drawing can share textures here: lavapipe needs
/// `/dev/udmabuf`, which a container may not have. CI must.
fn can_share() -> bool {
    let there = std::fs::File::options().read(true).write(true).open("/dev/udmabuf");
    if let Err(e) = &there {
        assert!(std::env::var_os("CI").is_none(), "/dev/udmabuf: {e}");
        eprintln!("skipped: /dev/udmabuf: {e}");
    }
    there.is_ok()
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
    gpu.queue.submit([encoder.finish()]);
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
}

/// Opens the texture from its descriptor on `gpu`, and reads all its pixels.
fn read(gpu: &Gpu, shared: &SharedTexture) -> Vec<[u8; 4]> {
    let size = wgpu::Extent3d { width: SIZE.0, height: SIZE.1, depth_or_array_layers: 1 };
    let fd = shared.fd.try_clone().unwrap();
    let desc = wgpu::hal::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUses::COPY_SRC,
        memory_flags: wgpu::hal::MemoryFlags::empty(),
        view_formats: vec![],
    };
    // SAFETY: the descriptor, modifier, and plane come from one texture of
    // this size and format.
    let raw = unsafe {
        let hal = gpu.device.as_hal::<wgpu::hal::api::Vulkan>().unwrap();
        let (offset, stride) = (shared.plane.offset as u64, shared.plane.stride as u64);
        hal.texture_from_dmabuf_fd(fd, &desc, shared.modifier, stride, offset).unwrap()
    };
    let desc = wgpu::TextureDescriptor {
        label: None,
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    };
    // SAFETY: `raw` was just made on this device, as `desc` says. It already
    // has its pixels, so it isn't uninitialized.
    let texture = unsafe {
        gpu.device.create_texture_from_hal::<wgpu::hal::api::Vulkan>(
            raw,
            &desc,
            wgpu::TextureUses::COPY_SRC | wgpu::TextureUses::RESOURCE,
        )
    };
    let stride = (SIZE.0 * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: stride as u64 * SIZE.1 as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    let layout = wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(stride), rows_per_image: None };
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo { buffer: &buffer, layout },
        size,
    );
    gpu.queue.submit([encoder.finish()]);
    buffer.map_async(wgpu::MapMode::Read, .., |r| r.unwrap());
    gpu.device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
    let bytes = buffer.get_mapped_range(..).unwrap();
    let rows = bytes.chunks(stride as usize);
    rows.flat_map(|row| row[..SIZE.0 as usize * 4].chunks(4).map(|p| p.try_into().unwrap())).collect()
}

/// Draws in every layout the GPU can share, and reads each back elsewhere.
fn shares_what_it_draws(software: bool) {
    let (ours, theirs) = (gpu(software), gpu(software));
    let all = modifiers(&ours.device, SIZE).unwrap();
    println!("modifiers {all:x?}");
    assert!(!all.is_empty());
    for modifier in all {
        // On a GPU, plain rows alone are refused.
        if !software && modifier == 0 {
            continue;
        }
        let shared = create(&ours.device, SIZE, &[modifier]).unwrap();
        assert_eq!(shared.modifier, modifier);
        for (color, bytes) in [([1.0, 0.0, 0.0], [255, 0, 0, 255]), ([0.2, 0.4, 0.8], [51, 102, 204, 255])] {
            fill(&ours, &shared, color);
            let pixels = read(&theirs, &shared);
            assert_eq!(pixels.len(), (SIZE.0 * SIZE.1) as usize);
            assert!(pixels.iter().all(|p| *p == bytes), "{modifier:#x}: {:?}", pixels[0]);
        }
    }
}

#[test]
fn another_device_reads_what_was_drawn() {
    if can_share() {
        shares_what_it_draws(true);
    }
}

#[test]
#[ignore = "needs a real GPU"]
fn another_device_reads_what_was_drawn_on_the_gpu() {
    shares_what_it_draws(false);
}

/// The editor may still be showing a frame when the stage resizes, or dies.
#[test]
fn the_pixels_outlive_the_texture() {
    if !can_share() {
        return;
    }
    let (ours, theirs) = (gpu(true), gpu(true));
    let shared = create(&ours.device, SIZE, &[0]).unwrap();
    fill(&ours, &shared, [0.0, 1.0, 0.0]);
    shared.texture.destroy();
    drop(ours);
    assert!(read(&theirs, &shared).iter().all(|p| *p == [0, 255, 0, 255]));
}

#[test]
fn says_why_a_texture_cannot_be_shared() {
    if !can_share() {
        return;
    }
    let gpu = gpu(true);
    let why = create(&gpu.device, SIZE, &[0xdead]).unwrap_err();
    assert!(why.contains("can't read"), "{why}");
    // Larger than any GPU's textures.
    assert!(create(&gpu.device, (1 << 20, 16), &[0]).is_err());
    assert!(create(&gpu.device, (0, 16), &[0]).unwrap_err().contains("0x16"));
}
