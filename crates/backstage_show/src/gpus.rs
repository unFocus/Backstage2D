//! Which GPUs there are on Windows, and which one GTK draws with. Shared
//! textures need it to be the stage's.

use ash::vk;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1,
    IDXGIFactory6,
};

const NVIDIA: u32 = 0x10DE;
const AMD: u32 = 0x1002;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gpu {
    /// Its number (LUID), the same in every process until the computer
    /// restarts.
    pub luid: u64,
    /// The PCI number of who made it.
    pub vendor: u32,
    /// Windows' own, which draws on the processor.
    pub software: bool,
}

/// The GPUs, the fastest first. Empty if Windows won't say.
pub fn gpus() -> Vec<Gpu> {
    // SAFETY: plain queries.
    unsafe {
        let Ok(factory) = CreateDXGIFactory1::<IDXGIFactory6>() else { return Vec::new() };
        (0..)
            .map_while(|i| {
                factory
                    .EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
                    .ok()
            })
            .filter_map(|adapter| adapter.GetDesc1().ok())
            .map(|desc| Gpu {
                luid: (desc.AdapterLuid.HighPart as u32 as u64) << 32 | desc.AdapterLuid.LowPart as u64,
                vendor: desc.VendorId,
                software: desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0,
            })
            .collect()
    }
}

/// What `VK_LOADER_DRIVERS_SELECT` has to be for GTK, which takes the first GPU
/// that Vulkan lists, to get the fast one. `None` if it does already, if Vulkan
/// doesn't have that one, or if there's no known way.
pub fn fast_gpu_driver() -> Option<&'static str> {
    driver(&gpus(), &vulkan_gpus().ok()?)
}

fn driver(gpus: &[Gpu], vulkan: &[Option<u64>]) -> Option<&'static str> {
    let fast = gpus.iter().find(|gpu| !gpu.software)?;
    if !vulkan.contains(&Some(fast.luid)) || vulkan[0] == Some(fast.luid) {
        return None;
    }
    let others = gpus.iter().filter(|gpu| !gpu.software && gpu.luid != fast.luid);
    if others.clone().any(|gpu| gpu.vendor == fast.vendor) {
        return None; // one driver has them both
    }
    // The drivers' files are called `nv-vk64.json` and `amd-vulkan64.json`.
    match fast.vendor {
        NVIDIA => Some("*nv-vk*"),
        AMD => Some("*amd-vulkan*"),
        _ => None,
    }
}

/// The number of the GPU that GTK's Vulkan renderer draws with: the first that
/// Vulkan lists. The error says why there's none that can show shared textures.
pub fn gtk_gpu() -> Result<u64, String> {
    let first = vulkan_gpus()?.first().copied().ok_or("Vulkan has no GPU")?;
    first.ok_or_else(|| "GTK's GPU can't show Direct3D's textures".into())
}

/// The GPUs as Vulkan lists them, by number. `None` for one that can't open
/// Direct3D's textures: GTK would copy each, without telling.
fn vulkan_gpus() -> Result<Vec<Option<u64>>, String> {
    let failed = |e: vk::Result| format!("Vulkan doesn't start: {e}");
    // SAFETY: the loader is the system's, or the one that GTK loaded. The
    // instance is destroyed once, after its last use.
    unsafe {
        let entry = ash::Entry::load().map_err(|e| format!("there's no Vulkan: {e}"))?;
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let info = vk::InstanceCreateInfo::default().application_info(&app);
        let instance = entry.create_instance(&info, None).map_err(failed)?;
        let number = |gpu: vk::PhysicalDevice| {
            if instance.get_physical_device_properties(gpu).api_version < vk::API_VERSION_1_1 {
                return None;
            }
            let extensions = instance.enumerate_device_extension_properties(gpu).ok()?;
            let opens = |e: &vk::ExtensionProperties| {
                e.extension_name_as_c_str() == Ok(ash::khr::external_memory_win32::NAME)
            };
            if !extensions.iter().any(opens) {
                return None;
            }
            let mut id = vk::PhysicalDeviceIDProperties::default();
            let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
            instance.get_physical_device_properties2(gpu, &mut properties);
            (id.device_luid_valid == vk::TRUE).then(|| u64::from_le_bytes(id.device_luid))
        };
        let gpus = instance.enumerate_physical_devices().map(|all| all.into_iter().map(number).collect());
        instance.destroy_instance(None);
        gpus.map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_driver_only_to_move_gtk_to_the_fast_gpu() {
        let gpu = |luid, vendor| Gpu { luid, vendor, software: false };
        let intel = gpu(1, 0x8086);
        let warp = Gpu { software: true, ..gpu(9, 0x1414) };
        let (nvidia, amd) = (gpu(2, NVIDIA), gpu(3, AMD));
        assert_eq!(driver(&[nvidia, intel, warp], &[Some(1), Some(2)]), Some("*nv-vk*"));
        assert_eq!(driver(&[amd, intel], &[Some(1), Some(3)]), Some("*amd-vulkan*"));
        // GTK has it already.
        assert_eq!(driver(&[nvidia, intel], &[Some(2), Some(1)]), None);
        // Vulkan doesn't, so picking it would leave none.
        assert_eq!(driver(&[nvidia, intel], &[Some(1)]), None);
        assert_eq!(driver(&[nvidia, intel], &[]), None);
        // One driver has both, or its name isn't known.
        assert_eq!(driver(&[amd, gpu(4, AMD)], &[Some(4), Some(3)]), None);
        assert_eq!(driver(&[intel, nvidia], &[Some(2), Some(1)]), None);
        assert_eq!(driver(&[warp], &[]), None);
    }

    #[test]
    fn windows_always_has_a_software_gpu() {
        let gpus = gpus();
        assert!(gpus.iter().any(|gpu| gpu.software), "{gpus:?}");
    }
}
