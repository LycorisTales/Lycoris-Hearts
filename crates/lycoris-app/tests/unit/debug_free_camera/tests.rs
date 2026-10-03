use super::*;
use crate::scene_pass::{
    AlphaTestPolicy, BackfacePolicy, Cull, PipelineKey, PreparedSceneContent, SceneOptions,
};
use lycoris_engine::{
    debug_actions::DebugFreeCameraHud, debug_menu::DebugProcessingStatus, world::clock::TimeParts,
};
use lycoris_formats::{chain, fps, model, ssf};
use lycoris_render::{blend::BlendMode, bucket, overlay, paint::DepthPolicy, scene};
use std::io;

// Independently transcribed from step2_99 0x4727A0, in native strip order.
const EXPECTED_FACES: [[[f32; 3]; 3]; 8] = [
    [[0., -20., 0.], [16., 0., -16.], [16., 0., 16.]],
    [[0., -20., 0.], [16., 0., 16.], [-16., 0., 16.]],
    [[0., -20., 0.], [-16., 0., 16.], [-16., 0., -16.]],
    [[0., -20., 0.], [-16., 0., -16.], [16., 0., -16.]],
    [[0., 20., 0.], [16., 0., 16.], [16., 0., -16.]],
    [[0., 20., 0.], [-16., 0., 16.], [16., 0., 16.]],
    [[0., 20., 0.], [-16., 0., -16.], [-16., 0., 16.]],
    [[0., 20., 0.], [16., 0., -16.], [-16., 0., -16.]],
];
const EXPECTED_COLOURS: [[u8; 4]; 8] = [
    [255, 32, 32, 128],
    [32, 32, 255, 128],
    [255, 255, 0, 128],
    [32, 255, 32, 128],
    [128, 0, 0, 128],
    [0, 0, 128, 128],
    [128, 128, 0, 128],
    [0, 128, 0, 128],
];

fn frame() -> DebugFreeCameraFrame {
    DebugFreeCameraFrame {
        marker_position: [10., 30., -5.],
        marker_quaternion: [0., 1., 0., 0.],
        marker_alpha: 2.,
        hud: None,
    }
}

#[test]
fn generated_model_decodes_all_native_faces_normals_colours_and_strip_winding() -> io::Result<()> {
    let (package, _) = marker(&frame());
    let segments = chain::segments(package.bytes, 2)?;
    assert_eq!(segments.len(), 2);
    let tree = ssf::parse(&segments[0], 2, 4)?;
    assert_eq!(tree.nodes.len(), 2);
    assert_eq!(tree.nodes[0].category(), 3);
    let mesh_node = &tree.nodes[1];
    assert_eq!(mesh_node.parent()?, 0);
    assert_eq!(mesh_node.light_mask()?, 0);
    assert_eq!(mesh_node.attributes()?, ssf::SUPPRESS_TREE_FOG);
    assert_eq!(mesh_node.local_transform()?.scale, [1.; 3]);
    assert_eq!(mesh_node.pivot_transform()?.scale, [1.; 3]);
    assert_eq!(
        lycoris_render::fog::package_enables_fog(&segments, 2, 4)?,
        Some(false)
    );

    let mesh = &segments[1];
    let header = fps::transparency_header(mesh)?;
    assert_eq!(
        (header.field_04, header.kind_3c, header.flags_54),
        (0, 0, 0)
    );
    assert_eq!(fps::bounding_center(mesh)?, [0.; 3]);
    assert_eq!(fps::shadow_probe_y_offset(mesh)?, 10000.);
    let prepared = model::prepare(
        mesh,
        fps::POSITION_DIVISOR,
        fps::Record::polygon_vif_profile(),
        model::Limits {
            records: 8,
            vertices: 24,
            triangles: 8,
        },
    )?;
    assert_eq!(prepared.meshes.len(), 8);
    for (index, record) in prepared.meshes.iter().enumerate() {
        assert_eq!(record.geometry.positions, EXPECTED_FACES[index]);
        assert_eq!(record.geometry.triangles, [[0, 1, 2]]);
        assert_eq!(
            record.geometry.normals.as_deref(),
            Some(&[[0., 0., -1.]; 3][..])
        );
        assert_eq!(record.geometry.uvs.as_deref(), Some(&[[0., 0.]; 3][..]));
        assert_eq!(
            record.geometry.colours.as_deref(),
            Some(&[EXPECTED_COLOURS[index]; 3][..])
        );
    }
    Ok(())
}

#[test]
fn raw_alpha_preserves_native_bucket_material_and_depth_policy() -> io::Result<()> {
    let mut input = frame();
    let mut identity = None;
    for alpha in [2., 1.45, 0.5, 0., -0.05] {
        input.marker_alpha = alpha;
        let (package, placement) = marker(&input);
        let placement = placement.ok_or_else(|| io::Error::other("marker placement missing"))?;
        assert_eq!(package.colour_rate, [1., 1., 1., alpha]);
        assert!(
            placement.pose.is_stored(),
            "direct SetAlphaRate must not invoke auto transparency"
        );
        if let Some(pointer) = identity {
            assert_eq!(package.bytes.as_ptr(), pointer);
        } else {
            identity = Some(package.bytes.as_ptr());
        }
        let segments = chain::segments(package.bytes, 2)?;
        let prepared = scene::build_package_posed(
            package.bytes,
            &segments,
            &scene::BuildOptions {
                model_index: MODEL_INDEX,
                ..Default::default()
            },
            placement.pose,
        )?;
        assert!(
            prepared.diagnostics.is_empty(),
            "{:?}",
            prepared.diagnostics
        );
        assert_eq!(prepared.list.items.len(), 8);
        assert_eq!(
            prepared.list.paint_order([0.; 3], DepthPolicy::default())?,
            (0..8).collect::<Vec<_>>()
        );
        for item in &prepared.list.items {
            assert_eq!(item.bucket, bucket::UNSORTED_DEFAULT);
            assert_eq!(item.blend, BlendMode::Opaque);
            assert_eq!(item.triangles, 1);
            assert!(!item.textured);
            assert!(!item.two_sided);
            assert_eq!(item.zmsk, Some(false));
            assert!(item.lit);
            assert!(!item.shadow);
            assert!(!item.screen_locked);
            assert!(!item.inherits_state);
            let pipeline = PipelineKey::from_item(item, BackfacePolicy::default());
            assert!(pipeline.depth_write);
            assert_eq!(pipeline.cull, Cull::Back);
            assert_eq!(pipeline.shader_flags(AlphaTestPolicy::default()), 4);
        }
    }
    Ok(())
}

fn upload_probe(expected: impl IntoIterator<Item = [f32; 3]>) -> String {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut count = 0;
    let mut first = None;
    for position in expected {
        first.get_or_insert(position);
        for byte in position.into_iter().flat_map(f32::to_le_bytes) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        count += 1;
    }
    format!("vertices={count} position_hash={hash:016x} first={first:?}")
}

#[test]
fn cpu_preparation_uploads_rotated_translated_geometry_and_preserves_raw_quaternion()
-> io::Result<()> {
    let mut input = frame();
    let mut content = PreparedSceneContent::default();
    let (package, placement) = marker(&input);
    content.prepare_picture(
        &[package],
        &[placement],
        None,
        None,
        SceneOptions::default(),
        None,
    )?;
    let expected = EXPECTED_FACES
        .into_iter()
        .flatten()
        .map(|[x, y, z]| [-x + 10., y + 30., -z - 5.]);
    assert_eq!(
        content.morph_vertex_probe(0, 1),
        Some(upload_probe(expected))
    );
    assert!(content.diagnostics.is_empty(), "{:?}", content.diagnostics);

    // A non-unit quaternion must retain native scale; normalization would
    // silently turn these vertices into an ordinary 180-degree rotation.
    input.marker_quaternion = [0., 0., 2., 0.];
    let (package, placement) = marker(&input);
    content.prepare_picture(
        &[package],
        &[placement],
        None,
        None,
        SceneOptions::default(),
        None,
    )?;
    let expected = EXPECTED_FACES
        .into_iter()
        .flatten()
        .map(|[x, y, z]| [-7. * x + 10., -7. * y + 30., z - 5.]);
    assert_eq!(
        content.morph_vertex_probe(0, 1),
        Some(upload_probe(expected))
    );
    assert!(content.diagnostics.is_empty(), "{:?}", content.diagnostics);
    Ok(())
}

fn font() -> DebugFont {
    DebugFont::test_image(OverlayImage {
        key: overlay::TextureKey {
            id: 0x4442_4746_4f4e_5400,
            revision: 1,
        },
        dimensions: [256, 80],
        pixels: vec![[128; 4]; 256 * 80].into(),
        sdf: None,
    })
}

#[test]
fn hud_uses_native_labels_shadow_newline_pitch_and_disjoint_processing_sequences() {
    let font = font();
    let mut input = frame();
    input.hud = Some(DebugFreeCameraHud::Position {
        eye: [12.9, -3.8, 10.],
        target: input.marker_position,
        scene_cut: 17,
        export_number: 4,
    });
    let (items, images) = compose_hud(&font, &input);
    let mut expected = Vec::new();
    font.ascii_shadow(
        &mut expected,
        420,
        8,
        "Camera(12,-3,10)\nTerget(10,30,-5)\nSceneCut(17,4)",
        0x80ff_ffff,
        Some(0x8010_1010),
    );
    for (index, item) in expected.iter_mut().enumerate() {
        item.sequence = 32768 + index as u32;
    }
    assert_eq!(items, expected);
    assert_eq!(images, [font.image().clone()]);

    let status = DebugProcessingStatus {
        map: Some(207),
        map_location: Some(0),
        event_file: Some(400),
        event_script: Some(3),
        talk_packet: Some(15),
        field_step: None,
        time: TimeParts::split(0),
    };
    let mut merged = crate::debug_menu::test_processing(&font, &status);
    merged.extend(items);
    overlay::submission_order(&mut merged);
    for pair in merged.windows(2) {
        assert!(
            pair[0].priority > pair[1].priority || pair[0].sequence < pair[1].sequence,
            "equal-priority overlay producers must have distinct ordered sequences"
        );
    }
    input.hud = None;
    let (items, images) = compose_hud(&font, &input);
    assert!(items.is_empty());
    assert!(images.is_empty());
}

#[test]
fn captured_native_strip_packet_matches_generated_geometry_when_available() -> io::Result<()> {
    let Some(path) = std::env::var_os("LYCORIS_DEBUG_TARGET_REFERENCE") else {
        eprintln!(
            "skipped: set LYCORIS_DEBUG_TARGET_REFERENCE for the recovered native target packet"
        );
        return Ok(());
    };
    let bytes = std::fs::read(path)?;
    let segments = chain::segments(&bytes, 1)?;
    let mesh = &segments[0];
    let records = fps::records(mesh, 1)?;
    assert_eq!(records.len(), 1);
    let geometry = records[0].geometry_with_initial(
        mesh.data,
        fps::POSITION_DIVISOR,
        24,
        8,
        fps::Record::polygon_vif_profile(),
    )?;
    assert_eq!(
        geometry.positions,
        EXPECTED_FACES.into_iter().flatten().collect::<Vec<_>>()
    );
    assert_eq!(
        geometry.colours,
        Some(
            EXPECTED_COLOURS
                .into_iter()
                .flat_map(|colour| [colour; 3])
                .collect()
        )
    );
    assert_eq!(geometry.normals, Some(vec![[0., 0., -1.]; 24]));
    assert_eq!(geometry.uvs, Some(vec![[0., 0.]; 24]));
    assert_eq!(
        geometry.triangles,
        (0..8)
            .map(|face| [face * 3, face * 3 + 1, face * 3 + 2])
            .collect::<Vec<_>>()
    );
    Ok(())
}
