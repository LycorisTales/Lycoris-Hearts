//! How much memory the machine and its graphics device have, for a caller
//! sizing a cache to them.

/// The machine's physical memory in bytes, or `None` where the host does not
/// say.
#[must_use]
pub fn system_bytes() -> Option<u64> {
    #[cfg(target_vendor = "apple")]
    return apple::system_bytes();
    #[cfg(windows)]
    return windows::system_bytes();
    #[cfg(not(any(target_vendor = "apple", windows)))]
    {
        // "MemTotal:  16303428 kB"
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let line = text.lines().find(|line| line.starts_with("MemTotal:"))?;
        let kilobytes: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
        kilobytes.checked_mul(1024)
    }
}

/// The bytes the system advises this process to keep on the graphics device
/// at most: Metal's recommended working set; on Windows, DXGI's local budget
/// for the adapter wgpu picked, whatever its backend; elsewhere, Vulkan's
/// device-local heap budget. `None` where none of these says.
#[must_use]
pub fn graphics_bytes(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Option<u64> {
    let _ = (adapter, device);
    #[cfg(target_vendor = "apple")]
    return apple::graphics_bytes(device);
    #[cfg(windows)]
    return windows::graphics_bytes(&adapter.get_info())
        .or_else(|| vulkan::graphics_bytes(adapter));
    #[cfg(not(any(target_vendor = "apple", windows)))]
    vulkan::graphics_bytes(adapter)
}

#[cfg(not(target_vendor = "apple"))]
#[allow(unsafe_code)]
mod vulkan {
    use ash::vk;

    /// The budget of the device's largest device-local heap, from
    /// `VK_EXT_memory_budget`; `None` off Vulkan or without the extension.
    pub(super) fn graphics_bytes(adapter: &wgpu::Adapter) -> Option<u64> {
        // SAFETY: the adapter is only read through the guard, which destroys
        // nothing and is dropped here.
        let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Vulkan>() }?;
        let capabilities = hal.physical_device_capabilities();
        let instance = hal.shared_instance();
        // The query is core from Vulkan 1.1, and the extension must be there
        // for the budget to be filled in.
        if instance.instance_api_version() < vk::API_VERSION_1_1
            || capabilities.properties().api_version < vk::API_VERSION_1_1
            || !capabilities.supports_extension(ash::ext::memory_budget::NAME)
        {
            return None;
        }
        let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
        let mut properties = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
        // SAFETY: the physical device belongs to this instance, both are
        // Vulkan 1.1 or later, and the chained record is the extension's,
        // which the device supports.
        unsafe {
            instance
                .raw_instance()
                .get_physical_device_memory_properties2(hal.raw_physical_device(), &mut properties);
        }
        let memory = properties.memory_properties;
        let heaps = memory.memory_heaps.iter().zip(budget.heap_budget);
        heaps
            .take(memory.memory_heap_count as usize)
            .filter(|(heap, _)| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL))
            .map(|(_, bytes)| bytes)
            .max()
            .filter(|bytes| *bytes != 0)
    }
}

#[cfg(target_vendor = "apple")]
#[allow(unsafe_code)]
mod apple {
    pub(super) fn system_bytes() -> Option<u64> {
        let mut bytes = 0u64;
        let mut size = size_of::<u64>();
        // SAFETY: the name is NUL-terminated, and the kernel writes at most
        // `size` bytes into `bytes`, which holds that many.
        let status = unsafe {
            libc::sysctlbyname(
                c"hw.memsize".as_ptr(),
                std::ptr::from_mut(&mut bytes).cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        (status == 0 && bytes != 0).then_some(bytes)
    }

    pub(super) fn graphics_bytes(device: &wgpu::Device) -> Option<u64> {
        // SAFETY: the device is only read through the guard, which destroys
        // nothing and is dropped here.
        let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }?;
        let raw = &**hal.raw_device();
        // SAFETY: `respondsToSelector:` is answered by every object, and
        // `recommendedMaxWorkingSetSize` is a read-only 64-bit property of
        // the devices that answer to it.
        let bytes: u64 = unsafe {
            let known: bool = objc2::msg_send![
                raw,
                respondsToSelector: objc2::sel!(recommendedMaxWorkingSetSize)
            ];
            if !known {
                return None;
            }
            objc2::msg_send![raw, recommendedMaxWorkingSetSize]
        };
        (bytes != 0).then_some(bytes)
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod windows {
    use windows::{
        Win32::{
            Graphics::Dxgi::{
                CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO,
                IDXGIAdapter3, IDXGIFactory1,
            },
            System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        },
        core::Interface,
    };

    pub(super) fn system_bytes() -> Option<u64> {
        let mut status = MEMORYSTATUSEX {
            dwLength: size_of::<MEMORYSTATUSEX>() as u32,
            ..Default::default()
        };
        // SAFETY: the record is as long as it says and is only written to.
        unsafe { GlobalMemoryStatusEx(&mut status) }.ok()?;
        (status.ullTotalPhys != 0).then_some(status.ullTotalPhys)
    }

    /// DXGI's local budget for the adapter with `info`'s vendor and device,
    /// so it is read whether wgpu drives it through DirectX 12 or Vulkan.
    pub(super) fn graphics_bytes(info: &wgpu::AdapterInfo) -> Option<u64> {
        // SAFETY: the factory and adapters are owned here and only queried;
        // each out-record is as large as its call writes.
        unsafe {
            let factory: IDXGIFactory1 = CreateDXGIFactory1().ok()?;
            for index in 0.. {
                let adapter = factory.EnumAdapters1(index).ok()?;
                let desc = adapter.GetDesc1().ok()?;
                if desc.VendorId != info.vendor || desc.DeviceId != info.device {
                    continue;
                }
                let adapter: IDXGIAdapter3 = adapter.cast().ok()?;
                let mut memory = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
                adapter
                    .QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut memory)
                    .ok()?;
                return (memory.Budget != 0).then_some(memory.Budget);
            }
            None
        }
    }
}
