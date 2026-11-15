//! How many refreshes each picture presented on a DirectX 12 or Vulkan
//! surface stays on screen.

use std::time::Duration;

/// Keeps every vsynced present on `surface` on screen for `refreshes`
/// refreshes of `period`; 1 shows each picture from the next refresh.
/// Returns false, changing nothing, when the surface's backend has no hold.
pub fn set_present_hold(surface: &wgpu::Surface<'_>, refreshes: u32, period: Duration) -> bool {
    #[cfg(windows)]
    {
        // SAFETY: the surface is only read through the guard, which destroys
        // nothing and is dropped here; the setting is an atomic the next
        // present reads.
        if let Some(hal) = unsafe { surface.as_hal::<wgpu::hal::api::Dx12>() } {
            hal.set_present_interval(refreshes);
            return true;
        }
    }
    // SAFETY: as above.
    if let Some(hal) = unsafe { surface.as_hal::<wgpu::hal::api::Vulkan>() } {
        hal.set_present_hold(refreshes, period);
        return true;
    }
    false
}
