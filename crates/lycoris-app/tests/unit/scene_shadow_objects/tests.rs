use super::*;
use lycoris_assets::assembly::AttachmentSource;

fn record(node: usize, mesh: usize, x: f32) -> RetainedShadow {
    RetainedShadow {
        framebuffer_alpha_msb: true,
        native: lycoris_engine::animation_shadow::ShadowObject {
            tree_offset: 128,
            node,
            primary: node,
            class: lycoris_engine::animation_shadow::ShadowClass::Volume,
        },
        model_index: 1,
        registration: 1,
        sorted_at_map_attach: false,
        records: vec![0],
        projected_parameters: None,
        attachment: Some(AttachmentSource {
            tree_segment: 1,
            node,
        }),
        mesh_segment: mesh,
        flags: 0x80,
        parameters: None,
        vertices: vec![[x, 0., 0.], [x + 1., 0., 0.], [x, 1., 0.]],
        shadow_position: [0.; 3],
        caster_position: [0.; 3],
        caster_light_mask: 1,
        probe_y_offset: 0.,
        root_local_y: 0.,
        programmable_colour_rate: [1.0; 4],
        ordinal: None,
    }
}

#[test]
fn interleaved_records_keep_one_object_and_preserve_all_overlapping_triangles() -> io::Result<()> {
    let (mut shadows, mut centers) = (Vec::new(), Vec::new());
    retain_record(&mut shadows, &mut centers, record(2, 3, 0.), [1.; 3], 4)?;
    retain_record(&mut shadows, &mut centers, record(4, 3, 2.), [2.; 3], 4)?;
    retain_record(&mut shadows, &mut centers, record(2, 3, 0.), [1.; 3], 4)?;
    assert_eq!(
        shadows.len(),
        2,
        "records of one node share the light/resolve owner"
    );
    assert_eq!(shadows[0].vertices.len(), 6);
    assert_eq!(&shadows[0].vertices[..3], &shadows[0].vertices[3..]);
    assert_eq!(shadows[1].vertices.len(), 3);
    assert_eq!(centers, [[1.; 3], [2.; 3]]);
    Ok(())
}

#[test]
fn distinct_meshes_trees_and_unattached_records_do_not_share_an_owner() -> io::Result<()> {
    let (mut shadows, mut centers) = (Vec::new(), Vec::new());
    retain_record(&mut shadows, &mut centers, record(2, 3, 0.), [0.; 3], 4)?;
    retain_record(&mut shadows, &mut centers, record(2, 4, 0.), [0.; 3], 4)?;
    let mut other_tree = record(2, 3, 0.);
    other_tree.attachment = Some(AttachmentSource {
        tree_segment: 2,
        node: 2,
    });
    retain_record(&mut shadows, &mut centers, other_tree, [0.; 3], 4)?;
    for _ in 0..2 {
        let mut unattached = record(2, 3, 0.);
        unattached.attachment = None;
        retain_record(&mut shadows, &mut centers, unattached, [0.; 3], 4)?;
    }
    assert_eq!(shadows.len(), 5);
    assert_eq!(centers.len(), 5);
    Ok(())
}
