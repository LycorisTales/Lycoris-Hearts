use super::*;
use lycoris_engine::dynamics::IDENTITY;
use lycoris_engine::projector::{
    Projector, ProjectorManager, ProjectorPresentation, ProjectorTarget,
};

fn word(
    point: [f32; 3],
    uv: [f32; 2],
    colour: [u8; 4],
    flags: u32,
    normal: [f32; 3],
) -> [u8; VERTEX_STRIDE_BYTES] {
    let mut out = [0u8; VERTEX_STRIDE_BYTES];
    for (slot, value) in out[..20]
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .zip(point.iter().chain(&uv))
    {
        *slot = value.to_le_bytes();
    }
    out[COLOUR_LANE_OFFSET..COLOUR_LANE_OFFSET + 4].copy_from_slice(&colour);
    out[24..28].copy_from_slice(&flags.to_le_bytes());
    for (slot, value) in out[28..40].as_chunks_mut::<4>().0.iter_mut().zip(normal) {
        *slot = value.to_le_bytes();
    }
    out
}

/// The flag is a free bit: no existing vertex flag, so no existing shader
/// test, reads it; and an empty projector block appends nothing, which is
/// assemble's case on every map without a projector.
#[test]
fn the_projector_flag_is_free_and_an_empty_block_appends_nothing() {
    let others = FLAG_TEXTURED
        | FLAG_PREMULTIPLY
        | FLAG_ALPHA_TEST
        | FLAG_FOGGED
        | FLAG_SPHERE_MAP
        | FLAG_GS_ADD_TRUNCATE
        | FLAG_GS_SUBTRACT_CEIL
        | FLAG_PARTICLE_POINT
        | FLAG_FRAMEBUFFER_ALPHA
        | FLAG_SCREEN_CAPTURE
        | FLAG_DESTINATION_ALPHA_TEST
        | FLAG_PARTICLE_LINE
        | FLAG_PARTICLE_FILTER;
    assert_eq!(FLAG_PROJECTOR & others, 0);
    assert_eq!(FLAG_PROJECTOR.count_ones(), 1);
    let mut positions = vec![[1.0; 3]];
    let mut items = Vec::new();
    let mut list = PaintList::default();
    let mut stats = SceneStats::default();
    append_projector_passes(
        &ProjectorBuild::default(),
        &mut positions,
        &mut items,
        &mut list,
        &mut stats,
    )
    .unwrap();
    assert_eq!((positions.len(), items.len(), list.items.len()), (1, 0, 0));
    assert_eq!(stats, SceneStats::default());
    let empty = ProjectorBuild::default();
    let particles = ParticleBuild::default();
    assert_eq!(scene_vertex_sources(&[], &empty, &particles).count(), 0);
}

/// One receiving record with a projector 10 units behind it gets a second
/// submission over the same triangles, sampling the projector material with
/// the pass blend (0x44), its lit RGB with the pass alpha, its own position and UV lanes, and the
/// shader's (s, t, q) in the normal lanes.
#[test]
fn a_receiving_record_gets_a_projector_submission_over_its_triangles() {
    let mut world = IDENTITY;
    world[2][3] = -10.0;
    let mut projector = Projector {
        node: 4,
        mask_22c: 1,
        target_230: Some(9),
        distance_218: 256.0,
        intensity_21c: 96.0,
        blend_2be: 2,
        active_50: true,
        ..Projector::default()
    };
    projector.attach_texture([7, 7]);
    assert!(projector.make_projection_matrix(None, world, None));
    let mut presentation = ProjectorPresentation {
        manager: ProjectorManager {
            projectors: vec![projector],
            delete_countdown_8c: 0,
        },
        targets: vec![(
            9,
            ProjectorTarget {
                inverse_190: IDENTITY,
                extents_210: [10.0; 3],
            },
        )],
        multipass_sizes_log2: Vec::new(),
    };
    let flags = FLAG_TEXTURED | FLAG_ALPHA_TEST | FLAG_FOGGED;
    let words = [
        word(
            [1.0, 0.0, 0.0],
            [0.25, 0.75],
            [100, 110, 120, 128],
            flags,
            [0.0, 0.0, -1.0],
        ),
        word(
            [0.0, 0.0, -20.0],
            [0.5, 0.5],
            [10, 20, 30, 128],
            flags,
            [0.0, 0.0, -1.0],
        ),
    ];
    let receiver = ProjectorReceiverRecord {
        words: &words,
        header_tag_upper: 0x000C << 15,
    };
    let points: Vec<[f32; 3]> = words
        .iter()
        .map(|word| std::array::from_fn(|axis| lane_f32(word, axis * 4)))
        .collect();
    let normals: Vec<[f32; 3]> = words
        .iter()
        .map(|word| std::array::from_fn(|axis| lane_f32(word, 28 + axis * 4)))
        .collect();
    let colours: Vec<[u8; 4]> = words
        .iter()
        .map(|word| std::array::from_fn(|lane| word[COLOUR_LANE_OFFSET + lane]))
        .collect();
    let mut memory = crate::projector_pass::ReceiverMemory::default();
    let choice = crate::projector_pass::choose(
        &mut presentation,
        &mut memory,
        (0, 3),
        1,
        [0.0, 0.0, 0.0, 2.0],
    )
    .unwrap();
    let pass = crate::projector_pass::build_pass(
        &choice,
        receiver.header_tag_upper,
        &points,
        &normals,
        &colours,
    )
    .unwrap();

    let draw = DrawItem {
        name: Some("Mesh#0".to_owned()),
        model_index: 0,
        node_index: 3,
        record_index: 0,
        render_pass: 0,
        clone_passes: 0,
        bucket: 4,
        blend: BlendMode::Opaque,
        texture: None,
        triangles: 1,
        inherits_state: false,
        textured: true,
        two_sided: false,
        zmsk: Some(false),
        lit: true,
        scissoring: false,
        second_pass: false,
        uv_source: UvSource::Stored,
        shadow: false,
        screen_locked: false,
        colour_sum: 0.0,
        sphere: None,
        forced_sort_depth: None,
        transparent_tail: false,
    };
    let item = SceneItem {
        node: Some((0, 3)),
        key: PipelineKey {
            blend: BlendMode::Opaque,
            depth_write: true,
            cull: Cull::Back,
            textured: true,
            destination_alpha: false,
            hardware_alpha: false,
            depth_always: false,
            alpha_masked: false,
        },
        material: 1,
        tex1_1: Ok(None),
        sphere_map: false,
        multipass_target: None,
        shadow: false,
        vertex_base: 5,
        vertex_count: 2,
        triangles: vec![[5, 6, 5]],
        bustup: None,
    };
    let placed = lycoris_render::paint::BoundingSphere {
        center: [0.0; 3],
        radius: 2.0,
    };
    let (submission, paint, bytes) =
        projector_pass_submission(&draw, &item, Some(placed), &receiver, &pass, 7, None, 10)
            .unwrap();
    assert_eq!(submission.vertex_base, 10);
    assert_eq!(submission.triangles, vec![[10, 11, 10]]);
    assert_eq!(submission.material, 7);
    assert_eq!(submission.key.blend, BlendMode::Alpha);
    assert!(submission.key.depth_write);
    assert_eq!(submission.key.cull, Cull::Back);
    assert!(paint.second_pass);
    assert_eq!(paint.blend, BlendMode::Alpha);
    assert_eq!(paint.bucket, 4);
    assert_eq!(paint.sphere, Some(placed));
    assert_eq!(paint.name.as_deref(), Some("Mesh#0p"));

    let out = bytes.as_chunks::<VERTEX_STRIDE_BYTES>().0;
    assert_eq!(out.len(), 2);
    // Position and UV lanes are the record's own.
    assert_eq!(out[0][..20], words[0][..20]);
    assert_eq!(
        out[0][COLOUR_LANE_OFFSET..COLOUR_LANE_OFFSET + 4],
        [100, 110, 120, 96]
    );
    // Behind the projector: alpha 0.
    assert_eq!(out[1][COLOUR_LANE_OFFSET + 3], 0);
    let pass_flags = u32::from_le_bytes([out[0][24], out[0][25], out[0][26], out[0][27]]);
    assert_eq!(
        pass_flags,
        FLAG_TEXTURED | FLAG_ALPHA_TEST | FLAG_FOGGED | FLAG_PROJECTOR
    );
    assert_eq!(
        [
            lane_f32(&out[0], 28),
            lane_f32(&out[0], 32),
            lane_f32(&out[0], 36)
        ],
        [6.0, 5.0, 10.0]
    );

    // A triangle that indexes past the record's vertices leaves the pass out.
    let stray = SceneItem {
        triangles: vec![[5, 7, 5]],
        ..item
    };
    assert!(
        projector_pass_submission(&draw, &stray, None, &receiver, &pass, 7, None, 10).is_none()
    );
}

fn scene_item(material: usize) -> SceneItem {
    SceneItem {
        node: Some((0, 3)),
        key: PipelineKey {
            blend: BlendMode::Opaque,
            depth_write: true,
            cull: Cull::Back,
            textured: true,
            destination_alpha: false,
            hardware_alpha: false,
            depth_always: false,
            alpha_masked: false,
        },
        material,
        tex1_1: Ok(None),
        sphere_map: false,
        multipass_target: None,
        shadow: false,
        vertex_base: 0,
        vertex_count: 3,
        triangles: vec![[0, 1, 2]],
        bustup: None,
    }
}

/// Two packages of two items each, assembled at item bases 0 and 2 with
/// planned binds 1 to 4.
fn two_packages() -> (Vec<SceneItem>, Vec<PackageOffsets>) {
    let items = (1..=4).map(scene_item).collect();
    let offsets = vec![
        PackageOffsets::default(),
        PackageOffsets {
            vertex_base: 6,
            item_base: 2,
            shadow_base: 0,
        },
    ];
    (items, offsets)
}

fn binds(items: &[SceneItem]) -> Vec<usize> {
    items.iter().map(|item| item.material).collect()
}

/// The object's byte replaces the planned addressing of the records it
/// changes and leaves the rest; an unlit object's byte 0 changes none.
#[test]
fn a_lit_receiver_overrides_only_records_whose_address_changes() {
    use crate::materials::AddressMode::{Clamp, Repeat};
    let planned = [(0, Clamp), (1, Repeat)];
    let changes = |byte| receiver_address_changes(byte, planned.into_iter());
    assert_eq!(changes(2), [(0, Repeat)]);
    assert_eq!(changes(1), [(1, Clamp)]);
    assert!(changes(0).is_empty());
}

/// An override points one assembled item at its bind and leaves every other;
/// a picture without overrides draws the plan's binds. An override that names
/// no item of its own package is refused.
#[test]
fn receiver_overrides_replace_the_material_and_an_unlit_picture_keeps_the_plan() {
    let (mut items, offsets) = two_packages();
    apply_receiver_overrides(&mut items, &offsets, &[]).unwrap();
    assert_eq!(binds(&items), [1, 2, 3, 4]);
    let lit = ReceiverOverride {
        package: 1,
        local: 1,
        material: 9,
    };
    apply_receiver_overrides(&mut items, &offsets, &[lit]).unwrap();
    assert_eq!(binds(&items), [1, 2, 3, 9]);
    for (package, local) in [(0, 2), (1, 2), (2, 0)] {
        let stray = ReceiverOverride {
            package,
            local,
            material: 9,
        };
        assert!(apply_receiver_overrides(&mut items, &offsets, &[stray]).is_err());
    }
    assert_eq!(binds(&items), [1, 2, 3, 9]);
}

/// A lit receiver with no pass record appends no vertices, but its override
/// still marks the picture's projector block, so the next picture is laid out
/// again and drops it.
#[test]
fn an_override_only_projector_build_is_not_empty() {
    assert!(ProjectorBuild::default().is_empty());
    let lit = ProjectorBuild {
        overrides: vec![ReceiverOverride {
            package: 0,
            local: 0,
            material: 9,
        }],
        ..ProjectorBuild::default()
    };
    assert!(!lit.is_empty());
    let particles = ParticleBuild::default();
    assert_eq!(scene_vertex_sources(&[], &lit, &particles).count(), 0);
}

/// Every non-shadow record of a receiving mesh belongs to its node's object,
/// second passes included, in the order of each object's first record. A
/// shadow-volume record and a record of a mesh that asks for no projector
/// take none.
#[test]
fn receivers_group_by_object_and_skip_shadow_volume_records() {
    let records = [
        (0, Some((0, 5)), false, true),
        (1, Some((0, 7)), false, true),
        // Node 5's second pass.
        (2, Some((0, 5)), false, true),
        // A shadow volume.
        (3, Some((0, 9)), true, true),
        (4, Some((0, 11)), false, false),
        (5, None, false, true),
    ];
    assert_eq!(
        group_receivers(records.into_iter()),
        [((0, 5), vec![0, 2]), ((0, 7), vec![1])]
    );
}

/// A camera scroll advances the bind the item draws this picture, the
/// override's when a lit receiver has one.
#[test]
fn a_camera_scroll_follows_the_drawn_material() {
    let (mut items, offsets) = two_packages();
    assert_eq!(drawn_material(&items, &offsets, 1, 0).unwrap(), 3);
    let lit = ReceiverOverride {
        package: 1,
        local: 0,
        material: 9,
    };
    apply_receiver_overrides(&mut items, &offsets, &[lit]).unwrap();
    assert_eq!(drawn_material(&items, &offsets, 1, 0).unwrap(), 9);
    assert_eq!(drawn_material(&items, &offsets, 0, 1).unwrap(), 2);
    assert!(drawn_material(&items, &offsets, 1, 2).is_err());
    assert!(drawn_material(&items, &offsets, 2, 0).is_err());
}
