use super::*;

/// Explicit hardware verification, also run by the geometry GPU check above.
/// Each backend must execute the comparison; unavailable hardware fails this
/// opt-in test rather than silently skipping part of the evidence.
#[test]
#[ignore = "requires DX12 and Vulkan hardware; run explicitly for shadow clipping verification"]
fn clipped_shadow_gpu_matches_unscissored_reference() -> Result<(), Box<dyn std::error::Error>> {
    for backend in [wgpu::Backends::DX12, wgpu::Backends::VULKAN] {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: backend,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&Default::default()))?;
        let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
        println!("Shadow clipping backend: {:?}", adapter.get_info());
        for samples in [1, 4] {
            check_carried_copy(&device, &queue, samples)?;
        }
    }
    Ok(())
}
