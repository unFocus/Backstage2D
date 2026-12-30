//! DMA-BUF, Linux's handle to GPU memory that processes can pass around.
//!
//! A *modifier* names how a texture's pixels are arranged in memory, which
//! differs between GPUs. The process that shows the texture says which it can
//! read, and Vulkan picks the best of those that the GPU can draw into.

use ash::vk;
use std::os::fd::{FromRawFd, OwnedFd};

/// The format of every shared texture: one byte each of red, green, blue, and
/// alpha, in that order (`DRM_FORMAT_ABGR8888`).
pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const VK_FORMAT: vk::Format = vk::Format::R8G8B8A8_UNORM;
const USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::COLOR_ATTACHMENT;
const DMA_BUF: vk::ExternalMemoryHandleTypeFlags = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;

/// Pixels in plain rows (`DRM_FORMAT_MOD_LINEAR`).
const LINEAR: u64 = 0;

/// Where a texture's pixels are in its memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plane {
    pub offset: u32,
    pub stride: u32,
}

/// A texture to draw into, and what another process needs to show it.
#[derive(Debug)]
pub struct SharedTexture {
    /// Can only be drawn into, as a render target.
    pub texture: wgpu::Texture,
    /// The memory, which lives until the texture and every copy of this
    /// descriptor, in any process, are gone.
    pub fd: OwnedFd,
    pub modifier: u64,
    pub plane: Plane,
}

/// Makes a texture that a process which reads the `accepted` modifiers can
/// show. The error says why it can't be, for the log.
///
/// The other process must not read it before the GPU has finished drawing, and
/// nothing here makes it wait: do that before telling it.
pub fn create(
    device: &wgpu::Device,
    (width, height): (u32, u32),
    accepted: &[u64],
) -> Result<SharedTexture, String> {
    if width == 0 || height == 0 {
        return Err(format!("a shared texture can't be {width}x{height}")); // nor may Vulkan be asked
    }
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let (raw, fd, modifier, plane) = {
        let vulkan = Vulkan::of(device)?;
        let modifiers = choose(&vulkan.modifiers((width, height)), accepted, vulkan.is_software())?;
        let image = Image::new(&vulkan, (width, height), &modifiers)?;
        let (fd, modifier, plane) = (image.export(&vulkan)?, image.modifier(&vulkan)?, image.plane());
        let desc = wgpu::hal::TextureDescriptor {
            label: Some("shared frame"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUses::COLOR_TARGET,
            memory_flags: wgpu::hal::MemoryFlags::empty(),
            view_formats: Vec::new(),
        };
        let handle = image.image;
        // SAFETY: the image was made on this device as `desc` says, and has
        // memory. wgpu drops the callback, and with it the image and the
        // memory, once the GPU is done with the texture, and frees neither
        // itself (`External`).
        let raw = unsafe {
            vulkan.hal.texture_from_raw(
                handle,
                &desc,
                Some(Box::new(move || drop(image))),
                wgpu::hal::vulkan::TextureMemory::External,
            )
        };
        (raw, fd, modifier, plane)
    };
    let desc = wgpu::TextureDescriptor {
        label: Some("shared frame"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    };
    // SAFETY: `raw` was just made on this device, as `desc` says, and nothing
    // has drawn into it yet.
    let texture = unsafe {
        device.create_texture_from_hal::<wgpu::hal::api::Vulkan>(raw, &desc, wgpu::TextureUses::UNINITIALIZED)
    };
    Ok(SharedTexture { texture, fd, modifier, plane })
}

/// The modifiers this GPU can share a texture of `size` with.
pub fn modifiers(device: &wgpu::Device, size: (u32, u32)) -> Result<Vec<u64>, String> {
    Ok(Vulkan::of(device)?.modifiers(size))
}

/// The modifiers to offer Vulkan: those both sides know.
///
/// Every GPU we know of has a faster arrangement than plain rows. When rows are
/// all the two sides share, they're on different GPUs, and then the frame would
/// cross between them anyway, so the caller had better copy it. Two GPUs can
/// also have a faster one in common (two of one vendor, say); this lets them
/// share, which we haven't tried. Software drawing only has rows.
fn choose(supported: &[u64], accepted: &[u64], software: bool) -> Result<Vec<u64>, String> {
    let both: Vec<u64> = supported.iter().copied().filter(|m| accepted.contains(m)).collect();
    if both.is_empty() {
        return Err("the editor can't read any texture layout that the stage's GPU can share".into());
    }
    if !software && both == [LINEAR] {
        return Err("the editor and the stage seem to be on different GPUs".into());
    }
    Ok(both)
}

/// The Vulkan device under a wgpu device.
struct Vulkan<'a> {
    hal: Box<dyn std::ops::Deref<Target = wgpu::hal::vulkan::Device> + 'a>,
}

impl<'a> Vulkan<'a> {
    fn of(device: &'a wgpu::Device) -> Result<Self, String> {
        // SAFETY: nothing in this module destroys the device or anything of
        // wgpu's through it.
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Vulkan>() }.ok_or("the stage isn't on Vulkan")?;
        for needed in [
            ash::khr::external_memory_fd::NAME,
            ash::ext::external_memory_dma_buf::NAME,
            ash::ext::image_drm_format_modifier::NAME,
        ] {
            if !hal.enabled_device_extensions().contains(&needed) {
                return Err(format!("the GPU's driver has no {}", needed.to_string_lossy()));
            }
        }
        Ok(Self { hal: Box::new(hal) })
    }

    fn device(&self) -> &ash::Device {
        self.hal.raw_device()
    }

    fn instance(&self) -> &ash::Instance {
        self.hal.shared_instance().raw_instance()
    }

    fn is_software(&self) -> bool {
        // SAFETY: the physical device is the instance's own.
        let properties =
            unsafe { self.instance().get_physical_device_properties(self.hal.raw_physical_device()) };
        properties.device_type == vk::PhysicalDeviceType::CPU
    }

    /// The modifiers the GPU can draw into and export at `size`. Only those
    /// with one plane: more hold compression data, which some drivers only
    /// write out when an image is handed over formally (ADR 0002).
    fn modifiers(&self, size: (u32, u32)) -> Vec<u64> {
        let (instance, gpu) = (self.instance(), self.hal.raw_physical_device());
        let mut count = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut out = vk::FormatProperties2::default().push_next(&mut count);
        // SAFETY: the physical device is the instance's own. With no array to
        // fill, this only counts.
        unsafe { instance.get_physical_device_format_properties2(gpu, VK_FORMAT, &mut out) };
        let mut all =
            vec![vk::DrmFormatModifierPropertiesEXT::default(); count.drm_format_modifier_count as usize];
        let mut list =
            vk::DrmFormatModifierPropertiesListEXT::default().drm_format_modifier_properties(&mut all);
        let mut out = vk::FormatProperties2::default().push_next(&mut list);
        // SAFETY: as above, and the array has room for as many as it counted.
        unsafe { instance.get_physical_device_format_properties2(gpu, VK_FORMAT, &mut out) };
        all.iter()
            .filter(|m| m.drm_format_modifier_plane_count == 1)
            .filter(|m| {
                m.drm_format_modifier_tiling_features.contains(vk::FormatFeatureFlags::COLOR_ATTACHMENT)
            })
            .map(|m| m.drm_format_modifier)
            .filter(|&m| self.can_export(m, size))
            .collect()
    }

    fn can_export(&self, modifier: u64, (width, height): (u32, u32)) -> bool {
        let mut external = vk::PhysicalDeviceExternalImageFormatInfo::default().handle_type(DMA_BUF);
        let mut layout = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
            .drm_format_modifier(modifier)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(VK_FORMAT)
            .ty(vk::ImageType::TYPE_2D)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(USAGE)
            .push_next(&mut external)
            .push_next(&mut layout);
        let mut sharing = vk::ExternalImageFormatProperties::default();
        let mut out = vk::ImageFormatProperties2::default().push_next(&mut sharing);
        // SAFETY: the physical device is the instance's own, and the extensions
        // that the chained structs belong to are there (`of` checked).
        let asked = unsafe {
            self.instance().get_physical_device_image_format_properties2(
                self.hal.raw_physical_device(),
                &info,
                &mut out,
            )
        };
        let max = out.image_format_properties.max_extent;
        let features = sharing.external_memory_properties.external_memory_features;
        asked.is_ok()
            && width <= max.width
            && height <= max.height
            && features.contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE)
    }
}

/// An image with memory of its own, both freed on drop.
struct Image {
    device: ash::Device,
    image: vk::Image,
    /// Null until it's allocated.
    memory: vk::DeviceMemory,
}

impl Image {
    /// `modifiers` come from [`Vulkan::modifiers`], for this size.
    fn new(vulkan: &Vulkan, (width, height): (u32, u32), modifiers: &[u64]) -> Result<Self, String> {
        let mut external = vk::ExternalMemoryImageCreateInfo::default().handle_types(DMA_BUF);
        let mut layouts =
            vk::ImageDrmFormatModifierListCreateInfoEXT::default().drm_format_modifiers(modifiers);
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(VK_FORMAT)
            .extent(vk::Extent3D { width, height, depth: 1 })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(USAGE)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut external)
            .push_next(&mut layouts);
        let device = vulkan.device().clone();
        // SAFETY: the GPU said it can make and export such an image
        // (`can_export`).
        let image = unsafe { device.create_image(&info, None) }.map_err(failed("vkCreateImage"))?;
        let mut this = Self { device, image, memory: vk::DeviceMemory::null() };

        // SAFETY: the image is alive, and the physical device is the
        // instance's own.
        let (needs, memory) = unsafe {
            let gpu = vulkan.hal.raw_physical_device();
            (
                this.device.get_image_memory_requirements(image),
                vulkan.instance().get_physical_device_memory_properties(gpu),
            )
        };
        let fits = |i: &u32| {
            let flags = memory.memory_types[*i as usize].property_flags;
            needs.memory_type_bits & (1 << i) != 0 && flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL)
        };
        let kind = (0..memory.memory_type_count).find(fits).ok_or("no GPU memory fits a shared texture")?;
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
        let mut export = vk::ExportMemoryAllocateInfo::default().handle_types(DMA_BUF);
        let info = vk::MemoryAllocateInfo::default()
            .allocation_size(needs.size)
            .memory_type_index(kind)
            .push_next(&mut dedicated)
            .push_next(&mut export);
        // SAFETY: the size and the type are what the image needs.
        this.memory =
            unsafe { this.device.allocate_memory(&info, None) }.map_err(failed("vkAllocateMemory"))?;
        // SAFETY: the memory was allocated for this image, which has none yet.
        unsafe { this.device.bind_image_memory(image, this.memory, 0) }
            .map_err(failed("vkBindImageMemory"))?;
        Ok(this)
    }

    fn export(&self, vulkan: &Vulkan) -> Result<OwnedFd, String> {
        let info = vk::MemoryGetFdInfoKHR::default().memory(self.memory).handle_type(DMA_BUF);
        let extension = ash::khr::external_memory_fd::Device::new(vulkan.instance(), &self.device);
        // SAFETY: the memory was allocated to be exported this way.
        let fd = unsafe { extension.get_memory_fd(&info) }.map_err(failed("vkGetMemoryFdKHR"))?;
        // SAFETY: Vulkan gives us a new descriptor, which is ours to close.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// The modifier Vulkan picked.
    fn modifier(&self, vulkan: &Vulkan) -> Result<u64, String> {
        let extension = ash::ext::image_drm_format_modifier::Device::new(vulkan.instance(), &self.device);
        let mut out = vk::ImageDrmFormatModifierPropertiesEXT::default();
        // SAFETY: the image was made with a list of modifiers.
        unsafe { extension.get_image_drm_format_modifier_properties(self.image, &mut out) }
            .map_err(failed("vkGetImageDrmFormatModifierPropertiesEXT"))?;
        Ok(out.drm_format_modifier)
    }

    fn plane(&self) -> Plane {
        let part = vk::ImageSubresource::default().aspect_mask(vk::ImageAspectFlags::MEMORY_PLANE_0_EXT);
        // SAFETY: the image was made with a modifier, and each has a plane 0.
        let layout = unsafe { self.device.get_image_subresource_layout(self.image, part) };
        // DRM's own are 32 bits.
        Plane { offset: layout.offset as u32, stride: layout.row_pitch as u32 }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        // SAFETY: both are ours, and nothing uses them: either wgpu never got
        // the image, or it's done with it. Freeing null does nothing.
        unsafe {
            self.device.destroy_image(self.image, None);
            self.device.free_memory(self.memory, None);
        }
    }
}

fn failed(what: &'static str) -> impl Fn(vk::Result) -> String {
    move |e| format!("{what} failed: {e}")
}

#[cfg(test)]
mod tests {
    use super::{LINEAR, choose};

    const TILED: u64 = 0x0200_0000_0080_1603;

    #[test]
    fn only_layouts_both_sides_know_are_offered() {
        assert_eq!(choose(&[LINEAR, TILED, 7], &[9, TILED, LINEAR], false), Ok(vec![LINEAR, TILED]));
        assert_eq!(choose(&[TILED], &[TILED], false), Ok(vec![TILED]));
        assert!(choose(&[TILED], &[7], false).unwrap_err().contains("can't read"));
        assert!(choose(&[TILED], &[], true).is_err());
    }

    #[test]
    fn plain_rows_alone_mean_another_gpu_unless_drawing_in_software() {
        assert!(choose(&[LINEAR, TILED], &[LINEAR, 7], false).unwrap_err().contains("different GPUs"));
        assert_eq!(choose(&[LINEAR], &[LINEAR], true), Ok(vec![LINEAR]));
    }
}
