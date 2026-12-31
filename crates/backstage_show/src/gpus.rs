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
/// that Vulkan lists, to get the fast one. `None` if there's no choice, or no
/// known way to make it.
pub fn fast_gpu_driver() -> Option<&'static str> {
    driver(&gpus())
}

fn driver(gpus: &[Gpu]) -> Option<&'static str> {
    let mut real = gpus.iter().filter(|gpu| !gpu.software).map(|gpu| gpu.vendor);
    let fast = real.next()?;
    if real.all(|vendor| vendor == fast) {
        return None; // one driver has them all
    }
    // The drivers' files are called `nv-vk64.json` and `amd-vulkan64.json`.
    match fast {
        NVIDIA => Some("*nv-vk*"),
        AMD => Some("*amd-vulkan*"),
        _ => None,
    }
}

/// The number of the GPU that GTK's Vulkan renderer draws with: the first that
/// Vulkan lists. The error says why there's none.
pub fn gtk_gpu() -> Result<u64, String> {
    let failed = |e: vk::Result| format!("Vulkan doesn't start: {e}");
    // SAFETY: the loader is the system's, or the one that GTK loaded. The
    // instance is destroyed once, after its last use.
    unsafe {
        let entry = ash::Entry::load().map_err(|e| format!("there's no Vulkan: {e}"))?;
        let app = vk::ApplicationInfo::default().api_version(vk::API_VERSION_1_1);
        let info = vk::InstanceCreateInfo::default().application_info(&app);
        let instance = entry.create_instance(&info, None).map_err(failed)?;
        let first = instance.enumerate_physical_devices().map(|devices| {
            let gpu = *devices.first()?;
            if instance.get_physical_device_properties(gpu).api_version < vk::API_VERSION_1_1 {
                return None;
            }
            let mut id = vk::PhysicalDeviceIDProperties::default();
            let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut id);
            instance.get_physical_device_properties2(gpu, &mut properties);
            (id.device_luid_valid == vk::TRUE).then(|| u64::from_le_bytes(id.device_luid))
        });
        instance.destroy_instance(None);
        first.map_err(failed)?.ok_or_else(|| "Vulkan names no GPU that Direct3D has too".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_a_driver_only_where_there_is_a_choice() {
        let gpu = |vendor| Gpu { luid: 0, vendor, software: false };
        let intel = gpu(0x8086);
        let warp = Gpu { software: true, ..gpu(0x1414) };
        assert_eq!(driver(&[gpu(NVIDIA), intel, warp]), Some("*nv-vk*"));
        assert_eq!(driver(&[gpu(AMD), intel]), Some("*amd-vulkan*"));
        for alone in [vec![], vec![warp], vec![gpu(NVIDIA), warp], vec![gpu(AMD), gpu(AMD)]] {
            assert_eq!(driver(&alone), None, "{alone:?}");
        }
        // The fast one's driver has no known name.
        assert_eq!(driver(&[intel, gpu(NVIDIA)]), None);
    }

    #[test]
    fn windows_always_has_a_software_gpu() {
        let gpus = gpus();
        assert!(gpus.iter().any(|gpu| gpu.software), "{gpus:?}");
    }
}
