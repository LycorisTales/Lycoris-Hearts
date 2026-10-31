//! Metal shading language modules, which wgpu hands to Metal untranslated.
use std::borrow::Cow;

/// A shader module from Metal source exporting the render entry point
/// `entry`. The device needs `Features::PASSTHROUGH_SHADERS`. wgpu neither
/// parses nor validates the source: the caller vouches for it, including
/// resource slots (`[[buffer(n)]]` and the like) equal to those wgpu-hal's
/// pipeline layout assigns, and stage interfaces that match the other stage.
/// A compile failure is reported as a device error, so create it inside an
/// error scope.
pub fn msl_module(
    device: &wgpu::Device,
    label: &str,
    source: &str,
    entry: &str,
) -> wgpu::ShaderModule {
    // SAFETY: wgpu's contract for passthrough source is the one documented
    // above, which callers uphold; nothing here retains the borrowed text.
    unsafe {
        device.create_shader_module_passthrough(wgpu::ShaderModuleDescriptorPassthrough {
            label: Some(label),
            entry_points: Cow::Owned(vec![wgpu::PassthroughShaderEntryPoint {
                name: Cow::Owned(entry.to_owned()),
                workgroup_size: (0, 0, 0),
            }]),
            msl: Some(Cow::Borrowed(source)),
            ..Default::default()
        })
    }
}
