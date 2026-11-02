//! Exact GS Alpha on Apple GPUs through framebuffer fetch.
//!
//! The GS blends `((Cs - Cd) * As >> 7) + Cd` on integer bytes, which no
//! fixed-function blend reproduces, so the scene reads Cd in the shader from a
//! snapshot of the target: one pass per dependency layer, or the ordered-Alpha
//! engine. A tile-based Apple GPU pays a whole-target load and store for each
//! of those pass breaks. It can instead hand a fragment shader its own sample
//! of the colour attachment, in primitive order (programmable blending), so
//! Alpha draws stay in the ordinary pass.
//!
//! wgpu has no such shader input. `fs_feedback` is therefore translated here
//! to MSL with the naga wgpu itself uses and the options wgpu-hal passes it,
//! so `shade_fragment` and the blend compile to the same code, and only its
//! snapshot read becomes a `[[color(0)]]` argument. The result is created as a
//! passthrough module (`lycoris_platform::metal`).
use super::*;

const FEEDBACK: &str = "@fragment\nfn fs_feedback(";
const SNAPSHOT_READ: &str = "textureLoad(destination, vec2<i32>(input.clip.xy), GS_SAMPLE_INDEX)";

/// `fs_feedback` again as `fs_fetch`, reading the private `gs_fetched`
/// instead of the snapshot. The generated MSL fills `gs_fetched` from the
/// attachment.
fn fetch_wgsl(samples: u32) -> Result<String, String> {
    let source = include_str!("scene_pass.wgsl");
    let start = source
        .find(FEEDBACK)
        .ok_or("scene shader has no fs_feedback entry")?;
    let feedback = &source[start..];
    if feedback.matches(SNAPSHOT_READ).count() != 1 || !feedback.trim_end().ends_with('}') {
        return Err("fs_feedback's snapshot read changed".to_owned());
    }
    let fetch = feedback
        .replacen("fn fs_feedback(", &format!("fn {FETCH_ENTRY}("), 1)
        .replacen(SNAPSHOT_READ, "gs_fetched", 1);
    let combined = format!("{source}\nvar<private> gs_fetched: vec4<f32>;\n{fetch}");
    Ok(scene_feedback::sample_frequency_source(&combined, samples))
}

/// The resource slots wgpu-hal's Metal pipeline layout gives the fragment
/// stage of the scene layout (camera; material texture and sampler; GS
/// destination), counted per kind in group and binding order.
fn fragment_resources() -> naga::back::msl::EntryPointResources {
    use naga::back::msl::{BindSamplerTarget, BindTarget};
    let binding = |group, binding| naga::ResourceBinding { group, binding };
    let resources = [
        (
            binding(0, 0),
            BindTarget {
                buffer: Some(0),
                ..Default::default()
            },
        ),
        (
            binding(1, 0),
            BindTarget {
                texture: Some(0),
                ..Default::default()
            },
        ),
        (
            binding(1, 1),
            BindTarget {
                sampler: Some(BindSamplerTarget::Resource(0)),
                ..Default::default()
            },
        ),
        (
            binding(2, 0),
            BindTarget {
                texture: Some(1),
                ..Default::default()
            },
        ),
    ];
    naga::back::msl::EntryPointResources {
        resources: resources.into_iter().collect(),
        immediates_buffer: None,
        sizes_buffer: None,
    }
}

/// naga's MSL for `fs_fetch`, before the fetch is wired in.
fn generated_msl(samples: u32) -> Result<String, String> {
    fragment_msl(&fetch_wgsl(samples)?, FETCH_ENTRY, fragment_resources())
}

/// naga's MSL for the fragment entry point `entry` of `wgsl`, with the
/// options wgpu-hal passes it and `resources` as that entry's slots.
pub(crate) fn fragment_msl(
    wgsl: &str,
    entry: &str,
    resources: naga::back::msl::EntryPointResources,
) -> Result<String, String> {
    let module = naga::front::wgsl::parse_str(wgsl).map_err(|error| error.emit_to_string(wgsl))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|error| format!("{error:?}"))?;
    // wgpu-hal's options for a checked module (the default runtime checks).
    let restrict = naga::proc::BoundsCheckPolicy::Restrict;
    let options = naga::back::msl::Options {
        lang_version: (2, 3),
        inline_samplers: Default::default(),
        spirv_cross_compatibility: false,
        fake_missing_bindings: false,
        per_entry_point_map: [(entry.to_owned(), resources)].into_iter().collect(),
        bounds_check_policies: naga::proc::BoundsCheckPolicies {
            index: restrict,
            buffer: restrict,
            image_load: restrict,
            binding_array: naga::proc::BoundsCheckPolicy::Unchecked,
        },
        zero_initialize_workgroup_memory: true,
        force_loop_bounding: true,
        task_dispatch_limits: None,
        mesh_shader_primitive_indices_clamp: true,
        emit_int_div_checks: true,
        ray_query_initialization_tracking: true,
    };
    let pipeline = naga::back::msl::PipelineOptions {
        entry_point: Some((naga::ShaderStage::Fragment, entry.to_owned())),
        allow_and_force_point_size: false,
        vertex_pulling_transform: true,
        vertex_buffer_mappings: Vec::new(),
        binding_array_length_map: Default::default(),
    };
    naga::back::msl::write_string(&module, &info, &options, &pipeline)
        .map(|(source, _)| source)
        .map_err(|error| format!("{error:?}"))
}

/// The MSL with the fetch wired in: `fs_fetch` takes its sample of colour
/// attachment 0 as `gs_framebuffer`, and `gs_fetched` starts as that value.
pub(super) fn fetch_msl(samples: u32) -> Result<String, String> {
    wire_framebuffer(&generated_msl(samples)?, FETCH_ENTRY)
}

/// `source` (naga's MSL for the one fragment entry `entry`, which reads the
/// private `gs_fetched`) with `entry` taking its sample of colour attachment
/// 0 as `gs_framebuffer`, and `gs_fetched` starting as that value.
pub(crate) fn wire_framebuffer(source: &str, entry: &str) -> Result<String, String> {
    let signature = format!("fragment {entry}Output {entry}(");
    let start = source
        .find(&signature)
        .ok_or_else(|| format!("naga's {entry} signature changed"))?;
    let close = start
        + source[start..]
            .find("\n) {")
            .ok_or_else(|| format!("naga's {entry} argument list changed"))?;
    let declaration = "metal::float4 gs_fetched = {};";
    if source.matches(declaration).count() != 1 {
        return Err("naga's gs_fetched declaration changed".to_owned());
    }
    let wired = format!(
        "{}\n, metal::float4 gs_framebuffer [[color(0)]]{}",
        &source[..close],
        &source[close..]
    );
    Ok(wired.replacen(declaration, "metal::float4 gs_fetched = gs_framebuffer;", 1))
}

/// The fetch module when this device reproduces the GS exactly with it at
/// `samples`: [`check_colour_arithmetic_on`] (rounding, zero and overbright
/// alpha, fog before the blend, FBA, textured) must match the integer rule
/// in every case. `LYCORIS_FRAMEBUFFER_FETCH=0` keeps the snapshot paths.
#[cfg(target_vendor = "apple")]
pub(super) fn qualify(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    samples: u32,
) -> Option<wgpu::ShaderModule> {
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
        let source = fetch_msl(samples)?;
        let module = ordered_alpha_admission::scoped_attempt(device, || {
            Ok(lycoris_platform::metal::msl_module(
                device,
                "scene GS Alpha framebuffer fetch",
                &source,
                FETCH_ENTRY,
            ))
        })?;
        let cases = ordered_alpha_admission::scoped_attempt(device, || {
            check_colour_arithmetic_on(device, queue, samples, Some(&module))
                .map_err(|error| error.to_string())
        })?;
        if let Some(case) = cases
            .iter()
            .find(|case| case.exact && case.observed != case.expected)
        {
            return Err(format!(
                "{} wrote {:?} where the GS gives {:?}",
                case.name, case.observed, case.expected
            ));
        }
        Ok(module)
    })();
    match outcome {
        Ok(module) => {
            eprintln!("GS Alpha: framebuffer fetch qualified at {samples}x");
            Some(module)
        }
        Err(error) => {
            eprintln!("GS Alpha: framebuffer fetch not used at {samples}x: {error}");
            None
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/scene_fetch.rs"]
mod tests;
