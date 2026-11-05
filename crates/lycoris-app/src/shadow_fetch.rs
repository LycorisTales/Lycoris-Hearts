//! Ordered shadow batches in one render pass on Apple GPUs.
//!
//! Each batch resolves against the colour the previous batch left. The
//! portable path (`shadow_pass::encode`) therefore reads it from the other of
//! two ping-pong slots, one render pass and carried copy per batch, and a
//! tile-based Apple GPU pays a whole-target load and store for each of those
//! passes. Through framebuffer fetch the prime and the resolve read their own
//! sample of the attachment instead, so a scene's batches share one pass
//! (`shadow_pass::encode_scene_fetched`).
//!
//! `prime_stencil` and `shadow_colour` are translated the way `scene_fetch`
//! translates `fs_feedback`: naga with wgpu-hal's options, only the
//! attachment read becoming a `[[color(0)]]` argument. A device uses the
//! result only after its single pass drew `shadow_stencil`'s fixture exactly
//! as the ping-pong path does.
use crate::scene_pass::fetch::{fragment_msl, wire_framebuffer};
use crate::shadow_resolve::{COLOUR_FETCH_ENTRY, PRIME_FETCH_ENTRY};
#[cfg(target_vendor = "apple")]
use egui_wgpu::wgpu;

const PRIME_READ: &str =
    "textureLoad(destination, vec2<i32>(input.position.xy), SHADOW_SAMPLE_INDEX)";
const COLOUR_READ: &str = "textureLoad(destination, vec2<i32>(position.xy), SHADOW_SAMPLE_INDEX)";

/// `shadow_resolve.wgsl` with `prime_stencil` and `shadow_colour` again as the
/// fetch entries, reading the private `gs_fetched` instead of the texture.
fn fetch_wgsl(samples: u32) -> Result<String, String> {
    let source = include_str!("shadow_resolve.wgsl");
    let renamed = |entry: &str, read: &str, name: &str| -> Result<String, String> {
        let start = source
            .find(&format!("@fragment fn {entry}("))
            .ok_or_else(|| format!("the shadow shader has no {entry}"))?;
        let end = start
            + source[start..]
                .find("\n}")
                .ok_or_else(|| format!("{entry} has no end"))?
            + 2;
        let function = &source[start..end];
        if function.matches(read).count() != 1 {
            return Err(format!("{entry}'s attachment read changed"));
        }
        Ok(function
            .replacen(&format!("fn {entry}("), &format!("fn {name}("), 1)
            .replacen(read, "gs_fetched", 1))
    };
    let prime = renamed("prime_stencil", PRIME_READ, PRIME_FETCH_ENTRY)?;
    let colour = renamed("shadow_colour", COLOUR_READ, COLOUR_FETCH_ENTRY)?;
    let combined = format!(
        "{}\n{source}\nvar<private> gs_fetched: vec4<f32>;\n{prime}\n{colour}\n",
        crate::shadow_resolve::SHADOW_COUNTER_WGSL
    );
    Ok(crate::shadow_resolve::sample_frequency_source(
        &combined, samples,
    ))
}

/// The fragment slots wgpu-hal's Metal layout gives the single-pass
/// pipelines: their one bind group holds only the batch parameters (binding
/// 1), the first buffer.
fn resources(entry: &str) -> naga::back::msl::EntryPointResources {
    let binding = naga::ResourceBinding {
        group: 0,
        binding: 1,
    };
    let parameters = naga::back::msl::BindTarget {
        buffer: Some(0),
        ..Default::default()
    };
    naga::back::msl::EntryPointResources {
        resources: (entry == COLOUR_FETCH_ENTRY)
            .then_some((binding, parameters))
            .into_iter()
            .collect(),
        immediates_buffer: None,
        sizes_buffer: None,
    }
}

/// The MSL for [`PRIME_FETCH_ENTRY`] and [`COLOUR_FETCH_ENTRY`] at `samples`.
pub(crate) fn fetch_msl(samples: u32) -> Result<[String; 2], String> {
    let wgsl = fetch_wgsl(samples)?;
    let msl = |entry| wire_framebuffer(&fragment_msl(&wgsl, entry, resources(entry))?, entry);
    Ok([msl(PRIME_FETCH_ENTRY)?, msl(COLOUR_FETCH_ENTRY)?])
}

/// The single-pass modules when this device draws the shadow fixture with
/// them exactly as the ping-pong path does at `samples`.
/// `LYCORIS_FRAMEBUFFER_FETCH=0` keeps the ping-pong path.
#[cfg(target_vendor = "apple")]
pub(crate) fn qualify(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
) -> Option<crate::shadow_resolve::FetchModules> {
    use crate::scene_pass::ordered_alpha_admission::scoped_attempt;
    let outcome = (|| {
        if std::env::var_os("LYCORIS_FRAMEBUFFER_FETCH").is_some_and(|value| value == "0") {
            return Err("disabled by LYCORIS_FRAMEBUFFER_FETCH".to_owned());
        }
        if !device
            .features()
            .contains(wgpu::Features::PASSTHROUGH_SHADERS)
        {
            return Err("the device has no passthrough shaders".to_owned());
        }
        let [prime, colour] = fetch_msl(samples)?;
        let modules = scoped_attempt(device, || {
            Ok(crate::shadow_resolve::FetchModules {
                prime: lycoris_platform::metal::msl_module(
                    device,
                    "shadow prime framebuffer fetch",
                    &prime,
                    PRIME_FETCH_ENTRY,
                ),
                colour: lycoris_platform::metal::msl_module(
                    device,
                    "shadow colour framebuffer fetch",
                    &colour,
                    COLOUR_FETCH_ENTRY,
                ),
            })
        })?;
        let resolve = scoped_attempt(device, || {
            Ok(crate::shadow_resolve::ShadowResolve::new(device, samples)
                .with_fetch(device, &modules))
        })?;
        scoped_attempt(device, || {
            crate::shadow_stencil::check_carried_copy_with(device, queue, samples, &resolve, false)
                .map_err(|error| error.to_string())
        })?;
        Ok(modules)
    })();
    match outcome {
        Ok(modules) => {
            eprintln!("Shadows: one fetched pass per scene qualified at {samples}x");
            Some(modules)
        }
        Err(error) => {
            eprintln!("Shadows: fetched pass not used at {samples}x: {error}");
            None
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/shadow_fetch.rs"]
mod tests;
