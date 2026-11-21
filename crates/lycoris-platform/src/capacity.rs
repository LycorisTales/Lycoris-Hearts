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
/// at most: Metal's recommended working set, or DXGI's local budget. `None`
/// on any other backend.
#[cfg(any(target_vendor = "apple", windows))]
#[must_use]
pub fn graphics_bytes(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Option<u64> {
    #[cfg(target_vendor = "apple")]
    {
        let _ = adapter;
        apple::graphics_bytes(device)
    }
    #[cfg(windows)]
    {
        let _ = device;
        windows::graphics_bytes(adapter)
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
    use windows::Win32::{
        Graphics::Dxgi::DXGI_MEMORY_SEGMENT_GROUP_LOCAL,
        System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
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

    pub(super) fn graphics_bytes(adapter: &wgpu::Adapter) -> Option<u64> {
        // SAFETY: the adapter is only read through the guard, which destroys
        // nothing and is dropped here.
        let hal = unsafe { adapter.as_hal::<wgpu::hal::api::Dx12>() }?;
        let info = hal
            .raw_adapter()
            .query_video_memory_info(DXGI_MEMORY_SEGMENT_GROUP_LOCAL)
            .ok()?;
        (info.Budget != 0).then_some(info.Budget)
    }
}
