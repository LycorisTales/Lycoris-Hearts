use super::*;
use lycoris_assets::shadow::{HeightProvider, Light};
use std::io;

/// The ping-pong routing, at both accepted sample counts.
///
/// A batch reads the slot the previous one wrote, so no batch may write the
/// slot it reads; and at one sample the last batch has to write the target
/// the caller reads back, because a single-sample attachment carries no
/// resolve. Both are what makes the same pass run at 4x and at 1x.
#[test]
fn the_last_single_sample_batch_writes_the_resolved_target() {
    // Multisampled: strict alternation, every batch in a slot.
    assert_eq!(batch_output(0, 1, 4), Some(1));
    assert_eq!(batch_output(0, 3, 4), Some(1));
    assert_eq!(batch_output(1, 3, 4), Some(0));
    assert_eq!(batch_output(2, 3, 4), Some(1));
    // One sample: the same alternation until the last, which resolves.
    assert_eq!(batch_output(0, 1, 1), None);
    assert_eq!(batch_output(0, 3, 1), Some(1));
    assert_eq!(batch_output(1, 3, 1), Some(0));
    assert_eq!(batch_output(2, 3, 1), None);
    // Whatever the count, a batch never writes the slot it reads, which is
    // `index % 2`.
    for samples in [1, 4] {
        for count in 1..8 {
            for index in 0..count {
                if let Some(slot) = batch_output(index, count, samples) {
                    assert_ne!(slot, index % 2, "batch {index} of {count} at {samples}x");
                }
            }
        }
    }
}

/// The union a batch resolves over, taken from the rectangles themselves.
#[test]
fn the_resolve_union_covers_every_counted_volume() {
    assert_eq!(
        union_rect([Some([10, 10, 5, 5]), Some([100, 40, 20, 20])], 1280, 720),
        [10, 10, 110, 50]
    );
    // A volume with no rectangle keeps the whole target.
    assert_eq!(
        union_rect([Some([10, 10, 5, 5]), None], 1280, 720),
        [0, 0, 1280, 720]
    );
    // An empty rectangle is never drawn and contributes nothing.
    assert_eq!(
        union_rect([Some([10, 10, 5, 5]), Some([4, 4, 0, 9])], 1280, 720),
        [10, 10, 5, 5]
    );
    assert_eq!(union_rect([], 1280, 720), [0, 0, 0, 0]);
}

fn candidate(rect: Option<[u32; 4]>, alpha: u8) -> BatchCandidate {
    BatchCandidate {
        rect,
        rgb: [19, 51, 43],
        alpha,
    }
}

/// Disjoint volumes of one colour share a batch; overlapping ones never do,
/// whatever their colour, because one stencil would darken the overlap once
/// where two batches darken it twice.
#[test]
fn only_disjoint_same_colour_volumes_share_a_batch() {
    let disjoint = [
        candidate(Some([0, 0, 10, 10]), 64),
        candidate(Some([20, 0, 10, 10]), 64),
        candidate(Some([0, 20, 10, 10]), 64),
    ];
    assert_eq!(group_volumes(&disjoint).ok(), Some(vec![vec![0, 1, 2]]));
    // Touching edges are disjoint: the right edge is exclusive.
    assert!(volumes_are_disjoint(
        Some([0, 0, 10, 10]),
        Some([10, 0, 10, 10])
    ));
    // One overlapping pixel is enough to separate them.
    let overlapping = [
        candidate(Some([0, 0, 10, 10]), 64),
        candidate(Some([9, 9, 10, 10]), 64),
    ];
    assert_eq!(
        group_volumes(&overlapping).ok(),
        Some(vec![vec![0], vec![1]])
    );
    // Same rectangle, different alpha: never merged, and never reordered
    // past each other either, because the two resolves do not commute.
    let mixed = [
        candidate(Some([0, 0, 10, 10]), 64),
        candidate(Some([0, 0, 10, 10]), 32),
        candidate(Some([40, 40, 4, 4]), 64),
    ];
    let groups = group_volumes(&mixed).ok().unwrap_or_default();
    assert_eq!(groups.len(), 2, "{groups:?}");
    assert!(
        groups[0].contains(&0) && groups[1].contains(&1),
        "{groups:?}"
    );
    // A volume with no rectangle covers everything and meets everything.
    let unbounded = [candidate(None, 64), candidate(Some([0, 0, 1, 1]), 64)];
    assert_eq!(group_volumes(&unbounded).ok(), Some(vec![vec![0], vec![1]]));
    // An empty rectangle is never drawn, so it meets nothing.
    let empty = [candidate(Some([5, 5, 0, 4]), 64), candidate(None, 64)];
    assert_eq!(group_volumes(&empty).ok(), Some(vec![vec![0, 1]]));
}

/// A volume the counter pass would skip leaves its batch, and a batch with
/// nothing left in it is not encoded at all.
#[test]
fn empty_volumes_and_the_batches_they_alone_filled_are_dropped() {
    let candidates = [
        candidate(Some([0, 0, 10, 10]), 64),  // 0: drawn
        candidate(Some([5, 5, 0, 4]), 64),    // 1: zero width
        candidate(Some([20, 0, 4, 0]), 64),   // 2: zero height
        candidate(None, 64),                  // 3: whole target, kept
        candidate(Some([40, 40, 4, 4]), 128), // 4: drawn, other colour
    ];
    let groups = vec![vec![0, 1], vec![1, 2], vec![3], vec![2], vec![4]];
    assert_eq!(
        drop_empty_volumes(groups, &candidates),
        vec![vec![0], vec![3], vec![4]],
        "only the drawn members survive, and the batches left with none go"
    );
    // Nothing to draw at all is no batch at all, so no render pass, no
    // stencil clear, no carry copy and no resolve are encoded.
    assert!(
        drop_empty_volumes(vec![vec![1], vec![2]], &candidates).is_empty(),
        "a frame whose every volume is off screen encodes no batch"
    );
    // A volume with no rectangle keeps the whole target and is never
    // dropped: being wrong in that direction would lose coverage.
    assert_eq!(
        drop_empty_volumes(vec![vec![3]], &candidates),
        vec![vec![3]]
    );
}

#[derive(Default)]
struct RecordingTerrain {
    queries: Vec<[f32; 3]>,
    roots: Vec<f32>,
    heights: Vec<f32>,
}

impl HeightProvider for RecordingTerrain {
    fn height(&mut self, point: [f32; 3]) -> io::Result<f32> {
        self.queries.push(point);
        self.heights
            .get(self.queries.len() - 1)
            .copied()
            .ok_or_else(|| io::Error::other("unexpected height query"))
    }
}

impl SceneHeightInterface for RecordingTerrain {
    fn set_query_root_y(&mut self, y: f32) {
        self.roots.push(y);
    }
}

fn parameters(projection_mode: u8) -> lycoris_formats::ssf::VolumeShadowParameters {
    lycoris_formats::ssf::VolumeShadowParameters {
        caster_node: 91,
        flag_91: true,
        height_fade_enabled: false,
        max_shadows: 3,
        projection_mode,
        parameter_98: 0.0,
        plane: [0.0, 1.0, 0.0, 0.0],
        colour_scale: 100.0,
        height_fade_scale: 50.0,
        colour_rgb: [19, 51, 43],
    }
}

fn caster(probe_y_offset: f32, root_local_y: f32) -> crate::scene_pass::RetainedShadow {
    crate::scene_pass::RetainedShadow {
        framebuffer_alpha_msb: true,
        native: lycoris_engine::animation_shadow::ShadowObject {
            tree_offset: 0,
            node: 0,
            primary: 0,
            class: lycoris_engine::animation_shadow::ShadowClass::Volume,
        },
        model_index: 1,
        registration: 1,
        sorted_at_map_attach: false,
        records: Vec::new(),
        projected_parameters: None,
        attachment: None,
        mesh_segment: 0,
        flags: 0x80,
        parameters: Some(parameters(2)),
        vertices: Vec::new(),
        shadow_position: [0.0; 3],
        caster_position: [4.0, 30.0, -8.0],
        caster_light_mask: 1,
        probe_y_offset,
        root_local_y,
        programmable_colour_rate: [1.0; 4],
        ordinal: None,
    }
}

#[test]
fn the_sideways_branch_is_refused_rather_than_invented() {
    let mut terrain = RecordingTerrain::default();
    let caster = caster(0.0, 0.0);
    let parameters = parameters(2);
    let mut source = ScenePlaneSource::MapTerrain {
        provider: &mut terrain,
        sideways: None,
    };
    let result = source.plane(0, Light::Directional([1.0, 0.0, 0.0]), &caster, &parameters);
    assert!(result.is_err());
}

/// Trimmed copies and publishes draw the picture of whole-target batches,
/// byte for byte, on this machine's adapter.
#[test]
fn trimmed_batches_draw_the_whole_target_picture() -> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    for samples in [1, 4] {
        crate::shadow_stencil::check_carried_copy(&device, &queue, samples)?;
    }
    Ok(())
}

/// Only the single fetched pass may be given slot zero as both colour slots;
/// the ping-pong pass refuses that before encoding anything.
#[test]
fn the_ping_pong_pass_refuses_one_view_as_both_slots() -> Result<(), Box<dyn std::error::Error>> {
    let adapter =
        pollster::block_on(wgpu::Instance::default().request_adapter(&Default::default()))?;
    let (device, _queue) = pollster::block_on(adapter.request_device(&Default::default()))?;
    let colour = crate::shadow_resolve::ShadowResolve::new(&device, 1);
    let volume = crate::shadow_volume::ShadowVolume::new(&device, 1);
    let view = |format, usage| {
        device
            .create_texture(&wgpu::TextureDescriptor {
                label: None,
                size: wgpu::Extent3d {
                    width: 4,
                    height: 4,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
            .create_view(&Default::default())
    };
    let attachment = wgpu::TextureUsages::RENDER_ATTACHMENT;
    let slot = view(
        crate::scene_pass::COLOUR_FORMAT,
        attachment | wgpu::TextureUsages::TEXTURE_BINDING,
    );
    let resolved = view(crate::scene_pass::COLOUR_FORMAT, attachment);
    let depth = view(crate::scene_pass::DEPTH_FORMAT, attachment);
    let mut encoder = device.create_command_encoder(&Default::default());
    let refused = encode_scene_slots(
        &device,
        &mut encoder,
        &colour,
        &volume,
        SceneTargets {
            scissor: None,
            colour: [&slot, &slot],
            resolved: &resolved,
            depth: &depth,
            viewport: None,
            samples: 1,
            bindings: None,
            whole_target_copy: false,
        },
        &[SceneBatch {
            volumes: &[],
            rgb: [0; 3],
            alpha: 0x80,
            setup: SCENE_COUNTER_SETUP,
            phase: ShadowPhase::COLOUR,
        }],
        1,
    );
    assert!(!draws_in_one_pass(&colour, None, false));
    assert!(refused.is_err());
    Ok(())
}
