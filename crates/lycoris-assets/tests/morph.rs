use lycoris_assets::morph::apply_morph;
use lycoris_formats::physique::MorphDelta;

fn delta(vertex: u32, position: [f32; 3], normal: [f32; 3]) -> MorphDelta {
    MorphDelta {
        position,
        position_w: 0.0,
        normal,
        vertex,
    }
}

/// The position accumulates unnormalised and the normal is renormalised, the
/// VU0 morpher's behaviour and the property that makes two targets over one
/// vertex differ from their sum.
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

use lycoris_assets::morph::{face_bind_node, face_morph_ids};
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
fn tiny_nonzero_normal_is_rescaled_after_the_delta() {
    let mut pos = [[0.; 3]];
    for (n, x) in [
        ([1e-13, 0., 0.], 0x3f7f_ffff),
        ([0.2, 0.3, 0.4], 0x3ebe_26eb),
        ([0.; 3], 0),
    ] {
        let mut normals = [[0.; 3]];
        apply_morph(&mut pos, &mut normals, &[delta(0, [0.; 3], n)], 1.);
        assert_eq!(normals[0][0].to_bits(), x);
    }
}
