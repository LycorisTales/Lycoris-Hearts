//! Memory figures for diagnostics: what the game's Metal device has
//! allocated, and the process's footprint as the system counts it.

/// Bytes the Metal device behind `device` has allocated, or `None` when it is
/// not a Metal device.
pub fn metal_allocated(device: &wgpu::Device) -> Option<u64> {
    // SAFETY: the device is only read through the guard, which destroys
    // nothing and is dropped here.
    let hal = unsafe { device.as_hal::<wgpu::hal::api::Metal>() }?;
    // SAFETY: `currentAllocatedSize` is a read-only NSUInteger property of
    // every MTLDevice.
    let bytes: usize = unsafe { objc2::msg_send![&**hal.raw_device(), currentAllocatedSize] };
    u64::try_from(bytes).ok()
}

/// The process's physical footprint and the part of it held compressed, in
/// bytes.
pub struct Footprint {
    pub footprint: u64,
    pub compressed: u64,
}

/// This process's footprint, or `None` when the kernel does not report it.
pub fn footprint() -> Option<Footprint> {
    // `task_vm_info` through `phys_footprint`, in 32-bit words.
    const TASK_VM_INFO: libc::task_flavor_t = 22;
    const WORDS: usize = 38;
    const COMPRESSED: usize = 30;
    const PHYS_FOOTPRINT: usize = 36;
    let mut info: [libc::integer_t; WORDS] = [0; WORDS];
    let mut count = WORDS as libc::mach_msg_type_number_t;
    // SAFETY: the kernel writes at most `count` words into `info`, which
    // holds that many.
    #[allow(deprecated)]
    let status = unsafe {
        libc::task_info(
            libc::mach_task_self(),
            TASK_VM_INFO,
            info.as_mut_ptr(),
            &mut count,
        )
    };
    if status != libc::KERN_SUCCESS || (count as usize) < WORDS {
        return None;
    }
    let field = |word: usize| {
        let mut bytes = [0u8; 8];
        bytes[..4].copy_from_slice(&info[word].to_ne_bytes());
        bytes[4..].copy_from_slice(&info[word + 1].to_ne_bytes());
        u64::from_ne_bytes(bytes)
    };
    Some(Footprint {
        footprint: field(PHYS_FOOTPRINT),
        compressed: field(COMPRESSED),
    })
}
