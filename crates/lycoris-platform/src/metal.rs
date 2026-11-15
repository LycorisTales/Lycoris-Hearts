//! Metal shading language modules, which wgpu hands to Metal untranslated,
//! when a frame's drawable reached the screen, and how long each frame stays
//! up before the next replaces it.
use objc2::runtime::ProtocolObject;
use objc2_metal::MTLDrawable;
use std::borrow::Cow;
use std::ptr::NonNull;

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

/// Calls `shown` once the drawable behind the surface texture `texture` has
/// been on screen, with its drawable number and the seconds from this call
/// until it appeared, or `None` when the system dropped it unseen. Call it
/// before presenting `texture`. Returns false, and never calls `shown`, when
/// `texture` is not a Metal drawable.
pub fn when_drawable_shown(
    texture: &wgpu::Texture,
    shown: impl Fn(u64, Option<f64>) + Send + Sync + 'static,
) -> bool {
    // SAFETY: the texture is only read, and the guard, which holds wgpu's
    // snatch lock, is dropped when this returns: before the texture is
    // presented, which takes that lock for writing.
    let Some(hal) = (unsafe { texture.as_hal::<wgpu::hal::api::Metal>() }) else {
        return false;
    };
    let Some(drawable) = hal.raw_drawable() else {
        return false;
    };
    let called = host_seconds();
    let handler: block2::RcBlock<dyn Fn(NonNull<ProtocolObject<dyn MTLDrawable>>)> =
        block2::RcBlock::new(move |drawable: NonNull<ProtocolObject<dyn MTLDrawable>>| {
            // SAFETY: Metal passes the drawable this handler was added to,
            // alive for the call.
            let drawable = unsafe { drawable.as_ref() };
            let at = drawable.presentedTime();
            shown(
                drawable.drawableID() as u64,
                (at > 0.0).then_some(at - called),
            );
        });
    // SAFETY: `handler` is a valid block of the handler's signature; Metal
    // copies it and keeps that copy until it has been called.
    unsafe { drawable.addPresentedHandler(block2::RcBlock::as_ptr(&handler)) };
    true
}

/// Makes every present on `surface` keep the frame before it on screen for
/// at least `seconds`; `None` shows each frame from the next refresh.
/// Returns false, changing nothing, when `surface` is not a Metal surface.
pub fn set_minimum_present_duration(surface: &wgpu::Surface<'_>, seconds: Option<f64>) -> bool {
    // SAFETY: the surface is only read through the guard, which destroys
    // nothing and is dropped here; the setting is an atomic the next present
    // reads.
    let Some(hal) = (unsafe { surface.as_hal::<wgpu::hal::api::Metal>() }) else {
        return false;
    };
    let duration = seconds
        .and_then(|seconds| std::time::Duration::try_from_secs_f64(seconds).ok())
        .unwrap_or_default();
    hal.set_minimum_present_duration(duration);
    true
}

/// The host clock drawables report presentation times on, in seconds.
fn host_seconds() -> f64 {
    #[link(name = "QuartzCore", kind = "framework")]
    unsafe extern "C" {
        safe fn CACurrentMediaTime() -> f64;
    }
    CACurrentMediaTime()
}
