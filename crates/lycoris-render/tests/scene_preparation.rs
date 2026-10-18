//! Adversarial fixtures for the paint list: bucket assignment, blend selection,
//! the GS-state carry chain, total-order ties and malformed records.
//!
//! Every package here is synthesised in memory. No game bytes are copied into
//! the repository; the one real-asset test skips with a printed reason.
use lycoris_formats::chain;
use lycoris_render::{
    blend::BlendMode,
    bucket,
    paint::{DepthPolicy, PaintList},
    scene::{self, BuildOptions},
};
use std::io;

fn other(message: &str) -> io::Error {
    io::Error::other(message.to_string())
}

#[derive(Clone, Default)]
struct RecordSpec {
    /// Geometry header `+0x14`. Bit 0 uploads a draw record, bit 3 asks for the
    /// second slot.
    flags: u16,
    /// PRIM for the record's own GIFtag, or `None` for a tag without PRE.
    prim: Option<u16>,
    alpha: u32,
    /// VU q8.y in the active slot-A ALPHA A+D quad.
    shading_model: u32,
    two_sided: u16,
    zmsk: bool,
    texture_id: u32,
    slot_b: Option<SlotBSpec>,
    /// VU quad 5 lane x of the batch header, when the fixture needs one.
    shader_selector: Option<i32>,
    positions: Vec<[i16; 3]>,
    colours: Option<Vec<[u8; 4]>>,
}

#[derive(Clone, Copy)]
struct SlotBSpec {
    texture_id: u32,
    alpha: u32,
    /// VU q8.y in slot B's independent ALPHA A+D quad.
    shading_model: u32,
    prim: Option<u16>,
    zmsk: bool,
}

#[derive(Clone, Default)]
struct MeshSpec {
    /// FPS `+0x14` (body `+0x04`): zero keeps the unsorted base bucket.
    field_04: u32,
    /// FPS `+0x4C` (body `+0x3C`): the layer selector.
    kind_3c: u8,
    /// FPS `+0x64` (body `+0x54`): bit 0 forces bucket 8.
    flags_54: u16,
    /// FPS `+0x4E`: this mesh opts into lighting.
    light_enable: bool,
    records: Vec<RecordSpec>,
}

/// One SSF mesh node.
#[derive(Clone, Default)]
struct NodeSpec {
    name: &'static str,
    /// SSF `+0x1C`.
    render_flags: u32,
    /// SSF `+0x20`.
    visibility: f32,
    /// SSF `+0x8C` == 1.
    screen_locked: bool,
    mesh: MeshSpec,
}

const RECORD_STRIDE: usize = 0x400;
const POSITION_PACKET: usize = 0x140;
const COLOUR_PACKET: usize = 0x200;

fn put_u16(data: &mut [u8], at: usize, value: u16) -> io::Result<()> {
    data.get_mut(at..at + 2)
        .ok_or_else(|| other("fixture u16 out of range"))?
        .copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn put_u32(data: &mut [u8], at: usize, value: u32) -> io::Result<()> {
    data.get_mut(at..at + 4)
        .ok_or_else(|| other("fixture u32 out of range"))?
        .copy_from_slice(&value.to_le_bytes());
    Ok(())
}

fn put_u64(data: &mut [u8], at: usize, value: u64) -> io::Result<()> {
    data.get_mut(at..at + 8)
        .ok_or_else(|| other("fixture u64 out of range"))?
        .copy_from_slice(&value.to_le_bytes());
    Ok(())
}

/// A GIFtag carrying PRE and this PRIM.
fn giftag(prim: u16) -> u64 {
    (1u64 << 46) | (u64::from(prim) << 47)
}

fn build_mesh(spec: &MeshSpec) -> io::Result<Vec<u8>> {
    let payload = 0x70 + RECORD_STRIDE * spec.records.len().max(1);
    let mut data = vec![0u8; payload];
    data.get_mut(..4)
        .ok_or_else(|| other("fixture too small"))?
        .copy_from_slice(b"FPS\0");
    put_u32(
        &mut data,
        4,
        u32::try_from(payload - 16).map_err(io::Error::other)?,
    )?;
    put_u32(&mut data, 0x14, spec.field_04)?;
    *data
        .get_mut(0x4c)
        .ok_or_else(|| other("fixture header too small"))? = spec.kind_3c;
    put_u16(&mut data, 0x64, spec.flags_54)?;
    *data
        .get_mut(0x4e)
        .ok_or_else(|| other("fixture header too small"))? = u8::from(spec.light_enable);
    put_u32(
        &mut data,
        0x44,
        u32::try_from(spec.records.len()).map_err(io::Error::other)?,
    )?;
    for (index, record) in spec.records.iter().enumerate() {
        let at = 0x70 + index * RECORD_STRIDE;
        put_u16(
            &mut data,
            at + 4,
            u16::try_from(RECORD_STRIDE).map_err(io::Error::other)?,
        )?;
        put_u16(&mut data, at + 0x14, record.flags)?;
        put_u16(
            &mut data,
            at + 0x18,
            u16::try_from(POSITION_PACKET + 4).map_err(io::Error::other)?,
        )?;
        if let Some(tag) = record.prim {
            put_u64(&mut data, at + 0xa0, giftag(tag))?;
        }
        put_u64(&mut data, at + 0x60, u64::from(record.alpha))?;
        put_u32(&mut data, at + 0x64, record.shading_model)?;
        put_u32(&mut data, at + 0x6c, u32::from(record.zmsk))?;
        put_u16(&mut data, at + 0xc0, record.two_sided)?;
        put_u32(&mut data, at + 0xc8, record.texture_id)?;
        if let Some(selector) = record.shader_selector {
            // V4-32, six quads, destination 0. The record's fixed header fields
            // occupy lanes in the same payload; quad 5 x is otherwise unused.
            put_u32(&mut data, at, 0x6c06_0000)?;
            put_u32(&mut data, at + 4 + 5 * 16, selector as u32)?;
        }
        if let Some(slot_b) = record.slot_b {
            put_u32(&mut data, at + 0xc4, 1)?;
            put_u64(&mut data, at + 0xd0, u64::from(slot_b.alpha))?;
            put_u32(&mut data, at + 0xd4, slot_b.shading_model)?;
            if let Some(prim) = slot_b.prim {
                put_u64(&mut data, at + 0x100, giftag(prim))?;
            }
            put_u32(&mut data, at + 0x128, slot_b.texture_id)?;
            put_u32(&mut data, at + 0xdc, u32::from(slot_b.zmsk))?;
        }
        // V3-16 signed positions, unmasked.
        let count = u32::try_from(record.positions.len()).map_err(io::Error::other)?;
        put_u32(&mut data, at + POSITION_PACKET, 0x6900_0000 | (count << 16))?;
        for (vertex, position) in record.positions.iter().enumerate() {
            for (axis, value) in position.iter().enumerate() {
                put_u16(
                    &mut data,
                    at + POSITION_PACKET + 4 + vertex * 6 + axis * 2,
                    *value as u16,
                )?;
            }
        }
        if let Some(colours) = &record.colours {
            put_u16(
                &mut data,
                at + 0x1e,
                u16::try_from(COLOUR_PACKET + 4).map_err(io::Error::other)?,
            )?;
            // V4-8 unsigned, unmasked.
            let count = u32::try_from(colours.len()).map_err(io::Error::other)?;
            put_u32(&mut data, at + COLOUR_PACKET, 0x6e00_4000 | (count << 16))?;
            for (vertex, colour) in colours.iter().enumerate() {
                for (channel, value) in colour.iter().enumerate() {
                    *data
                        .get_mut(at + COLOUR_PACKET + 4 + vertex * 4 + channel)
                        .ok_or_else(|| other("colour packet out of range"))? = *value;
                }
            }
        }
    }
    Ok(data)
}

const NODE_SIZE: usize = 0xa0;

fn tree_length(nodes: usize) -> usize {
    let payload = 16 + 4 + 8 + 4 + NODE_SIZE * nodes + 4;
    (payload + 15) & !15
}

/// One FSS tree plus one FPS per node, linked as a package chain.
fn build_package(nodes: &[NodeSpec]) -> io::Result<Vec<u8>> {
    build_trees(&[nodes])
}

/// One package chain holding an FSS tree per group, each followed by its own
/// nodes' FPS segments. With a single group this is exactly what
/// [`build_package`] used to lay out on its own, so every fixture built through
/// it is unchanged byte for byte.
fn build_trees(groups: &[&[NodeSpec]]) -> io::Result<Vec<u8>> {
    // A node record stores its mesh's **absolute** package offset, so the whole
    // chain is measured before any part of it is written.
    let mut meshes: Vec<Vec<Vec<u8>>> = Vec::new();
    let mut lengths: Vec<usize> = Vec::new();
    for group in groups {
        lengths.push(tree_length(group.len()));
        let mut built = Vec::new();
        for node in group.iter() {
            let data = build_mesh(&node.mesh)?;
            lengths.push(data.len());
            built.push(data);
        }
        meshes.push(built);
    }
    let mut offsets: Vec<usize> = Vec::new();
    let mut at = 0usize;
    for length in &lengths {
        offsets.push(at);
        at += length;
    }

    let mut parts: Vec<Vec<u8>> = Vec::new();
    let mut part = 0usize;
    for (group_index, group) in groups.iter().enumerate() {
        let length = *lengths
            .get(part)
            .ok_or_else(|| other("tree length missing"))?;
        let mesh_base = part + 1;
        let mut tree = vec![0u8; length];
        tree.get_mut(..4)
            .ok_or_else(|| other("tree too small"))?
            .copy_from_slice(b"FSS\0");
        put_u32(
            &mut tree,
            4,
            u32::try_from(length - 16).map_err(io::Error::other)?,
        )?;
        let mut cursor = 16;
        put_u32(&mut tree, cursor, 2)?;
        // Tree flags bit 0: records carry names.
        put_u32(&mut tree, cursor + 4, 1)?;
        put_u32(
            &mut tree,
            cursor + 8,
            u32::try_from(group.len()).map_err(io::Error::other)?,
        )?;
        cursor += 12;
        put_u32(&mut tree, cursor, 3)?;
        cursor += 4;
        for (index, node) in group.iter().enumerate() {
            let at = cursor + index * NODE_SIZE;
            put_u16(
                &mut tree,
                at,
                u16::try_from(NODE_SIZE).map_err(io::Error::other)?,
            )?;
            put_u16(&mut tree, at + 2, 0x90)?;
            put_u32(&mut tree, at + 4, u32::MAX)?;
            put_u32(
                &mut tree,
                at + 8,
                u32::try_from(
                    *offsets
                        .get(mesh_base + index)
                        .ok_or_else(|| other("mesh offset out of range"))?,
                )
                .map_err(io::Error::other)?,
            )?;

            *tree
                .get_mut(at + 0x0f)
                .ok_or_else(|| other("node record too small"))? = 1;
            put_u32(&mut tree, at + 0x1c, node.render_flags)?;
            put_u32(&mut tree, at + 0x20, node.visibility.to_bits())?;
            put_u32(&mut tree, at + 0x8c, u32::from(node.screen_locked))?;
            for (byte, value) in node.name.bytes().enumerate().take(15) {
                *tree
                    .get_mut(at + 0x90 + byte)
                    .ok_or_else(|| other("node name out of range"))? = value;
            }
        }
        cursor += NODE_SIZE * group.len();
        put_u32(&mut tree, cursor, 1)?;
        parts.push(tree);
        for mesh in meshes
            .get(group_index)
            .ok_or_else(|| other("mesh group out of range"))?
        {
            parts.push(mesh.clone());
        }
        part = mesh_base + group.len();
    }

    // Every part is contiguous, so a segment's forward link is its own length;
    // the last link is zero, which is what ends `chain::segments`.
    let count = parts.len();
    let mut package = Vec::new();
    for (index, part) in parts.iter_mut().enumerate() {
        let next = if index + 1 == count {
            0
        } else {
            u32::try_from(part.len()).map_err(io::Error::other)?
        };
        put_u32(part, 12, next)?;
        package.extend_from_slice(part);
    }
    Ok(package)
}

/// A record with its own state block, one triangle, neutral white.
fn record(prim: u16, alpha: u32) -> RecordSpec {
    RecordSpec {
        flags: 1,
        prim: Some(prim),
        alpha,
        shading_model: 0,
        two_sided: 0,
        zmsk: false,
        texture_id: 7,
        slot_b: None,
        shader_selector: None,
        positions: vec![[0, 0, 0], [16, 0, 0], [0, 16, 0]],
        colours: Some(vec![[128, 128, 128, 128]; 3]),
    }
}

fn prepare(nodes: &[NodeSpec], options: &BuildOptions) -> io::Result<scene::ScenePreparation> {
    let package = build_package(nodes)?;
    let segments = chain::segments(&package, 64)?;
    scene::build_package(&package, &segments, options)
}

fn mesh(field_04: u32, kind_3c: u8, records: Vec<RecordSpec>) -> MeshSpec {
    MeshSpec {
        field_04,
        kind_3c,
        flags_54: 0,
        light_enable: false,
        records,
    }
}

#[test]
fn buckets_zero_two_seven_and_twelve_from_one_package() -> io::Result<()> {
    // PRIM 0x015: TRISTRIP + TME, ABE clear, so every record here is opaque and
    // the bucket can only come from the node and the FPS header.
    let unsorted = NodeSpec {
        name: "unsorted",
        visibility: 1.0,
        mesh: mesh(0, 0, vec![record(0x015, 0)]),
        ..NodeSpec::default()
    };
    let sorted = NodeSpec {
        name: "sorted",
        visibility: 1.0,
        mesh: mesh(1, 0, vec![record(0x015, 0)]),
        ..NodeSpec::default()
    };
    let forced = NodeSpec {
        name: "forced",
        render_flags: scene::FORCED_TRANSPARENT,
        visibility: 1.0,
        mesh: mesh(1, 2, vec![record(0x015, 0)]),
        ..NodeSpec::default()
    };
    let locked = NodeSpec {
        name: "locked",
        render_flags: scene::FORCED_TRANSPARENT,
        visibility: 1.0,
        screen_locked: true,
        mesh: mesh(1, 2, vec![record(0x015, 0)]),
    };
    let options = BuildOptions {
        specified_camera: Some(false),
        ..BuildOptions::default()
    };
    let scene = prepare(&[unsorted, sorted, forced, locked], &options)?;
    let buckets: Vec<u8> = scene.list.items.iter().map(|item| item.bucket).collect();
    assert_eq!(
        buckets,
        vec![
            bucket::UNSORTED_DEFAULT,
            bucket::OPAQUE_DEFAULT,
            bucket::BLENDED_DEFAULT,
            bucket::SCREEN_LOCKED
        ]
    );
    assert!(scene.list.items[3].screen_locked);
    // Ascending concatenation: the build order already is the paint order here,
    // and only bucket 2 is sorted at all.
    let order = scene.list.paint_order([0.0; 3], DepthPolicy::default())?;
    assert_eq!(order, vec![0, 1, 2, 3]);
    Ok(())
}

#[test]
fn subtractive_blend_is_not_folded_into_ordinary_alpha() -> io::Result<()> {
    // PRIM 0x055: TRISTRIP + TME + ABE. ALPHA 0x42 is table entry 3's low byte,
    // `Cd - Cs*As`.
    let node = NodeSpec {
        name: "logoback",
        visibility: 1.0,
        mesh: mesh(
            0,
            0,
            vec![
                record(0x055, 0x42),
                record(0x055, 0x48),
                record(0x055, 0x44),
                record(0x015, 0x44),
            ],
        ),
        ..NodeSpec::default()
    };
    let scene = prepare(&[node], &BuildOptions::default())?;
    let blends: Vec<BlendMode> = scene.list.items.iter().map(|item| item.blend).collect();
    assert_eq!(
        blends,
        vec![
            BlendMode::Subtract,
            BlendMode::Add,
            BlendMode::Alpha,
            // ABE clear: the ALPHA register is not consulted at all.
            BlendMode::Opaque,
        ]
    );
    assert!(scene.list.items.iter().all(|item| item.textured));
    Ok(())
}

#[test]
fn state_carries_from_the_last_flagged_record_and_is_unknown_before_one() -> io::Result<()> {
    let mut leading = record(0x055, 0x44);
    leading.flags = 0; // no state block at all
    let mut trailing = record(0x055, 0x42);
    trailing.flags = 0;
    let mut flagged = record(0x0d5, 0x148); // TRISTRIP + IIP + TME + ABE
    flagged.two_sided = 2;
    flagged.zmsk = true;
    let node = NodeSpec {
        name: "chain",
        visibility: 1.0,
        mesh: mesh(0, 0, vec![leading, flagged, trailing]),
        ..NodeSpec::default()
    };
    let scene = prepare(&[node], &BuildOptions::default())?;
    let items = &scene.list.items;
    assert_eq!(items.len(), 3);
    // Nothing flagged precedes record 0, so its state is a reported unknown.
    assert!(items[0].inherits_state);
    assert_eq!(items[0].zmsk, None);
    assert!(items[0].textured && items[0].two_sided);
    // Record 1 programs its own state.
    assert!(!items[1].inherits_state);
    assert_eq!(items[1].blend, BlendMode::Add);
    assert_eq!(items[1].zmsk, Some(true));
    assert!(items[1].two_sided);
    // Record 2 uploads nothing, so VU1 still holds record 1's draw record —
    // its own ALPHA bytes are never programmed.
    assert!(!items[2].inherits_state);
    assert_eq!(items[2].blend, BlendMode::Add);
    assert_eq!(items[2].zmsk, Some(true));
    Ok(())
}

#[test]
fn a_records_own_zmsk_is_independent_of_its_blend() -> io::Result<()> {
    // The w lane of the ALPHA A+D pair is a file field: a blended record that
    // still writes depth is 37 packages' worth of shipped data, and deriving
    // ZMSK from ABE is what painted Ganz's face over his eyes.
    let mut blended_writing_depth = record(0x055, 0x44);
    blended_writing_depth.zmsk = false;
    let mut opaque_not_writing_depth = record(0x015, 0);
    opaque_not_writing_depth.zmsk = true;
    let node = NodeSpec {
        name: "eyes",
        visibility: 1.0,
        mesh: mesh(0, 0, vec![blended_writing_depth, opaque_not_writing_depth]),
        ..NodeSpec::default()
    };
    let scene = prepare(&[node], &BuildOptions::default())?;
    assert_eq!(scene.list.items[0].blend, BlendMode::Alpha);
    assert_eq!(scene.list.items[0].zmsk, Some(false));
    assert_eq!(scene.list.items[1].blend, BlendMode::Opaque);
    assert_eq!(scene.list.items[1].zmsk, Some(true));
    Ok(())
}

#[test]
fn ties_in_the_total_order_resolve_on_node_then_record() -> io::Result<()> {
    // Two nodes in the same sorted bucket with identical authored spheres: the
    // depth term cannot separate them, so the stated tie-break decides and each
    // node's records stay in file order.
    let make = |name: &'static str| NodeSpec {
        name,
        visibility: 1.0,
        mesh: mesh(1, 0, vec![record(0x015, 0), record(0x015, 0)]),
        ..NodeSpec::default()
    };
    let scene = prepare(&[make("first"), make("second")], &BuildOptions::default())?;
    assert!(
        scene
            .list
            .items
            .iter()
            .all(|item| item.bucket == bucket::OPAQUE_DEFAULT)
    );
    let order = scene.list.paint_order([0.0; 3], DepthPolicy::default())?;
    assert_eq!(order, vec![0, 1, 2, 3]);
    let names: Vec<&str> = order
        .iter()
        .filter_map(|index| scene.list.items[*index].name.as_deref())
        .collect();
    assert_eq!(names, vec!["first#0", "first#1", "second#0", "second#1"]);
    // The same list ordered a second time gives the same permutation.
    assert_eq!(
        order,
        scene.list.paint_order([0.0; 3], DepthPolicy::default())?
    );
    Ok(())
}

#[test]
fn a_hidden_node_is_reported_rather_than_silently_dropped() -> io::Result<()> {
    let node = NodeSpec {
        name: "hidden",
        render_flags: scene::RENDER_VISIBILITY_GATE,
        visibility: 0.0,
        mesh: mesh(0, 0, vec![record(0x015, 0)]),
        ..NodeSpec::default()
    };
    // Without the gate bit the same value is stored and then ignored.
    let shown = NodeSpec {
        name: "shown",
        render_flags: 0,
        visibility: 0.0,
        mesh: mesh(0, 0, vec![record(0x015, 0)]),
        ..NodeSpec::default()
    };
    let scene = prepare(&[node, shown], &BuildOptions::default())?;
    assert_eq!(scene.list.items.len(), 1);
    assert_eq!(scene.list.items[0].name.as_deref(), Some("shown#0"));
    assert_eq!(scene.hidden_at_spawn.len(), 1);
    assert_eq!(scene.hidden_at_spawn[0].1.as_deref(), Some("hidden"));
    Ok(())
}

#[test]
fn a_shadow_node_is_excluded_by_default_and_marked_when_included() -> io::Result<()> {
    let node = NodeSpec {
        name: "SHADOW_00",
        render_flags: 0x0080,
        visibility: 1.0,
        mesh: mesh(0, 0, vec![record(0x015, 0)]),
        ..NodeSpec::default()
    };
    let scene = prepare(std::slice::from_ref(&node), &BuildOptions::default())?;
    assert!(scene.list.is_empty());
    let options = BuildOptions {
        include_shadow: true,
        ..BuildOptions::default()
    };
    let scene = prepare(&[node], &options)?;
    assert_eq!(scene.list.len(), 1);
    assert!(scene.list.items[0].shadow);
    Ok(())
}

#[test]
fn colour_sums_stay_on_the_integer_128_scale() -> io::Result<()> {
    let mut over_bright = record(0x015, 0);
    over_bright.colours = Some(vec![[255, 255, 255, 255]; 3]);
    let mut absent = record(0x015, 0);
    absent.colours = None;
    let node = NodeSpec {
        name: "colour",
        visibility: 1.0,
        mesh: mesh(0, 0, vec![record(0x015, 0), over_bright, absent]),
        ..NodeSpec::default()
    };
    let scene = prepare(&[node], &BuildOptions::default())?;
    // 128 is 1.0, so twelve neutral channels sum to twelve.
    assert_eq!(scene.list.items[0].colour_sum, 12.0);
    // 255/128 is the deliberate over-brighten ceiling, not clipped to 1.0.
    assert_eq!(scene.list.items[1].colour_sum, 12.0 * 255.0 / 128.0);
    // A record with no colour packet is neutral white on the same scale.
    assert_eq!(scene.list.items[2].colour_sum, 12.0);
    Ok(())
}

#[test]
fn malformed_records_are_reported_and_never_panic() -> io::Result<()> {
    let good = NodeSpec {
        name: "good",
        visibility: 1.0,
        mesh: mesh(0, 0, vec![record(0x015, 0)]),
        ..NodeSpec::default()
    };
    let package = build_package(&[good])?;
    let segments = chain::segments(&package, 64)?;
    let options = BuildOptions::default();
    assert!(scene::build_package(&package, &segments, &options).is_ok());

    // Truncating the package at every length must produce an error or a smaller
    // scene, never a panic and never an item invented from missing bytes.
    for length in 0..package.len() {
        let truncated = &package[..length];
        if let Ok(segments) = chain::segments(truncated, 64) {
            let result = scene::build_package(truncated, &segments, &options);
            if let Ok(scene) = result {
                assert!(scene.list.len() <= 1);
            }
        }
    }

    // A record count larger than the record list is a bounded failure.
    let mut broken = package.clone();
    let mesh_at = broken
        .windows(4)
        .position(|window| window == b"FPS\0")
        .ok_or_else(|| other("fixture has no FPS segment"))?;
    put_u32(&mut broken, mesh_at + 0x44, 4096)?;
    let segments = chain::segments(&broken, 64)?;
    assert!(scene::build_package(&broken, &segments, &options).is_err());

    // A record whose next-delta is zero ends the list before its declared count.
    let mut broken = package.clone();
    put_u16(&mut broken, mesh_at + 0x74, 0)?;
    let segments = chain::segments(&broken, 64)?;
    assert!(scene::build_package(&broken, &segments, &options).is_err());

    let mut broken = package.clone();
    put_u32(&mut broken, mesh_at + 0x70 + 0x9c, 3)?;
    let segments = chain::segments(&broken, 64)?;
    assert!(scene::build_package(&broken, &segments, &options).is_err());
    Ok(())
}

/// `build_package` is exactly the concatenation of `build_tree` over the
/// package's `FSS\0` segments in chain order: same items in the same order,
/// same hidden-at-spawn rows, same diagnostics. The two share one body, and
/// this is what pins that they cannot drift — `map_scene` builds a map's
/// placements one tree at a time and must still produce what a whole-package
/// build would.
#[test]
fn build_package_is_the_concatenation_of_build_tree_over_its_trees() -> io::Result<()> {
    // Three trees, so a per-tree build has to get the *middle* one right and
    // not merely the first and last. Between them they exercise every list the
    // build produces: drawn records, a second pass whose selector is unknown
    // (a diagnostic), a node hidden at spawn and a shadow node.
    let mut second_pass = record(0x055, 0x44);
    second_pass.flags = blend_second_pass_flags();
    second_pass.slot_b = Some(SlotBSpec {
        texture_id: 9,
        alpha: 0x44,
        shading_model: 0,
        prim: Some(0x055),
        zmsk: false,
    });
    let first = [
        NodeSpec {
            name: "alpha",
            visibility: 1.0,
            mesh: mesh(0, 0, vec![record(0x015, 0), record(0x055, 0x44)]),
            ..NodeSpec::default()
        },
        NodeSpec {
            name: "hidden",
            render_flags: scene::RENDER_VISIBILITY_GATE,
            visibility: 0.0,
            mesh: mesh(0, 0, vec![record(0x015, 0)]),
            ..NodeSpec::default()
        },
    ];
    let second = [NodeSpec {
        name: "beta",
        visibility: 1.0,
        mesh: mesh(1, 0, vec![second_pass]),
        ..NodeSpec::default()
    }];
    let third = [
        NodeSpec {
            name: "SHADOW_00",
            render_flags: scene::SHADOW_BRANCH,
            visibility: 1.0,
            mesh: mesh(0, 0, vec![record(0x015, 0)]),
            ..NodeSpec::default()
        },
        NodeSpec {
            name: "gamma",
            render_flags: scene::FORCED_TRANSPARENT,
            visibility: 1.0,
            screen_locked: true,
            mesh: mesh(1, 2, vec![record(0x015, 0), record(0x015, 0)]),
        },
    ];
    let package = build_trees(&[&first, &second, &third])?;
    let segments = chain::segments(&package, 64)?;
    let trees: Vec<usize> = segments
        .iter()
        .enumerate()
        .filter(|(_, segment)| segment.magic == *b"FSS\0")
        .map(|(index, _)| index)
        .collect();
    assert_eq!(trees.len(), 3);

    for options in [
        BuildOptions::default(),
        BuildOptions {
            include_shadow: true,
            specified_camera: Some(false),
            model_index: 4,
            ..BuildOptions::default()
        },
    ] {
        let whole = scene::build_package(&package, &segments, &options)?;
        let mut items = Vec::new();
        let mut hidden = Vec::new();
        let mut diagnostics = Vec::new();
        for index in &trees {
            let tree = scene::build_tree(&package, &segments, *index, &options)?;
            items.extend(tree.list.items.iter().map(|item| format!("{item:?}")));
            hidden.extend(tree.hidden_at_spawn);
            diagnostics.extend(
                tree.diagnostics
                    .iter()
                    .map(|diagnostic| format!("{diagnostic:?}")),
            );
        }

        let whole_items: Vec<String> = whole
            .list
            .items
            .iter()
            .map(|item| format!("{item:?}"))
            .collect();
        assert_eq!(whole_items, items);
        assert_eq!(whole.hidden_at_spawn, hidden);
        assert_eq!(
            whole
                .diagnostics
                .iter()
                .map(|diagnostic| format!("{diagnostic:?}"))
                .collect::<Vec<_>>(),
            diagnostics
        );
        assert!(!whole.diagnostics.is_empty());
        assert_eq!(whole.hidden_at_spawn.len(), 1);
    }

    // The per-tree ordinal is the caller's, and it reaches every item of that
    // tree and nothing else.
    let options = BuildOptions {
        model_index: 11,
        ..BuildOptions::default()
    };
    let single = scene::build_tree(&package, &segments, trees[2], &options)?;
    assert_eq!(single.list.len(), 2);
    assert!(
        single
            .list
            .items
            .iter()
            .all(|item| item.model_index == 11 && item.name.as_deref() != Some("alpha#0"))
    );

    // Misaddressing the chain is refused rather than silently building a
    // neighbouring tree.
    for index in [trees[0] + 1, segments.len()] {
        let error = scene::build_tree(&package, &segments, index, &options)
            .err()
            .ok_or_else(|| other("a non-tree segment index must be refused"))?;
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
    Ok(())
}

/// Selector 8 is the measured sphere-map path. It must retain the ordinary
/// record and append a camera-dependent draw with slot B's independent state.
#[test]
fn selector_8_appends_sphere_map_with_native_slot_b_state() -> io::Result<()> {
    let mut wing = record(0x05c, 0x44);
    wing.shading_model = 1;
    wing.flags = blend_second_pass_flags();
    wing.shader_selector = Some(8);
    wing.slot_b = Some(SlotBSpec {
        texture_id: 9,
        alpha: 0x48,
        shading_model: 0,
        prim: Some(0x05c),
        zmsk: true,
    });
    let mut wing_mesh = mesh(1, 0, vec![wing]);
    wing_mesh.light_enable = true;
    let prepared = prepare(
        &[NodeSpec {
            name: "EtherealQueenWing",
            visibility: 1.0,
            mesh: wing_mesh,
            ..NodeSpec::default()
        }],
        &BuildOptions::default(),
    )?;

    assert!(prepared.diagnostics.is_empty());
    assert_eq!(prepared.list.len(), 2);
    let base = &prepared.list.items[0];
    let reflection = &prepared.list.items[1];
    assert!(!base.second_pass && !base.sphere_map);
    assert!(reflection.second_pass && reflection.sphere_map);
    // Pass B re-sends pass A's RGBAQ; slot B's ALPHA FIX lane (0) selects nothing.
    assert!(base.lit);
    assert!(reflection.lit);
    assert_eq!(reflection.blend, BlendMode::Add);
    assert_eq!(reflection.zmsk, Some(true));
    assert!(reflection.textured);
    assert_eq!(
        reflection.texture.map(|binding| binding.reference),
        Some([9, 0])
    );
    assert_eq!(reflection.triangles, base.triangles);
    Ok(())
}

#[test]
fn shading_model_follows_the_active_draw_across_inherited_records() -> io::Result<()> {
    let mut unlit_owner = record(0x055, 0x48);
    unlit_owner.shading_model = 0;
    let mut unlit_inherited = record(0x055, 0x48);
    unlit_inherited.flags = 0;
    let mut lit_owner = record(0x055, 0x48);
    lit_owner.shading_model = 1;
    let mut lit_inherited = record(0x055, 0x48);
    lit_inherited.flags = 0;
    let mut cloud = mesh(
        1,
        0,
        vec![unlit_owner, unlit_inherited, lit_owner, lit_inherited],
    );
    cloud.light_enable = true;

    let prepared = prepare(
        &[NodeSpec {
            name: "ground02",
            visibility: 1.0,
            mesh: cloud,
            ..NodeSpec::default()
        }],
        &BuildOptions::default(),
    )?;

    assert_eq!(
        prepared
            .list
            .items
            .iter()
            .map(|item| item.lit)
            .collect::<Vec<_>>(),
        vec![false, false, true, true]
    );
    Ok(())
}

/// The same equality on real bytes: map 1 (disk 207) is the map whose slot-3
/// scene chain includes 692 original and 117 reused-SPF items for
/// `207/3~0`. Skips with a printed reason when `LYCORIS_GAME_PATH` is unset.
#[test]
fn map_one_scene_chain_builds_the_same_list_tree_by_tree() -> io::Result<()> {
    use lycoris_formats::source::{DEFAULT_READ_LIMIT, open_source};
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let limit = DEFAULT_READ_LIMIT as usize;
    let archive = lycoris_assets::map_archive::PreparedMapArchive::load(source.as_ref(), 1, limit)?
        .ok_or_else(|| other("map 1 archive absent"))?;

    let package = archive
        .decode_attachment(3, limit)?
        .ok_or_else(|| other("map 1 has no slot 3 scene chain"))?;
    let segments = chain::segments(&package, 4096)?;
    let options = BuildOptions::default();
    let whole = scene::build_package(&package, &segments, &options)?;
    assert_eq!(whole.list.len(), 809);
    let fss = segments
        .iter()
        .find(|segment| segment.magic == *b"FSS\0")
        .unwrap();
    let source_tree = lycoris_formats::ssf::parse(fss, 65536, 65536)?;
    let mut reuse_count = 0;
    for item in &whole.list.items {
        let node = item.node_index as usize;
        let original = source_tree.spf_attachment_source(node)?;
        if original != node {
            reuse_count += 1;
            // Distinct submitted object, same authored FPS source and record.
            assert_ne!(node, original);
            assert!(
                whole
                    .list
                    .items
                    .iter()
                    .any(|source| source.node_index as usize == original
                        && source.record_index == item.record_index
                        && source.triangles == item.triangles)
            );
        }
    }
    assert_eq!(reuse_count, 117);

    let mut items = Vec::new();
    let mut hidden = Vec::new();
    let mut trees = 0usize;
    for (index, segment) in segments.iter().enumerate() {
        if segment.magic != *b"FSS\0" {
            continue;
        }
        trees += 1;
        let tree = scene::build_tree(&package, &segments, index, &options)?;
        items.extend(tree.list.items.iter().map(|item| format!("{item:?}")));
        hidden.extend(tree.hidden_at_spawn);
    }
    assert!(trees > 0);
    assert_eq!(
        whole
            .list
            .items
            .iter()
            .map(|item| format!("{item:?}"))
            .collect::<Vec<_>>(),
        items
    );
    assert_eq!(whole.hidden_at_spawn, hidden);
    Ok(())
}

/// Geometry record `+0x14`: uploads a draw record and asks for the second slot.
fn blend_second_pass_flags() -> u16 {
    lycoris_render::blend::offsets::GEOMETRY_STATE_BLOCK
        | lycoris_render::blend::offsets::GEOMETRY_SECOND_PASS
}

#[test]
fn an_empty_list_orders_and_resolves_without_error() -> io::Result<()> {
    let list = PaintList::default();
    let order = list.paint_order([0.0; 3], DepthPolicy::default())?;
    assert!(order.is_empty());
    assert_eq!(list.shadow_resolve_index(&order, &[0]), Some(0));
    assert_eq!(list.shadow_resolve_index(&order, &[]), None);
    Ok(())
}

/// Real-asset coverage for one `render_baseline.json` model. Skips with a
/// printed reason when `LYCORIS_GAME_PATH` is unset or the source is absent;
/// game bytes are never copied into the repository and there is no default
/// source path.
#[test]
fn one_baseline_model_builds_its_recorded_draw_list() -> io::Result<()> {
    use lycoris_formats::{
        source::{DEFAULT_READ_LIMIT, open_source},
        vfs,
    };
    let Some(path) = std::env::var_os("LYCORIS_GAME_PATH") else {
        println!("skipped: LYCORIS_GAME_PATH is not set");
        return Ok(());
    };
    let path = std::path::PathBuf::from(path);
    if !path.exists() {
        println!(
            "skipped: LYCORIS_GAME_PATH {} does not exist",
            path.display()
        );
        return Ok(());
    }
    let source = open_source(&path, DEFAULT_READ_LIMIT)?;
    let mut files = vfs::Vfs::new(source.as_ref(), DEFAULT_READ_LIMIT as usize);
    // `1207 Jack` in the frozen baseline: 133 items over two mesh nodes, every
    // one opaque, in bucket 0, textured, with its own state block.
    let address = "1207#0.1/1~0"
        .parse()
        .map_err(|error| io::Error::other(format!("{error}")))?;
    let package = files.read(&address)?;
    let segments = chain::segments(&package, 4096)?;
    let scene = scene::build_package(&package, &segments, &BuildOptions::default())?;
    assert_eq!(scene.list.len(), 133);
    assert!(
        scene
            .list
            .items
            .iter()
            .all(|item| item.bucket == bucket::UNSORTED_DEFAULT)
    );
    assert!(
        scene
            .list
            .items
            .iter()
            .all(|item| item.blend == BlendMode::Opaque && item.textured)
    );
    assert!(scene.list.items.iter().all(|item| !item.inherits_state));
    assert_eq!(scene.list.items[0].name.as_deref(), Some("MorphObject#0"));
    assert_eq!(scene.list.items[0].triangles, 41);
    assert_eq!(scene.list.items[0].colour_sum, 180.0);
    assert_eq!(scene.list.items[0].node_index, 18);
    let order = scene.list.paint_order([0.0; 3], DepthPolicy::default())?;
    // Bucket 0 is never sorted, so the paint order is the build order.
    assert_eq!(order, (0..scene.list.len()).collect::<Vec<_>>());
    // No receiver means no resolve, which is a legitimate empty result.
    assert_eq!(scene.list.shadow_resolve_index(&order, &[]), None);
    Ok(())
}

#[test]
fn ordinary_attachment_selects_only_marked_nodes_and_clone_keeps_camera_without_screen_bucket()
-> io::Result<()> {
    let ordinary = NodeSpec {
        name: "ordinary",
        visibility: 1.0,
        mesh: mesh(0, 0, vec![record(0x015, 0)]),
        ..Default::default()
    };
    let marked = NodeSpec {
        name: "marked",
        screen_locked: true,
        ..ordinary.clone()
    };
    let nodes = [ordinary, marked];
    let unbound = prepare(&nodes, &BuildOptions::default())?;
    assert!(unbound.list.items.iter().all(|item| !item.screen_locked));
    let attached = prepare(
        &nodes,
        &BuildOptions {
            specified_camera: Some(false),
            ..Default::default()
        },
    )?;
    assert_eq!(
        attached
            .list
            .items
            .iter()
            .map(|item| item.screen_locked)
            .collect::<Vec<_>>(),
        [false, true]
    );
    assert_eq!(
        attached
            .list
            .items
            .iter()
            .map(|item| item.bucket)
            .collect::<Vec<_>>(),
        [bucket::UNSORTED_DEFAULT, bucket::SCREEN_LOCKED]
    );
    let inherited = prepare(
        &nodes,
        &BuildOptions {
            specified_camera: Some(false),
            specified_camera_sets_bucket: false,
            ..Default::default()
        },
    )?;
    assert_eq!(
        inherited
            .list
            .items
            .iter()
            .map(|item| item.screen_locked)
            .collect::<Vec<_>>(),
        [false, true]
    );
    assert!(
        inherited
            .list
            .items
            .iter()
            .all(|item| item.bucket == bucket::UNSORTED_DEFAULT)
    );
    Ok(())
}

#[test]
fn inherited_visibility_uses_parent_product_and_keeps_authored_opt_out() -> io::Result<()> {
    use lycoris_render::pose::ScenePose;
    let node = NodeSpec {
        name: "child",
        render_flags: scene::RENDER_VISIBILITY_GATE,
        visibility: 1.0,
        mesh: mesh(0, 0, vec![record(0x015, 0)]),
        ..NodeSpec::default()
    };
    let mut package = build_package(&[node.clone(), node.clone(), node])?;
    // Dummy0 -> mesh1 inherits (+14 bit0x200); mesh2 explicitly opts out.
    package[32 + 0x0f] = 9;
    put_u32(&mut package, 32 + 0x20, 0.0_f32.to_bits())?;
    for index in [1, 2] {
        put_u32(&mut package, 32 + NODE_SIZE * index + 4, 0)?;
    }
    put_u16(&mut package, 32 + NODE_SIZE + 0x14, 0x3ff)?;
    put_u16(&mut package, 32 + NODE_SIZE * 2 + 0x14, 0x1ff)?;
    let segments = chain::segments(&package, 64)?;
    let nodes = |pose: &ScenePose| -> io::Result<Vec<u32>> {
        Ok(
            scene::build_package_posed(&package, &segments, &BuildOptions::default(), pose)?
                .list
                .items
                .iter()
                .map(|item| item.node_index)
                .collect(),
        )
    };
    assert_eq!(nodes(&ScenePose::stored())?, [2]);
    let mut pose = ScenePose::stored();
    pose.set_node_visibilities(3, [(0, 1.0), (1, 1.0), (2, 1.0)])?;
    assert_eq!(nodes(&pose)?, [1, 2]);
    pose.set_node_visibilities(3, [(0, 0.75), (1, 0.75)])?;
    assert_eq!(nodes(&pose)?, [1, 2]);
    let shown = pose.paint_identity_with_visibility(&segments)?;
    let local = pose.paint_identity();
    pose.set_node_visibilities(3, [(0, 0.6), (1, 0.6)])?;
    assert_eq!(
        local,
        pose.paint_identity(),
        "neither local channel crossed 0.5"
    );
    assert_eq!(nodes(&pose)?, [2]);
    let hidden = pose.paint_identity_with_visibility(&segments)?;
    assert_ne!(
        shown, hidden,
        "inherited draw boundary invalidates retained paint"
    );
    pose.set_node_visibilities(3, [(0, 0.62)])?;
    assert_eq!(
        hidden,
        pose.paint_identity_with_visibility(&segments)?,
        "continuous visibility within one draw outcome retains paint"
    );
    Ok(())
}

#[test]
fn runtime_root_visibility_defaults_to_one_and_accepts_published_hide() -> io::Result<()> {
    use lycoris_render::pose::ScenePose;
    let node = NodeSpec {
        name: "root-child",
        render_flags: scene::RENDER_VISIBILITY_GATE,
        visibility: 1.0,
        mesh: mesh(0, 0, vec![record(0x015, 0)]),
        ..NodeSpec::default()
    };
    let mut package = build_package(&[node.clone(), node])?;
    package[32 + 0x0e] = 3;
    package[32 + 0x0f] = 0;
    put_u32(&mut package, 32 + 4, 0)?;
    put_u32(&mut package, 32 + 0x20, 0.0_f32.to_bits())?;
    put_u32(&mut package, 32 + NODE_SIZE + 4, 0)?;
    put_u16(&mut package, 32 + NODE_SIZE + 0x14, 0x3ff)?;
    let segments = chain::segments(&package, 64)?;
    assert_eq!(
        scene::build_package(&package, &segments, &BuildOptions::default())?
            .list
            .len(),
        1
    );
    let mut pose = ScenePose::stored();
    pose.set_node_visibilities(2, [(0, 0.0), (1, 1.0)])?;
    assert!(
        scene::build_package_posed(&package, &segments, &BuildOptions::default(), &pose)?
            .list
            .is_empty()
    );
    pose.set_node_visibilities(2, [(0, 1.0)])?;
    assert_eq!(
        scene::build_package_posed(&package, &segments, &BuildOptions::default(), &pose)?
            .list
            .len(),
        1
    );
    Ok(())
}
