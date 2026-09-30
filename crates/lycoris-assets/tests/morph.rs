use lycoris_assets::morph::{
    FACE_CHANNELS, MORPH_EPSILON, apply_morph, channel_for_morph_id, clamp_weight,
    morph_id_for_channel, morph_is_inactive,
};
use lycoris_formats::physique::MorphDelta;

fn delta(vertex: u32, position: [f32; 3], normal: [f32; 3]) -> MorphDelta {
    MorphDelta {
        position,
        position_w: 0.0,
        normal,
        vertex,
    }
}

#[test]
fn the_clamp_is_min_high_then_max_low() {
    assert_eq!(clamp_weight(150.0, 0.0, 100.0), 100.0);
    assert_eq!(clamp_weight(-4.0, 0.0, 100.0), 0.0);
    assert_eq!(clamp_weight(37.5, 0.0, 100.0), 37.5);
    // Order matters when the pair is inverted: `min` runs first, so `high`
    // wins and `low` then overrides it, exactly as the two instructions do.
    assert_eq!(clamp_weight(50.0, 80.0, 20.0), 80.0);
}

#[test]
fn a_weight_below_the_epsilon_is_inactive() {
    assert!(morph_is_inactive(0.0));
    assert!(morph_is_inactive(-MORPH_EPSILON / 2.0));
    assert!(!morph_is_inactive(MORPH_EPSILON * 2.0));
}

/// The position accumulates unnormalised and the normal is renormalised, which
/// is the legacy viewer's transcription of `Vu0Morpher` and the property that
/// makes two targets over one vertex differ from their sum.
#[test]
fn position_accumulates_and_the_normal_is_renormalised() {
    let mut positions = vec![[1.0, 0.0, 0.0], [0.0, 0.0, 0.0]];
    let mut normals = vec![[0.0, 0.0, 1.0], [0.0, 1.0, 0.0]];
    let deltas = [delta(0, [0.1, 0.2, 0.3], [1.0, 0.0, 0.0])];
    // Weight is 0..100, never divided by 100.
    let applied = apply_morph(&mut positions, &mut normals, &deltas, 0.5);
    assert_eq!(applied.applied, 1);
    assert_eq!(applied.refused, 0);
    assert_eq!(positions[0], [1.05, 0.1, 0.15]);
    let normal = normals[0];
    let length = (normal[0] * normal[0] + normal[1] * normal[1] + normal[2] * normal[2]).sqrt();
    assert!((length - 1.0).abs() < 1e-5, "renormalised, got {length}");
    assert!(normal[0] > 0.0 && normal[2] > 0.0);
    // The untouched vertex is untouched.
    assert_eq!(positions[1], [0.0, 0.0, 0.0]);
    assert_eq!(normals[1], [0.0, 1.0, 0.0]);
}

/// Two blocks over one vertex renormalise between them, so applying them in
/// sequence is not the same as one block with the summed delta.
#[test]
fn two_targets_are_not_one_summed_target() {
    let sequential = {
        let mut positions = vec![[0.0, 0.0, 0.0]];
        let mut normals = vec![[0.0, 0.0, 1.0]];
        apply_morph(
            &mut positions,
            &mut normals,
            &[delta(0, [1.0, 0.0, 0.0], [4.0, 0.0, 0.0])],
            1.0,
        );
        apply_morph(
            &mut positions,
            &mut normals,
            &[delta(0, [0.0, 1.0, 0.0], [0.0, 4.0, 0.0])],
            1.0,
        );
        (positions[0], normals[0])
    };
    let summed = {
        let mut positions = vec![[0.0, 0.0, 0.0]];
        let mut normals = vec![[0.0, 0.0, 1.0]];
        apply_morph(
            &mut positions,
            &mut normals,
            &[delta(0, [1.0, 1.0, 0.0], [4.0, 4.0, 0.0])],
            1.0,
        );
        (positions[0], normals[0])
    };
    assert_eq!(
        sequential.0, summed.0,
        "the position half is a plain accumulate, so it does agree"
    );
    assert_ne!(
        sequential.1, summed.1,
        "the normal half renormalises per block, so it does not"
    );
}

#[test]
fn an_out_of_range_vertex_is_refused_not_clamped() {
    let mut positions = vec![[0.0, 0.0, 0.0]];
    let mut normals = vec![[0.0, 0.0, 1.0]];
    let applied = apply_morph(
        &mut positions,
        &mut normals,
        &[delta(9, [1.0, 1.0, 1.0], [1.0, 0.0, 0.0])],
        100.0,
    );
    assert_eq!(applied.applied, 0);
    assert_eq!(applied.refused, 1);
    assert_eq!(positions[0], [0.0, 0.0, 0.0]);
}

/// A degenerate blended normal keeps its unnormalised sum rather than becoming
/// NaN — the legacy transcription's `where=length > 1e-12` guard.
#[test]
fn a_degenerate_normal_is_not_divided_by_zero() {
    let mut positions = vec![[0.0, 0.0, 0.0]];
    let mut normals = vec![[0.0, 0.0, 1.0]];
    apply_morph(
        &mut positions,
        &mut normals,
        &[delta(0, [0.0, 0.0, 0.0], [0.0, 0.0, -1.0])],
        1.0,
    );
    assert_eq!(normals[0], [0.0, 0.0, 0.0]);
    assert!(normals[0].iter().all(|lane| lane.is_finite()));
}

#[test]
fn the_channel_mapping_is_the_id_plus_one() {
    assert_eq!(channel_for_morph_id(0), Some(1));
    assert_eq!(channel_for_morph_id(14), Some(15));
    assert_eq!(
        channel_for_morph_id(15),
        None,
        "channel 16 is past the sixteen Clear zeroes"
    );
    assert_eq!(morph_id_for_channel(1), Some(0));
    assert_eq!(morph_id_for_channel(0), None);
    assert_eq!(FACE_CHANNELS, 16);
}

#[test]
fn a_negative_vertex_word_counts_back_from_the_end() {
    use lycoris_assets::morph::morph_vertex_index;
    assert_eq!(morph_vertex_index(0, 4), Some(0));
    assert_eq!(morph_vertex_index(3, 4), Some(3));
    assert_eq!(morph_vertex_index(4, 4), None);
    assert_eq!(morph_vertex_index((-1i32) as u32, 4), Some(3));
    assert_eq!(morph_vertex_index((-4i32) as u32, 4), Some(0));
    assert_eq!(morph_vertex_index((-5i32) as u32, 4), None);
    assert_eq!(morph_vertex_index(0, 0), None);

    // And it reaches `apply_morph`: the last vertex of the stream moves.
    let mut positions = vec![[0.0, 0.0, 0.0]; 3];
    let mut normals = vec![[0.0, 0.0, 1.0]; 3];
    let applied = apply_morph(
        &mut positions,
        &mut normals,
        &[MorphDelta {
            position: [1.0, 0.0, 0.0],
            position_w: 0.0,
            normal: [0.0, 0.0, 0.0],
            vertex: (-1i32) as u32,
        }],
        2.0,
    );
    assert_eq!(applied.applied, 1);
    assert_eq!(applied.refused, 0);
    assert_eq!(positions[2], [2.0, 0.0, 0.0]);
    assert_eq!(positions[0], [0.0, 0.0, 0.0]);
}

use lycoris_assets::morph::{
    FACE_MORPH_NODE, FACE_NODE_NAME_BYTES, face_bind_node, face_morph_ids, face_node_name_matches,
};
use lycoris_formats::{chain, physique, ssf};
use std::io;

const NODE_SIZE: usize = 0xa0;
const IDOM_PAYLOAD: usize = 0x30;
const IDOM_LENGTH: usize = 16 + IDOM_PAYLOAD;

fn put_u16(data: &mut [u8], at: usize, value: u16) {
    if let Some(slot) = data.get_mut(at..at + 2) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

fn put_u32(data: &mut [u8], at: usize, value: u32) {
    if let Some(slot) = data.get_mut(at..at + 4) {
        slot.copy_from_slice(&value.to_le_bytes());
    }
}

/// One node of the fixture tree: its name, its parent and, for a modifier
/// node, the `MODI` id it carries.
struct Fixture<'a> {
    name: &'a str,
    parent: Option<usize>,
    node_type: u8,
    morph_id: Option<u32>,
}

fn node(name: &str) -> Fixture<'_> {
    Fixture {
        name,
        parent: None,
        node_type: 1,
        morph_id: None,
    }
}

fn morph(parent: usize, id: u32) -> Fixture<'static> {
    Fixture {
        name: "",
        parent: Some(parent),
        node_type: physique::NODE_MORPH,
        morph_id: Some(id),
    }
}

fn idom(id: u32, next_delta: u32) -> Vec<u8> {
    let mut data = vec![0u8; IDOM_LENGTH];
    if let Some(slot) = data.get_mut(..4) {
        slot.copy_from_slice(b"IDOM");
    }
    put_u32(&mut data, 4, IDOM_PAYLOAD as u32);
    put_u32(&mut data, 12, next_delta);
    put_u32(&mut data, 16, id);
    data
}

/// `FSS\0` plus one `IDOM` per morph node, chained through each header's
/// `+0x0C` delta, with every morph node's `+0x08` pointing at its own segment.
fn package(nodes: &[Fixture<'_>]) -> Vec<u8> {
    let payload = 16 + 4 + 8 + 4 + NODE_SIZE * nodes.len() + 4;
    let fss_length = (payload + 15) & !15;
    let mut data = vec![0u8; fss_length];
    if let Some(slot) = data.get_mut(..4) {
        slot.copy_from_slice(b"FSS\0");
    }
    put_u32(&mut data, 4, (fss_length - 16) as u32);
    let mut cursor = 16;
    put_u32(&mut data, cursor, 2);
    put_u32(&mut data, cursor + 4, 1);
    put_u32(&mut data, cursor + 8, nodes.len() as u32);
    cursor += 12;
    put_u32(&mut data, cursor, 3);
    cursor += 4;
    let mut modifiers = Vec::new();
    for (index, fixture) in nodes.iter().enumerate() {
        let at = cursor + index * NODE_SIZE;
        put_u16(&mut data, at, NODE_SIZE as u16);
        put_u16(&mut data, at + 2, 0x90);
        put_u32(
            &mut data,
            at + 4,
            match fixture.parent {
                Some(parent) => parent as u32,
                None => u32::MAX,
            },
        );
        if let Some(id) = fixture.morph_id {
            put_u32(
                &mut data,
                at + 8,
                (fss_length + modifiers.len() * IDOM_LENGTH) as u32,
            );
            modifiers.push(id);
        }
        if let Some(slot) = data.get_mut(at + 0x0f) {
            *slot = fixture.node_type;
        }
        put_u32(&mut data, at + 0x24 + 12, 1.0f32.to_bits());
        for axis in 0..3 {
            put_u32(&mut data, at + 0x44 + axis * 4, 1.0f32.to_bits());
        }
        put_u32(&mut data, at + 0x20, 1.0f32.to_bits());
        for (byte, value) in fixture.name.bytes().enumerate().take(15) {
            if let Some(slot) = data.get_mut(at + 0x90 + byte) {
                *slot = value;
            }
        }
    }
    cursor += NODE_SIZE * nodes.len();
    put_u32(&mut data, cursor, 1);
    put_u32(
        &mut data,
        12,
        if modifiers.is_empty() {
            0
        } else {
            fss_length as u32
        },
    );
    let last = modifiers.len().saturating_sub(1);
    for (ordinal, id) in modifiers.iter().enumerate() {
        let next = if ordinal == last {
            0
        } else {
            IDOM_LENGTH as u32
        };
        data.extend_from_slice(&idom(*id, next));
    }
    data
}

fn bound_ids(package: &[u8]) -> io::Result<Vec<u32>> {
    face_morph_ids(package, 64, 256, 256)
}

fn tree_bind_node(package: &[u8]) -> io::Result<Option<usize>> {
    let segments = chain::segments(package, 64)?;
    let fss = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .ok_or_else(|| io::Error::other("fixture carries no tree"))?;
    let tree = ssf::parse(fss, 256, 256)?;
    Ok(face_bind_node(&tree))
}

#[test]
fn the_bind_node_name_compare_is_strncmp_over_sixteen_bytes() {
    assert_eq!(FACE_NODE_NAME_BYTES, 16);
    assert!(face_node_name_matches(
        b"MorphObject\0\0\0\0\0",
        FACE_MORPH_NODE
    ));
    assert!(face_node_name_matches(b"MorphObject", FACE_MORPH_NODE));
    assert!(!face_node_name_matches(
        b"MorphObject01\0\0",
        FACE_MORPH_NODE
    ));
    assert!(!face_node_name_matches(b"Bip01 Head\0", FACE_MORPH_NODE));
    assert!(!face_node_name_matches(b"", FACE_MORPH_NODE));
    // Seventeen bytes of the same prefix still match: the compare stops at the
    // sixteen bytes `strncmp` is handed.
    assert!(face_node_name_matches(
        b"MorphObjectAAAAA!",
        b"MorphObjectAAAAA?"
    ));
}

#[test]
fn only_the_bound_objects_modifiers_are_addressable() -> io::Result<()> {
    let bytes = package(&[
        node("Bip01 Head"),
        node("MorphObject"),
        morph(1, 4),
        morph(1, 6),
        node("MorphObject01"),
        morph(4, 0),
        morph(4, 1),
    ]);
    assert_eq!(tree_bind_node(&bytes)?, Some(1));
    assert_eq!(bound_ids(&bytes)?, vec![4, 6]);
    Ok(())
}

#[test]
fn two_nodes_of_that_name_bind_only_the_first() -> io::Result<()> {
    let bytes = package(&[
        node("MorphObject"),
        morph(0, 0),
        morph(0, 4),
        node("MorphObject"),
        morph(3, 1),
        morph(3, 2),
    ]);
    assert_eq!(tree_bind_node(&bytes)?, Some(0));
    assert_eq!(bound_ids(&bytes)?, vec![0, 4]);
    Ok(())
}

#[test]
fn a_package_without_the_bind_node_binds_nothing() -> io::Result<()> {
    let bytes = package(&[node("E_f"), morph(0, 0), morph(0, 1), morph(0, 2)]);
    assert_eq!(tree_bind_node(&bytes)?, None);
    assert!(bound_ids(&bytes)?.is_empty());
    Ok(())
}
