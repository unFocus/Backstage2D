//! A wgpu texture another process can open. Adapted from Whisker (Apache-2.0).
use ash::vk;
use std::os::fd::{FromRawFd, OwnedFd};
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const VK_FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
pub struct Exported { pub texture: wgpu::Texture, pub fd: OwnedFd, pub modifier: u64, pub planes: Vec<(u64, u64)> }

struct Image { device: ash::Device, image: vk::Image, memory: vk::DeviceMemory }
impl Drop for Image {
    fn drop(&mut self) { unsafe { self.device.destroy_image(self.image, None); self.device.free_memory(self.memory, None); } }
}

pub fn export(gpu: &wgpu::Device, accepted: &[u64], (width, height): (u32, u32)) -> Result<Exported, String> {
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let hal = unsafe { gpu.as_hal::<wgpu::hal::api::Vulkan>() }.ok_or("not Vulkan")?;
    for e in [ash::khr::external_memory_fd::NAME, ash::ext::external_memory_dma_buf::NAME, ash::ext::image_drm_format_modifier::NAME] {
        if !hal.enabled_device_extensions().contains(&e) { return Err(format!("no {e:?}")); }
    }
    let instance = hal.shared_instance().raw_instance();
    let physical = hal.raw_physical_device();
    let device = hal.raw_device().clone();
    let supported = modifiers(instance, physical);
    let usable: Vec<u64> = supported.iter().map(|s| s.0).filter(|m| accepted.contains(m)).collect();
    if usable.is_empty() { return Err("no modifier both sides take".into()); }
    let mut list = vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(&usable);
    let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let info = vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(VK_FORMAT)
        .extent(vk::Extent3D { width, height, depth: 1 }).mip_levels(1).array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1).tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::COLOR_ATTACHMENT).push_next(&mut external).push_next(&mut list);
    let e = |what: &'static str| move |e: vk::Result| format!("{what}: {e}");
    unsafe {
        let image = device.create_image(&info, None).map_err(e("create_image"))?;
        let mut held = Image { device: device.clone(), image, memory: vk::DeviceMemory::null() };
        let mut p = vk::ImageDrmFormatModifierPropertiesEXT::default();
        ash::ext::image_drm_format_modifier::Device::new(instance, &device)
            .get_image_drm_format_modifier_properties(image, &mut p).map_err(e("modifier"))?;
        let modifier = p.drm_format_modifier;
        let need = device.get_image_memory_requirements(image);
        let types = instance.get_physical_device_memory_properties(physical);
        let index = (0..types.memory_type_count).find(|&i| need.memory_type_bits & (1 << i) != 0
            && types.memory_types[i as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)).ok_or("no memory type")?;
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
        let mut exp = vk::ExportMemoryAllocateInfo::default().handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        held.memory = device.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(need.size)
            .memory_type_index(index).push_next(&mut exp).push_next(&mut dedicated), None).map_err(e("allocate"))?;
        device.bind_image_memory(image, held.memory, 0).map_err(e("bind"))?;
        let count = supported.iter().find(|s| s.0 == modifier).map_or(1, |s| s.1);
        let aspects = [vk::ImageAspectFlags::MEMORY_PLANE_0_EXT, vk::ImageAspectFlags::MEMORY_PLANE_1_EXT,
            vk::ImageAspectFlags::MEMORY_PLANE_2_EXT, vk::ImageAspectFlags::MEMORY_PLANE_3_EXT];
        let planes = aspects[..count as usize].iter().map(|&aspect_mask| {
            let l = device.get_image_subresource_layout(image, vk::ImageSubresource { aspect_mask, mip_level: 0, array_layer: 0 });
            (l.offset, l.row_pitch)
        }).collect();
        let fd = ash::khr::external_memory_fd::Device::new(instance, &device).get_memory_fd(&vk::MemoryGetFdInfoKHR::default()
            .memory(held.memory).handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)).map_err(e("get_memory_fd"))?;
        let fd = OwnedFd::from_raw_fd(fd);
        let raw = hal.texture_from_raw(image, &wgpu::hal::TextureDescriptor {
            label: Some("shared"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: FORMAT, usage: wgpu::TextureUses::COLOR_TARGET, memory_flags: wgpu::hal::MemoryFlags::empty(), view_formats: vec![],
        }, Some(Box::new(move || drop(held))), wgpu::hal::vulkan::TextureMemory::External);
        drop(hal);
        let texture = gpu.create_texture_from_hal::<wgpu::hal::api::Vulkan>(raw, &wgpu::TextureDescriptor {
            label: Some("shared"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2,
            format: FORMAT, usage: wgpu::TextureUsages::RENDER_ATTACHMENT, view_formats: &[],
        }, wgpu::TextureUses::UNINITIALIZED);
        Ok(Exported { texture, fd, modifier, planes })
    }
}

fn modifiers(instance: &ash::Instance, physical: vk::PhysicalDevice) -> Vec<(u64, u32)> {
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
    unsafe { instance.get_physical_device_format_properties2(physical, VK_FORMAT, &mut vk::FormatProperties2::default().push_next(&mut list)) };
    let mut all = vec![vk::DrmFormatModifierPropertiesEXT::default(); list.drm_format_modifier_count as usize];
    let mut list = vk::DrmFormatModifierPropertiesListEXT::default().drm_format_modifier_properties(&mut all);
    unsafe { instance.get_physical_device_format_properties2(physical, VK_FORMAT, &mut vk::FormatProperties2::default().push_next(&mut list)) };
    all.iter().filter(|p| p.drm_format_modifier_tiling_features.contains(vk::FormatFeatureFlags::COLOR_ATTACHMENT))
        .map(|p| (p.drm_format_modifier, p.drm_format_modifier_plane_count)).collect()
}
