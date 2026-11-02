//! Which MSAA sample counts the offscreen game picture can use on an adapter.
//!
//! WebGPU guarantees 1x and 4x only. 2x and 8x are per adapter and per format,
//! and wgpu validates them against the adapter only when the device was created
//! with `TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`, which [`configure`] requests.
use egui_wgpu::wgpu;
use std::sync::Arc;

/// Every multisampled attachment format the picture path creates, and whether
/// that path resolves it.
const PICTURE_FORMATS: [(wgpu::TextureFormat, bool); 3] = [
    // scene_pass::COLOUR_FORMAT: geometry_view's MSAA colour and shadow MSAA,
    // scene_feedback's GS destination snapshot and scene_pass's multipass
    // colour; the target of scene records, shadow stencil/volume/resolve,
    // light/lens flare, persistence, myopia, wave filter and the DoF composite.
    // Resolved into the 1x picture (geometry_view, multipass, flares, DoF).
    (wgpu::TextureFormat::Rgba8Unorm, true),
    // scene_pass::DEPTH_FORMAT: geometry_view's depth and the multipass depth;
    // the depth/stencil state of scene records, shadow stencil/volume/resolve,
    // myopia and wave filter. Never resolved.
    (wgpu::TextureFormat::Depth24PlusStencil8, false),
    // scene_ordered_alpha_gpu's MASK_FORMAT: the ordered Alpha acceptance masks.
    // Never resolved.
    (wgpu::TextureFormat::Rgba16Float, false),
];

/// The device feature 2x and 8x need, when the adapter offers it.
fn device_features(adapter: &wgpu::Adapter) -> wgpu::Features {
    adapter.features() & wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES
}

/// Request [`device_features`] while preserving the existing descriptor.
pub(crate) fn configure(setup: &mut egui_wgpu::WgpuSetupCreateNew) {
    let ordinary = Arc::clone(&setup.device_descriptor);
    setup.device_descriptor = Arc::new(move |adapter| {
        let mut descriptor = ordinary(adapter);
        descriptor.required_features |= device_features(adapter);
        descriptor
    });
}

/// The format flags wgpu validates a device created with `features` against:
/// the adapter's own with the adapter-specific feature or on a downlevel
/// adapter, otherwise the WebGPU baseline.
fn effective_flags(
    adapter: &wgpu::Adapter,
    features: wgpu::Features,
    format: wgpu::TextureFormat,
) -> wgpu::TextureFormatFeatureFlags {
    let native = adapter.get_texture_format_features(format).flags;
    if features.contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
        || !adapter
            .get_downlevel_capabilities()
            .flags
            .contains(wgpu::DownlevelFlags::WEBGPU_TEXTURE_FORMAT_SUPPORT)
    {
        native
    } else {
        native & format.guaranteed_format_features(features).flags
    }
}

/// The largest of 8, 4, 2 and 1 samples, no more than `requested`, that every
/// format in [`PICTURE_FORMATS`] supports, with resolve where the path
/// resolves and per-sample shading for any multisampled count. Assumes the
/// device was created through [`configure`].
/// The highest picture sample count this run's adapter supports, once the
/// game has created its device; 8 until then. Settings offers no MSAA level
/// above it (Apple GPUs stop at 4x).
static SAMPLE_CEILING: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(8);

pub(crate) fn sample_ceiling() -> u32 {
    SAMPLE_CEILING.load(std::sync::atomic::Ordering::Relaxed)
}

/// Record [`sample_ceiling`] for the adapter the game draws with.
pub(crate) fn record_sample_ceiling(adapter: &wgpu::Adapter) {
    SAMPLE_CEILING.store(
        supported_picture_samples(adapter, 8),
        std::sync::atomic::Ordering::Relaxed,
    );
}

pub(crate) fn supported_picture_samples(adapter: &wgpu::Adapter, requested: u32) -> u32 {
    let features = device_features(adapter);
    let shading = adapter
        .get_downlevel_capabilities()
        .flags
        .contains(wgpu::DownlevelFlags::MULTISAMPLED_SHADING);
    let formats = PICTURE_FORMATS
        .map(|(format, resolves)| (effective_flags(adapter, features, format), resolves));
    largest(requested, shading, &formats)
}

fn largest(
    requested: u32,
    shading: bool,
    formats: &[(wgpu::TextureFormatFeatureFlags, bool)],
) -> u32 {
    [8, 4, 2]
        .into_iter()
        .filter(|&count| shading && count <= requested)
        .find(|&count| {
            formats.iter().all(|&(flags, resolves)| {
                flags.sample_count_supported(count)
                    && (!resolves
                        || flags.contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE))
            })
        })
        .unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn largest_count_every_format_supports_at_or_below_the_request() {
        use wgpu::TextureFormatFeatureFlags as F;
        let mut formats = PICTURE_FORMATS.map(|(format, resolves)| {
            let baseline = format.guaranteed_format_features(wgpu::Features::empty());
            (baseline.flags, resolves)
        });
        // The WebGPU baseline: 4x only.
        assert_eq!(largest(8, true, &formats), 4);
        assert_eq!(largest(2, true, &formats), 1);
        for (flags, _) in &mut formats {
            *flags |= F::MULTISAMPLE_X2 | F::MULTISAMPLE_X8;
        }
        assert_eq!(largest(8, true, &formats), 8);
        assert_eq!(largest(2, true, &formats), 2);
        assert_eq!(largest(8, false, &formats), 1);
        formats[0].0.remove(F::MULTISAMPLE_RESOLVE);
        assert_eq!(largest(8, true, &formats), 1);
    }
}
