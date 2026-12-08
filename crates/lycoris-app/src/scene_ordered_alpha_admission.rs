//! Per-device self-test that decides whether the exact ordered Alpha path runs.
//! RenderState/headless contexts carry the actual Device and Queue together with
//! the test result. Model names, driver strings and process-global Device IDs
//! never decide it.
use egui_wgpu::{RenderState, wgpu};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

#[path = "scene_ordered_alpha_mask_check.rs"]
mod mask_check;

const BUDGET: Duration = Duration::from_secs(5);
// One bit per stored-sample count; each bit equals its count.
const MODE_1: u8 = 1;
const MODE_2: u8 = 2;
const MODE_4: u8 = 4;
const MODE_8: u8 = 8;
const SAMPLE_COUNTS: [u32; 4] = [1, 2, 4, 8];
/// Startup self-test order: the shipped counts before the optional ones.
const QUALIFICATION_ORDER: [u32; 4] = [1, 4, 2, 8];
const ARENA_BYTES: u64 = 64 * 1024 * 1024;

/// The handles and the self-test result travel together. An owned scene constructor
/// derives both handles from this context; it accepts no second Device/Queue.
#[derive(Clone)]
pub struct Owner(Arc<Admission>);
struct Admission {
    device: wgpu::Device,
    queue: wgpu::Queue,
    modes: AtomicU8,
    targets: super::ordered_alpha::gpu::SharedTargets,
    /// Framebuffer-fetch Alpha per sample count: the module that passed its check, or
    /// `None` once it failed (`fetch`).
    fetch: std::sync::Mutex<Vec<(u32, Option<wgpu::ShaderModule>)>>,
    /// The single shadow pass per sample count, the same way
    /// (`shadow_fetch`).
    shadow_fetch: std::sync::Mutex<Vec<(u32, Option<crate::shadow_resolve::FetchModules>)>>,
}
impl Owner {
    pub(crate) fn device(&self) -> &wgpu::Device {
        &self.0.device
    }
    pub(crate) fn queue(&self) -> &wgpu::Queue {
        &self.0.queue
    }
    /// The framebuffer-fetch module for `samples`, built and checked once per
    /// device by `qualify`.
    #[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
    pub(super) fn fetch_module(
        &self,
        samples: u32,
        qualify: impl FnOnce() -> Option<wgpu::ShaderModule>,
    ) -> Option<wgpu::ShaderModule> {
        let mut known = self
            .0
            .fetch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, module)) = known.iter().find(|(count, _)| *count == samples) {
            return module.clone();
        }
        let module = qualify();
        known.push((samples, module.clone()));
        module
    }
    /// The single shadow pass's modules for `samples`, built and checked once
    /// per device by `qualify`.
    #[cfg_attr(not(target_vendor = "apple"), allow(dead_code))]
    pub(crate) fn shadow_fetch(
        &self,
        samples: u32,
        qualify: impl FnOnce() -> Option<crate::shadow_resolve::FetchModules>,
    ) -> Option<crate::shadow_resolve::FetchModules> {
        let mut known = self
            .0
            .shadow_fetch
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, modules)) = known.iter().find(|(count, _)| *count == samples) {
            return modules.clone();
        }
        let modules = qualify();
        known.push((samples, modules.clone()));
        modules
    }
    /// The engine targets every scene on this device shares.
    pub(super) fn targets(&self) -> super::ordered_alpha::gpu::SharedTargets {
        self.0.targets.clone()
    }
    pub(crate) fn supports(&self, samples: u32) -> bool {
        let bit = mode(samples);
        bit != 0 && self.0.modes.load(Ordering::Acquire) & bit != 0
    }
    /// Terminal failure for this owner; unrelated render devices are unaffected.
    pub(super) fn revoke(&self) {
        self.0.modes.store(0, Ordering::Release);
    }
    fn legacy(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        Self(Arc::new(Admission {
            device: device.clone(),
            queue: queue.clone(),
            modes: AtomicU8::new(0),
            targets: Default::default(),
            fetch: Default::default(),
            shadow_fetch: Default::default(),
        }))
    }
}
fn mode(samples: u32) -> u8 {
    match samples {
        1 => MODE_1,
        2 => MODE_2,
        4 => MODE_4,
        8 => MODE_8,
        _ => 0,
    }
}

/// Explicit zero/off turns the path off, so one binary can be compared with and
/// without it. No environment value can bypass native capabilities or the
/// finite arithmetic self-test.
pub(crate) fn requested() -> bool {
    std::env::var_os("LYCORIS_ORDERED_ALPHA").is_none_or(|value| value == "1" || value == "auto")
}

/// Grouped draws: with `@builtin(primitive_index)` the collector draws a
/// batch's adjacent compatible triangles in one call instead of one each.
/// A busy battle's ~2,970 ordered triangles take 117 draws instead of 2,970,
/// which noticeably shortens the encoder's `finish`.
/// `LYCORIS_ORDERED_ALPHA_GROUP_DRAWS=0` keeps one draw per triangle. Preserve
/// the complete existing device descriptor callback, including timestamp
/// features and requested limits.
///
/// Hardware Alpha also asks for dual-source blending, which keeps the alpha
/// byte a see-through record writes.
pub(crate) fn configure(setup: &mut egui_wgpu::WgpuSetupCreateNew) {
    let group_draws =
        std::env::var_os("LYCORIS_ORDERED_ALPHA_GROUP_DRAWS").is_none_or(|value| value != "0");
    let previous = setup.device_descriptor.clone();
    setup.device_descriptor = Arc::new(move |adapter| {
        let mut descriptor = previous(adapter);
        if group_draws && adapter.features().contains(wgpu::Features::PRIMITIVE_INDEX) {
            descriptor.required_features |= wgpu::Features::PRIMITIVE_INDEX;
        }
        if adapter
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING)
        {
            descriptor.required_features |= wgpu::Features::DUAL_SOURCE_BLENDING;
        }
        descriptor
    });
}

/// FrameSurface calls this once at device creation, before any music/picture
/// clock starts. Scene rebuilds never call it and never repeat GPU readbacks.
pub(crate) fn install(render: &RenderState, compiler_policy: String) {
    if render
        .renderer
        .read()
        .callback_resources
        .get::<Owner>()
        .is_some()
    {
        return;
    }
    let owner = qualify(
        &render.adapter,
        &render.device,
        &render.queue,
        compiler_policy,
    );
    render.renderer.write().callback_resources.insert(owner);
}

/// Clone the explicit renderer context without holding its lock during GPU work.
/// A caller without startup registration gets a context with ordered Alpha off,
/// never a guessed result or a fresh self-test in the middle of a frame.
pub fn for_render(render: &RenderState) -> Owner {
    render
        .renderer
        .read()
        .callback_resources
        .get::<Owner>()
        .cloned()
        .unwrap_or_else(|| Owner::legacy(&render.device, &render.queue))
}

/// Headless owners and fixtures keep this same context alongside their work.
/// Arguments must come from the single actual adapter.request_device result,
/// as they do in FrameSurface and the explicit headless owner seams.
pub fn qualify(
    adapter: &wgpu::Adapter,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    compiler_policy: String,
) -> Owner {
    let started = Instant::now();
    let result = if !requested() {
        Err("disabled by LYCORIS_ORDERED_ALPHA".to_owned())
    } else {
        Capabilities::read(adapter, device)
            .modes()
            .and_then(|modes| {
                let deadline = started + BUDGET;
                let (send, receive) = mpsc::sync_channel(QUALIFICATION_ORDER.len());
                let device = device.clone();
                let queue = queue.clone();
                std::thread::Builder::new()
                    .name("lycoris-alpha-qualification".into())
                    .spawn(move || {
                        // Each count is checked on its own, the shipped 1x and
                        // 4x first, so a failing or slow 2x/8x check cannot
                        // take the default picture off ordered Alpha.
                        for samples in QUALIFICATION_ORDER {
                            if modes & mode(samples) == 0 {
                                continue;
                            }
                            let result = scoped_attempt(&device, || {
                                mask_check::run(&device, &queue, samples, deadline)
                            })
                            .map(|()| mode(samples));
                            // Only the caller builds the result. A late worker
                            // cannot mutate it or enable a path after the deadline.
                            if send.send(result).is_err() {
                                return;
                            }
                        }
                    })
                    .map_err(|error| format!("qualification worker: {error}"))?;
                let mut passed = 0;
                let mut failures = Vec::new();
                while let Ok(result) =
                    receive.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                {
                    if Instant::now() >= deadline {
                        break;
                    }
                    match result {
                        Ok(bit) => passed |= bit,
                        Err(error) => failures.push(error),
                    }
                }
                if passed == 0 {
                    return Err(failures
                        .pop()
                        .unwrap_or_else(|| "qualification startup deadline elapsed".to_owned()));
                }
                Ok(passed)
            })
    };
    let info = device.adapter_info();
    let modes = match result {
        Ok(modes) => {
            eprintln!(
                "ORDEREDALPHA admission=ready backend={:?} adapter={:?} dx12_compiler_policy={:?} samples1={} samples2={} samples4={} samples8={} mask_transitions_per_lane=11264 elapsed_ms={:.3}",
                info.backend,
                info.name,
                compiler_policy,
                modes & MODE_1 != 0,
                modes & MODE_2 != 0,
                modes & MODE_4 != 0,
                modes & MODE_8 != 0,
                started.elapsed().as_secs_f64() * 1000.0
            );
            modes
        }
        Err(reason) => {
            eprintln!(
                "ORDEREDALPHA admission=legacy backend={:?} adapter={:?} dx12_compiler_policy={:?} reason={:?}",
                info.backend, info.name, compiler_policy, reason
            );
            0
        }
    };
    Owner(Arc::new(Admission {
        device: device.clone(),
        queue: queue.clone(),
        modes: AtomicU8::new(modes),
        targets: Default::default(),
        fetch: Default::default(),
        shadow_fetch: Default::default(),
    }))
}

/// Catch optional-pipeline validation on its creating thread. Device loss is
/// still reported by the existing application callback and is never hidden.
pub(crate) fn scoped_attempt<T>(
    device: &wgpu::Device,
    action: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let oom = device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
    let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(action));
    // Native wgpu30 pops are immediately ready; no GPU wait is performed here.
    let validation = pollster::block_on(validation.pop());
    let internal = pollster::block_on(internal.pop());
    let oom = pollster::block_on(oom.pop());
    if let Some(error) = validation.or(internal).or(oom) {
        return Err(error.to_string());
    }
    result.map_err(|_| "optional pipeline/qualification panicked".to_owned())?
}

#[derive(Clone)]
struct Capabilities {
    backend: wgpu::Backend,
    flags: wgpu::DownlevelFlags,
    limits: wgpu::Limits,
    formats: [wgpu::TextureFormatFeatures; 3],
}
impl Capabilities {
    fn read(adapter: &wgpu::Adapter, device: &wgpu::Device) -> Self {
        let flags = adapter.get_downlevel_capabilities().flags;
        let features = device.features();
        let actual = [
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Depth24PlusStencil8,
        ];
        let formats = actual.map(|format| {
            let native = adapter.get_texture_format_features(format);
            if features.contains(wgpu::Features::TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES)
                || !flags.contains(wgpu::DownlevelFlags::WEBGPU_TEXTURE_FORMAT_SUPPORT)
            {
                native
            } else {
                let baseline = format.guaranteed_format_features(features);
                wgpu::TextureFormatFeatures {
                    allowed_usages: native.allowed_usages & baseline.allowed_usages,
                    flags: native.flags & baseline.flags,
                }
            }
        });
        Self {
            backend: device.adapter_info().backend,
            flags,
            limits: device.limits(),
            formats,
        }
    }
    fn modes(&self) -> Result<u8, String> {
        use wgpu::{DownlevelFlags as D, TextureFormatFeatureFlags as F, TextureUsages as U};
        // Metal is accepted on the same terms: the capability, limit and
        // mask self-test checks below decide, not the backend's name.
        if !matches!(
            self.backend,
            wgpu::Backend::Dx12 | wgpu::Backend::Vulkan | wgpu::Backend::Metal
        ) {
            return Err("ordered Alpha implementation supports DX12, Vulkan and Metal".into());
        }
        let required = D::COMPUTE_SHADERS | D::FRAGMENT_STORAGE | D::FRAGMENT_WRITABLE_STORAGE;
        if !self.flags.contains(required) {
            return Err(format!(
                "missing native shader capabilities: {:?}",
                required - self.flags
            ));
        }
        use super::ordered_alpha::gpu::{MASK_TARGETS, PROJECTED_UNIFORM_BYTES};
        let l = &self.limits;
        if l.max_storage_buffer_binding_size < ARENA_BYTES
            || l.max_buffer_size < ARENA_BYTES
            || l.max_bind_groups < 4
            || l.max_bind_groups_plus_vertex_buffers < 5
            || l.max_bindings_per_bind_group < 4 + MASK_TARGETS as u32
            || l.max_storage_buffers_per_shader_stage < 3
            || l.max_uniform_buffers_per_shader_stage < 2
            || (l.max_uniform_buffer_binding_size as usize) < PROJECTED_UNIFORM_BYTES
            || l.max_inter_stage_shader_variables < 9
            || (l.max_color_attachments as usize) < MASK_TARGETS
            || (l.max_color_attachment_bytes_per_sample as usize) < 8 * MASK_TARGETS
            || l.max_vertex_buffers < 1
            || l.max_vertex_attributes < 6
            || u64::from(l.max_vertex_buffer_array_stride) < super::VERTEX_STRIDE
            || (l.max_sampled_textures_per_shader_stage as usize) < MASK_TARGETS
            || l.max_samplers_per_shader_stage < 1
            || l.max_compute_invocations_per_workgroup < 64
            || l.max_compute_workgroup_size_x < 8
            || l.max_compute_workgroup_size_y < 8
            || l.max_compute_workgroup_size_z < 1
            || l.max_compute_workgroups_per_dimension < 16
            || l.max_texture_dimension_2d < 128
        {
            return Err("device limits too low for ordered Alpha layout".into());
        }
        if !self.formats[0]
            .allowed_usages
            .contains(U::RENDER_ATTACHMENT | U::TEXTURE_BINDING)
            || !self.formats[0].flags.contains(F::BLENDABLE)
            || !self.formats[1]
                .allowed_usages
                .contains(U::RENDER_ATTACHMENT | U::TEXTURE_BINDING)
            || !self.formats[2]
                .allowed_usages
                .contains(U::RENDER_ATTACHMENT)
        {
            return Err("native/effective mask, scene or depth format usage is unsupported".into());
        }
        let mut modes = 0;
        for samples in SAMPLE_COUNTS {
            if samples > 1
                && (!self.flags.contains(D::MULTISAMPLED_SHADING)
                    || !self.formats[1].flags.contains(F::MULTISAMPLE_RESOLVE))
            {
                continue;
            }
            if self
                .formats
                .iter()
                .all(|format| format.flags.sample_count_supported(samples))
            {
                modes |= mode(samples);
            }
        }
        if modes == 0 {
            Err("no supported 1x/2x/4x/8x stored-sample mode".into())
        } else {
            Ok(modes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn caps() -> Capabilities {
        Capabilities {
            backend: wgpu::Backend::Vulkan,
            flags: wgpu::DownlevelFlags::all(),
            limits: wgpu::Limits::default(),
            formats: [
                wgpu::TextureFormat::Rgba16Float,
                wgpu::TextureFormat::Rgba8Unorm,
                wgpu::TextureFormat::Depth24PlusStencil8,
            ]
            .map(|format| {
                // The baseline guarantees 4x only; advertise 2x/8x as a native adapter may.
                let mut features = format.guaranteed_format_features(wgpu::Features::empty());
                features.flags |= wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X2
                    | wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X8;
                features
            }),
        }
    }
    #[test]
    fn fragment_write_read_and_compute_are_independent_requirements() {
        for missing in [
            wgpu::DownlevelFlags::FRAGMENT_WRITABLE_STORAGE,
            wgpu::DownlevelFlags::FRAGMENT_STORAGE,
            wgpu::DownlevelFlags::COMPUTE_SHADERS,
        ] {
            let mut caps = caps();
            caps.flags.remove(missing);
            assert!(caps.modes().is_err());
        }
    }
    #[test]
    fn every_sample_count_all_formats_support_is_a_mode() {
        let mut caps = caps();
        assert_eq!(caps.modes().unwrap(), MODE_1 | MODE_2 | MODE_4 | MODE_8);
        caps.formats[2]
            .flags
            .remove(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X8);
        assert_eq!(caps.modes().unwrap(), MODE_1 | MODE_2 | MODE_4);
    }
    #[test]
    fn sample_shading_and_resolve_are_required_for_every_multisampled_count() {
        let mut shading = caps();
        shading
            .flags
            .remove(wgpu::DownlevelFlags::MULTISAMPLED_SHADING);
        let mut resolve = caps();
        resolve.formats[1]
            .flags
            .remove(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_RESOLVE);
        for caps in [shading, resolve] {
            assert_eq!(caps.modes().unwrap(), MODE_1);
        }
    }
    #[test]
    fn created_device_arena_limit_is_enforced() {
        let mut caps = caps();
        caps.limits.max_storage_buffer_binding_size = ARENA_BYTES - 1;
        assert!(caps.modes().is_err());
    }
}
